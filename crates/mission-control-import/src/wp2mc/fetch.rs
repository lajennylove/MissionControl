//! Media from an HTTP GET of `wp:attachment_url` (plan section 4, W7b).
//!
//! Rulings, where the plan leaves a choice open (the WordPress Importer, `fetch_remote_file` and
//! `process_attachment`, is the source of truth):
//! - Off unless the operator turns it on (`--fetch-attachments`). WordPress has the same default
//!   (`class-wp-import.php:74`). When it is off, no request is made and the outcome is
//!   [`FetchOutcome::Off`], so the caller can say so in the report.
//! - Relative URLs are resolved against `wp:base_site_url`. Only `http` and `https` are fetched.
//! - Addresses are checked before anything connects. An export can name any URL, so a target that
//!   is loopback, private, link-local, unspecified, shared (100.64/10), multicast or reserved is
//!   refused, whether it is a literal IP or a name that resolves to one. Every resolved address
//!   must pass. The check runs on the first URL and on every redirect target. There is no setting
//!   that allows such an address.
//! - The name is then pinned to the addresses that passed (`resolve_to_addrs`), so the connection
//!   goes to the checked address and not to a second lookup. Environment proxies are not used,
//!   since a proxy would resolve the name instead.
//! - Redirects are followed by hand, up to five, as `wp_remote_get` does, and each target is
//!   checked as above. The timeout is 300 seconds, as `download_url` uses. The User-Agent names the
//!   importer and nothing about the site.
//! - A non-2xx status is skipped with no row, as WordPress does for a failed fetch
//!   (`:965-975`). The `Content-Type` is ignored: the type is checked from the bytes (7.2).
//! - The size limit is `MC_UPLOAD_MAX_BYTES`. A `Content-Length` over it is refused before any
//!   byte is read. A body without one is read chunk by chunk and stopped at `limit + 1` bytes, so a
//!   large response cannot fill memory. The message comes from the 7.2 check (`upload::check_size`).
//! - The name is `_wp_attached_file` when the item has one (the path in the folder rule of
//!   section 4). Otherwise it is the last segment of the URL, as WordPress takes the name from the
//!   URL. The same safe-path rules as the local source apply: the name is checked before any
//!   request, so a path that leaves the uploads is never fetched.
//! - The bytes go through the W7a code path, [`import_attachment`], unchanged. They are first
//!   written to a private staging folder under the system temporary directory, at the name the
//!   item gives, and the W7a importer reads that copy. Its checks (size, name, type from the bytes)
//!   are the same, and a file it refuses writes no row and no stored file. The staging folder is
//!   removed when the fetch ends, whatever the outcome.
//! - An attachment whose ledger row still exists is `AlreadyImported` and is not fetched.
//!
//! The loopback test server in this crate's unit tests is the only exception to the address rule,
//! and that exception is compiled only for those tests (`fetch/tests.rs`).

use std::fmt;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use mission_control_core::media::{ImageSizes, Storage, StorageError, check_size};
use orbit_orm::{Database, Transaction};
use reqwest::header::LOCATION;
use reqwest::redirect::Policy;
use reqwest::{Client, Response, Url};

use crate::ledger::{self, SourceKind};
use crate::wp2mc::media::{
    AttachmentItem, LocalMedia, MediaError, MediaOutcome, attachment_exists, import_attachment_in,
};

/// How long one download may take, as WordPress's `download_url` allows (300 seconds).
const TIMEOUT: Duration = Duration::from_secs(300);
/// How many redirects one download follows, as `wp_remote_get` does.
const MAX_REDIRECTS: usize = 5;
/// The User-Agent of the requests. It names the importer and nothing about the site.
const USER_AGENT: &str = "Mission Control WordPress importer";

/// Counts staging folders, so two fetches in one process never share one.
static STAGING_COUNT: AtomicU64 = AtomicU64::new(0);

/// The HTTP source for attachments: whether it is on, the storage the bytes end up in, and the
/// site address relative URLs resolve against. Built once per run.
#[derive(Clone)]
pub struct HttpMedia {
    /// `false` when the source is off. Then no request is ever made.
    enabled: bool,
    storage: Arc<dyn Storage>,
    sizes: Arc<ImageSizes>,
    max_bytes: u64,
    base_site_url: String,
    /// Unit tests only: lets the loopback server they run answer. Absent from every other build.
    #[cfg(test)]
    allow_loopback: bool,
}

