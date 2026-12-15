//! Media from an HTTP GET of `wp:attachment_url` (plan section 4, W7b).
//!
//! Rulings, where the plan leaves a choice open (the WordPress Importer, `fetch_remote_file` and
//! `process_attachment`, is the source of truth):
//! - Off unless the operator turns it on (`--fetch-attachments`). WordPress has the same default
//!   (`class-wp-import.php:74`). When it is off, no request is made and the outcome is
//!   [`FetchOutcome::Off`], so the caller can say so in the report.
//! - Relative URLs are resolved against `wp:base_site_url`, as the plan says. Only `http` and
//!   `https` are fetched.
//! - Redirects are followed, up to five, as `wp_remote_get` does. The timeout is 300 seconds, as
//!   `download_url` uses. The User-Agent names the importer and nothing about the site.
//! - A non-2xx status is skipped with no row, as WordPress does for a failed fetch
//!   (`:965-975`). The `Content-Type` is ignored: the type is checked from the bytes (7.2).
//! - The size limit is `MC_UPLOAD_MAX_BYTES`. A `Content-Length` over it is refused before any
//!   byte is read. A body without one is read at most `limit + 1` bytes, so a large response
//!   cannot fill memory. The message comes from the 7.2 check (`upload::check_size`).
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
//! The download is async, on the run's runtime. A blocking client is not used: its own runtime
//! cannot be dropped inside an async context.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use mission_control_core::media::{ImageSizes, Storage, StorageError, check_size, get_attachment};
use orbit_orm::Database;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};

use crate::ledger::{self, SourceKind};
use crate::wp2mc::media::{
    AttachmentItem, LocalMedia, MediaError, MediaOutcome, import_attachment,
};

/// How long one download may take, as WordPress's `download_url` allows (300 seconds).
const TIMEOUT: Duration = Duration::from_secs(300);
/// How many redirects one download follows, as `wp_remote_get` does.
const MAX_REDIRECTS: usize = 5;
/// The User-Agent of the requests. It names the importer and nothing about the site.
const USER_AGENT: &str = "Mission Control WordPress importer";

/// Counts staging folders, so two fetches in one process never share one.
static STAGING_COUNT: AtomicU64 = AtomicU64::new(0);

/// The HTTP source for attachments: whether it is on, the client, and the storage the bytes end
/// up in. Built once per run.
#[derive(Clone)]
pub struct HttpMedia {
    /// `None` when the source is off. Only then is no client built and no request possible.
    client: Option<Client>,
    storage: Arc<dyn Storage>,
    sizes: Arc<ImageSizes>,
    max_bytes: u64,
    base_site_url: String,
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
    /// Builds the source. `enabled` is the operator's choice: `false` builds no client, so nothing
    /// is fetched. `base_site_url` is `wp:base_site_url`, for relative URLs.
    ///
    /// # Errors
    ///
    /// Fails only when `enabled` is set and the HTTP client cannot be built (the TLS setup).
    pub fn new(
        storage: Arc<dyn Storage>,
        sizes: Arc<ImageSizes>,
        max_bytes: u64,
        base_site_url: &str,
        enabled: bool,
    ) -> Result<Self, reqwest::Error> {
        let client = if enabled {
            Some(
                Client::builder()
                    .redirect(Policy::limited(MAX_REDIRECTS))
                    .timeout(TIMEOUT)
                    .user_agent(USER_AGENT)
                    .build()?,
            )
        } else {
            None
        };
        Ok(Self {
            client,
            storage,
            sizes,
            max_bytes,
            base_site_url: base_site_url.to_owned(),
        })
    }

    /// Whether the source fetches at all.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.client.is_some()
    }

    /// Fetches one attachment's file and imports it as the W7a importer does.
    ///
    /// `attachment_url` is `wp:attachment_url` as the WXR file gives it: absolute, or relative to
    /// `wp:base_site_url`. `site` is the WordPress site address the ledger keys on.
    ///
    /// # Errors
    ///
    /// Fails with a [`MediaError`] when the ledger, the database, storage or the staging folder
    /// fails. A URL, status, size or type that is not usable is `Ok` with a skip; nothing is
    /// written for it.
    pub async fn fetch(
        &self,
        db: &Database,
        site: &str,
        item: &AttachmentItem<'_>,
        attachment_url: &str,
    ) -> Result<FetchOutcome, MediaError> {
        let Some(client) = &self.client else {
            return Ok(FetchOutcome::Off);
        };

        if let Some(local_id) =
            ledger::find(db, SourceKind::Attachment, site, item.source_id).await?
            && get_attachment(db, local_id).await?.is_some()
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

        let bytes = match get_bytes(client, url, self.max_bytes).await {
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
        let outcome = import_attachment(db, site, &local, &staged_item).await;
        drop(staging);
        Ok(FetchOutcome::Media(outcome?))
    }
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
    /// The server answered with a status that is not a success.
    Status(u16),
    /// The body is over the size limit (or the limit cannot be met).
    Refused(String),
    /// The request failed: connection, TLS, timeout, or the body could not be read.
    Request(String),
}

impl fmt::Display for FetchSkip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadUrl(why) => write!(f, "the URL is not fetched: {why}"),
            Self::UnsafePath => write!(f, "the path leaves the uploads folder"),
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

/// The body of a GET of `url`. A non-success status is refused; so is a body over `max_bytes`,
/// known from its `Content-Length` or found while the chunks arrive (the read stops there).
async fn get_bytes(client: &Client, url: Url, max_bytes: u64) -> Result<Vec<u8>, FetchSkip> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| FetchSkip::Request(e.without_url().to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchSkip::Status(status.as_u16()));
    }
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