impl fmt::Debug for HttpMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpMedia")
            .field("on", &self.is_on())
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl HttpMedia {
    /// Builds the source. `enabled` is the operator's choice: `false` makes [`HttpMedia::fetch`]
    /// return [`FetchOutcome::Off`] without any request. `base_site_url` is `wp:base_site_url`.
    #[must_use]
    pub fn new(
        storage: Arc<dyn Storage>,
        sizes: Arc<ImageSizes>,
        max_bytes: u64,
        base_site_url: &str,
        enabled: bool,
    ) -> Self {
        Self {
            enabled,
            storage,
            sizes,
            max_bytes,
            base_site_url: base_site_url.to_owned(),
            #[cfg(test)]
            allow_loopback: false,
        }
    }

    /// Whether the source fetches at all.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.enabled
    }

    /// Fetches one attachment's file and imports it as the W7a importer does, in a transaction of
    /// its own.
    ///
    /// `attachment_url` is `wp:attachment_url` as the WXR file gives it: absolute, or relative to
    /// `wp:base_site_url`. `site` is the WordPress site address the ledger keys on.
    ///
    /// # Errors
    ///
    /// Fails with a [`MediaError`] when the ledger, the database, storage or the staging folder
    /// fails. A URL, address, status, size or type that is not usable is `Ok` with a skip; nothing
    /// is written for it.
    pub async fn fetch(
        &self,
        db: &Database,
        site: &str,
        item: &AttachmentItem<'_>,
        attachment_url: &str,
    ) -> Result<FetchOutcome, MediaError> {
        if !self.enabled {
            return Ok(FetchOutcome::Off);
        }
        db.transaction(async |tx| self.fetch_in(tx, site, item, attachment_url).await)
            .await
    }

    /// [`HttpMedia::fetch`] on the transaction `tx`, which the caller holds (the import run does).
    /// The row, its meta and its ledger entry commit or roll back with the caller's writes. The
    /// network request is made while the transaction is open.
    ///
    /// # Errors
    ///
    /// As [`HttpMedia::fetch`].
    pub async fn fetch_in(
        &self,
        tx: &mut Transaction,
        site: &str,
        item: &AttachmentItem<'_>,
        attachment_url: &str,
    ) -> Result<FetchOutcome, MediaError> {
        if !self.enabled {
            return Ok(FetchOutcome::Off);
        }

        if let Some(local_id) =
            ledger::find(&mut *tx, SourceKind::Attachment, site, item.source_id).await?
            && attachment_exists(tx, local_id).await?
        {
            return Ok(FetchOutcome::Media(MediaOutcome::AlreadyImported {
                local_id,
            }));
        }

        let skip = |reason| FetchOutcome::Skipped {
            url: attachment_url.to_owned(),
            reason,
        };
        let url = match resolve(&self.base_site_url, attachment_url) {
            Ok(url) => url,
            Err(reason) => return Ok(skip(reason)),
        };
        let name = if item.attached_file.is_empty() {
            url.path_segments()
                .and_then(|mut segments| segments.next_back())
                .unwrap_or("")
                .to_owned()
        } else {
            item.attached_file.to_owned()
        };
        if !is_safe_relative(&name) {
            return Ok(skip(FetchSkip::UnsafePath));
        }

        let bytes = match self.download(url).await {
            Ok(bytes) => bytes,
            Err(reason) => return Ok(skip(reason)),
        };

        let staging = Staging::new().map_err(|e| MediaError::Storage(StorageError::Io(e)))?;
        let staged = staging.path().join(&name);
        if let Some(folder) = staged.parent() {
            fs::create_dir_all(folder).map_err(|e| MediaError::Storage(StorageError::Io(e)))?;
        }
        fs::write(&staged, &bytes).map_err(|e| MediaError::Storage(StorageError::Io(e)))?;

        let local = LocalMedia::new(
            staging.path(),
            Arc::clone(&self.storage),
            Arc::clone(&self.sizes),
            self.max_bytes,
        );
        let staged_item = AttachmentItem {
            attached_file: &name,
            ..*item
        };
        let outcome = import_attachment_in(tx, site, &local, &staged_item).await;
        drop(staging);
        Ok(FetchOutcome::Media(outcome?))
    }

    /// The body of `first`, following redirects by hand so that every target is checked.
    async fn download(&self, first: Url) -> Result<Vec<u8>, FetchSkip> {
        let mut url = first;
        for _ in 0..=MAX_REDIRECTS {
            let response = self.send(&url).await?;
            let status = response.status();
            if status.is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .ok_or(FetchSkip::Status(status.as_u16()))?
                    .to_str()
                    .map_err(|_| FetchSkip::BadUrl("the redirect is not a valid URL".to_owned()))?;
                url = url
                    .join(location)
                    .map_err(|_| FetchSkip::BadUrl("the redirect is not a valid URL".to_owned()))?;
                continue;
            }
            if !status.is_success() {
                return Err(FetchSkip::Status(status.as_u16()));
            }
            return read_body(response, self.max_bytes).await;
        }
        Err(FetchSkip::Request("too many redirects".to_owned()))
    }

    /// Sends one GET to `url`, connecting only to the addresses [`HttpMedia::check_target`] passed.
    async fn send(&self, url: &Url) -> Result<Response, FetchSkip> {
        let pinned = self.check_target(url).await?;
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(TIMEOUT)
            .user_agent(USER_AGENT);
        if let Some((host, addrs)) = &pinned {
            builder = builder.resolve_to_addrs(host, addrs);
        }
        let client = builder
            .build()
            .map_err(|e| FetchSkip::Request(e.without_url().to_string()))?;
        client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| FetchSkip::Request(e.without_url().to_string()))
    }

    /// Checks the scheme and every address of `url` before any connection. Returns the name and
    /// the addresses to pin it to, or `None` when the host is an IP literal (already checked).
    async fn check_target(
        &self,
        url: &Url,
    ) -> Result<Option<(String, Vec<SocketAddr>)>, FetchSkip> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(FetchSkip::BadUrl(
                "only http and https addresses are fetched".to_owned(),
            ));
        }
        let port = url
            .port_or_known_default()
            .ok_or_else(|| FetchSkip::BadUrl("the URL has no port".to_owned()))?;
        let host = url
            .host_str()
            .ok_or_else(|| FetchSkip::BadUrl("the URL has no host".to_owned()))?;
        let bare = host.trim_start_matches('[').trim_end_matches(']');

        if let Ok(ip) = bare.parse::<IpAddr>() {
            self.check_address(ip)?;
            return Ok(None);
        }
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((bare, port))
            .await
            .map_err(|_| FetchSkip::Request("the host could not be resolved".to_owned()))?
            .collect();
        if addrs.is_empty() {
            return Err(FetchSkip::Request("the host has no address".to_owned()));
        }
        for addr in &addrs {
            self.check_address(addr.ip())?;
        }
        Ok(Some((bare.to_owned(), addrs)))
    }

    fn check_address(&self, ip: IpAddr) -> Result<(), FetchSkip> {
        if !blocked_address(ip) || self.test_loopback(ip) {
            Ok(())
        } else {
            Err(FetchSkip::Blocked(ip))
        }
    }

    #[cfg(test)]
    fn test_loopback(&self, ip: IpAddr) -> bool {
        self.allow_loopback && ip.is_loopback()
    }

    #[cfg(not(test))]
    fn test_loopback(&self, _ip: IpAddr) -> bool {
        false
    }
}

/// Whether `ip` is an address a WordPress export must not make the importer reach: loopback,
/// private, link-local, unspecified, shared (100.64/10), multicast and reserved ranges. An IPv4
/// address mapped into IPv6 is judged as the IPv4 address it names.
#[must_use]
pub fn blocked_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => blocked_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => blocked_v4(v4),
            None => blocked_v6(v6),
        },
    }
}

fn blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
        || a >= 224
}

fn blocked_v6(ip: Ipv6Addr) -> bool {
    let octets = ip.octets();
    let segments = ip.segments();
    // `::`, `::1` and the deprecated IPv4-compatible `::/96`.
    if octets[..12].iter().all(|&byte| byte == 0) {
        return true;
    }
    let first = segments[0];
    (first & 0xffc0) == 0xfe80 // link-local fe80::/10
        || (first & 0xffc0) == 0xfec0 // site-local fec0::/10, deprecated
        || (first & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (first & 0xff00) == 0xff00 // multicast ff00::/8
        || (segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2..6] == [0; 4]) // NAT64
}

/// What happened to one attachment's fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    /// The source is off. No request was made.
    Off,
    /// The file was fetched and went through the W7a importer, which imported it, found it
    /// already imported, or refused it (`Skipped`, for example wrong bytes).
    Media(MediaOutcome),
    /// The file was not fetched, or was refused before it was imported.
    Skipped {
        /// The `wp:attachment_url` as the WXR file gives it.
        url: String,
        /// Why.
        reason: FetchSkip,
    },
}

/// Why an attachment was not fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchSkip {
    /// The URL is not a usable `http` or `https` address.
    BadUrl(String),
    /// The name is empty, absolute or has a `..`, `.` or `\` part, so the file is not fetched.
    UnsafePath,
    /// The address is loopback, private, link-local, unspecified, shared, multicast or reserved,
    /// named directly, found when the name was resolved, or given by a redirect.
    Blocked(IpAddr),
    /// The server answered with a status that is not a success.
    Status(u16),
    /// The body is over the size limit (or the limit cannot be met).
    Refused(String),
    /// The request failed: resolution, connection, TLS, timeout, or the body could not be read.
    Request(String),
}

impl fmt::Display for FetchSkip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadUrl(why) => write!(f, "the URL is not fetched: {why}"),
            Self::UnsafePath => write!(f, "the path leaves the uploads folder"),
            Self::Blocked(ip) => write!(
                f,
                "the address {ip} is not fetched (loopback, private, link-local or unspecified)"
            ),
            Self::Status(code) => write!(f, "the server answered with status {code}"),
            Self::Refused(why) => write!(f, "the file was refused: {why}"),
            Self::Request(why) => write!(f, "the file could not be downloaded: {why}"),
        }
    }
}

/// The absolute URL for `attachment_url`, resolved against `base` when it is relative. Only
/// `http` and `https` are accepted.
fn resolve(base: &str, attachment_url: &str) -> Result<Url, FetchSkip> {
    let url = match Url::parse(attachment_url) {
        Ok(url) => url,
        Err(_) => Url::parse(base)
            .and_then(|base| base.join(attachment_url))
            .map_err(|_| {
                FetchSkip::BadUrl("it is relative and the site address is not valid".to_owned())
            })?,
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(FetchSkip::BadUrl(
            "only http and https addresses are fetched".to_owned(),
        ));
    }
    Ok(url)
}

/// Whether `name` is a relative path made of normal parts only, as the local source requires, so
/// that staging and storage stay inside their folders.
fn is_safe_relative(name: &str) -> bool {
    if name.is_empty() || name.contains(['\0', '\\']) {
        return false;
    }
    name.split('/').all(|part| {
        let mut components = Path::new(part).components();
        matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(_)), None)
        )
    })
}

/// Reads a successful response's body, refusing one over `max_bytes`.
async fn read_body(mut response: Response, max_bytes: u64) -> Result<Vec<u8>, FetchSkip> {
    if let Some(length) = response.content_length()
        && length > max_bytes
    {
        return Err(refused(length, max_bytes));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| FetchSkip::Request(e.without_url().to_string()))?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > max_bytes {
            return Err(refused(max_bytes.saturating_add(1), max_bytes));
        }
    }
    Ok(bytes)
}

/// The refusal for a body of `size` bytes over `max_bytes`, from the 7.2 size check.
fn refused(size: u64, max_bytes: u64) -> FetchSkip {
    match check_size(size, max_bytes) {
        Err(e) => FetchSkip::Refused(e.to_string()),
        Ok(()) => FetchSkip::Refused(format!("the file is larger than {max_bytes} bytes")),
    }
}

/// A private folder under the system temporary directory, removed when dropped.
struct Staging(PathBuf);

impl Staging {
    fn new() -> io::Result<Self> {
        let count = STAGING_COUNT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("mc-wp2mc-fetch-{}-{count}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;
