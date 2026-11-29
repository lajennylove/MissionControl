//! Sending mail, through whichever plugin is the site's mail transport (MC-T34).
//!
//! Mission Control has no mail provider list, no SMTP client and no mail settings of its own: a
//! mail plugin is the transport, as a WordPress mail plugin (WP Mail SMTP, Post SMTP) replaces
//! what `wp_mail()` sends with. Every mail the app sends goes through the one function
//! [`mc_send_mail`], which applies the filter [`MC_MAIL_TRANSPORT`] to a [`MailTransport`]. A plugin
//! subscribes to the filter (permission `hooks`), sends the message (with `http-request`, and
//! its key from `env-get`), and returns the value with `id` set to the provider's id for the
//! message, or with `error` set to why it failed. The first plugin that answers has sent the
//! mail; the plugins after it see `id` or `error` set and leave the value alone.
//!
//! The filter value is JSON for the plugin:
//!
//! ```json
//! {"message": {"from": null, "to": ["ann@example.test"], "cc": [], "bcc": [],
//!              "subject": "Hi", "text": "Hello", "html": null, "headers": [["X-Tag", "a"]]},
//!  "id": null, "error": null}
//! ```
//!
//! With no plugin answering, [`mc_send_mail`] fails with [`MailError::NoTransport`]: "No mail
//! transport is active. Activate a mail plugin." Nothing is dropped silently.
//!
//! WordPress's `wp_mail` filter, which lets code change the message first, is
//! [`MC_MAIL`] here: it runs before the transport.

use std::fmt;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use serde::{Deserialize, Serialize};

use crate::hooks::{Filter, Hooks};
use orbit_orm::Database;

/// The filter a mail transport plugin subscribes to: the value is a [`MailTransport`].
pub const MC_MAIL_TRANSPORT: &str = "mc_mail_transport";

/// `wp_mail`: the filter that may change the message before it is sent; the value is a
/// [`MailMessage`].
pub const MC_MAIL: &str = "mc_mail";

/// The typed key of [`MC_MAIL_TRANSPORT`].
pub const MAIL_TRANSPORT: Filter<MailTransport> = Filter::new(MC_MAIL_TRANSPORT);

/// The typed key of [`MC_MAIL`].
pub const MAIL: Filter<MailMessage> = Filter::new(MC_MAIL);

/// What [`mc_send_mail`] says when no plugin sent the message.
pub const NO_TRANSPORT: &str = "No mail transport is active. Activate a mail plugin.";

/// The most recipients (to, cc and bcc together) of one message.
pub const MAX_RECIPIENTS: usize = 100;

/// A message to send. `from` is left `None` for the transport to fill with the site's address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailMessage {
    /// The sender, `Name <address>` or an address.
    pub from: Option<String>,
    /// The recipients.
    pub to: Vec<String>,
    /// Copies.
    pub cc: Vec<String>,
    /// Blind copies.
    pub bcc: Vec<String>,
    /// The subject, one line.
    pub subject: String,
    /// The plain-text body.
    pub text: Option<String>,
    /// The HTML body.
    pub html: Option<String>,
    /// Further headers, `(name, value)`, as WordPress's `$headers`.
    pub headers: Vec<(String, String)>,
    /// Files sent with the message (see [`MailAttachment::from_file`]).
    #[serde(default)]
    pub attachments: Vec<MailAttachment>,
}

/// The most attachments of one message.
pub const MAX_ATTACHMENTS: usize = 10;
/// The largest attachment, in bytes (10 MB).
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// The largest total of a message's attachments, in bytes (25 MB).
pub const MAX_ATTACHMENTS_BYTES: usize = 25 * 1024 * 1024;
/// The longest attachment name, in characters.
pub const MAX_ATTACHMENT_NAME: usize = 200;

/// A file sent with a message. `data` is the file's bytes in base64 (standard, padded), so a
/// transport sends it as it is and the message stays JSON. The core reads the file, with the
/// checks of [`MailAttachment::from_file`]; a plugin never reads files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAttachment {
    /// The file name the recipient sees: one line, no path.
    pub name: String,
    /// The media type, from the file's extension.
    pub content_type: String,
    /// The bytes, base64.
    pub data: String,
}

impl MailAttachment {
    /// Reads the file at `path` as an attachment named `name` (or the file's own name). The file
    /// must lie inside `root` (the uploads folder, after links are resolved), be a regular file
    /// of at most [`MAX_ATTACHMENT_BYTES`], and have a usable name.
    ///
    /// # Errors
    ///
    /// [`MailError::Invalid`] with what is wrong; the file's path is not included.
    pub fn from_file(path: &Path, root: &Path, name: Option<&str>) -> Result<Self, MailError> {
        let invalid = |why: &str| MailError::Invalid(why.to_owned());
        let root = root
            .canonicalize()
            .map_err(|_| invalid("the attachment folder cannot be read"))?;
        let file = path
            .canonicalize()
            .map_err(|_| invalid("an attachment file cannot be read"))?;
        if !file.starts_with(&root) {
            return Err(invalid("an attachment is outside the uploads folder"));
        }
        let meta = std::fs::metadata(&file).map_err(|_| invalid("an attachment cannot be read"))?;
        if !meta.is_file() {
            return Err(invalid("an attachment is not a file"));
        }
        if meta.len() > MAX_ATTACHMENT_BYTES as u64 {
            return Err(invalid("an attachment is larger than 10 MB"));
        }
        let bytes = std::fs::read(&file).map_err(|_| invalid("an attachment cannot be read"))?;
        let default_name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = clean_attachment_name(name.unwrap_or(&default_name))?;
        Ok(Self {
            content_type: content_type_of(&name).to_owned(),
            name,
            data: STANDARD.encode(bytes),
        })
    }

    /// The decoded size in bytes, or `None` when `data` is not base64.
    pub fn size(&self) -> Option<usize> {
        STANDARD.decode(&self.data).ok().map(|b| b.len())
    }
}

/// A file name the recipient sees: trimmed, not empty, at most [`MAX_ATTACHMENT_NAME`]
/// characters, one line, and no path separators.
///
/// # Errors
///
/// [`MailError::Invalid`] when the name is not usable.
pub fn clean_attachment_name(name: &str) -> Result<String, MailError> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(MailError::Invalid("an attachment has no name".into()));
    }
    if name.chars().count() > MAX_ATTACHMENT_NAME {
        return Err(MailError::Invalid("an attachment name is too long".into()));
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(MailError::Invalid(
            "an attachment name has a line break or a path separator".into(),
        ));
    }
    Ok(name.to_owned())
}

/// The media type of a file name, from its extension; `application/octet-stream` when unknown.
pub fn content_type_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt") => "text/plain",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

impl MailMessage {
    /// A message to `to` with `subject` and a plain-text `text`.
    pub fn text(
        to: impl Into<String>,
        subject: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            to: vec![to.into()],
            subject: subject.into(),
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// Checks the message: at least one recipient and one body, addresses that look like
    /// addresses, and no line break in any header value (which would inject headers).
    ///
    /// # Errors
    ///
    /// [`MailError::Invalid`] with what is wrong.
    pub fn validate(&self) -> Result<(), MailError> {
        let invalid = |what: &str| Err(MailError::Invalid(what.to_owned()));
        let recipients = self.to.len() + self.cc.len() + self.bcc.len();
        if recipients == 0 {
            return invalid("the message has no recipient");
        }
        if recipients > MAX_RECIPIENTS {
            return invalid("the message has too many recipients");
        }
        let addresses = self
            .to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .chain(self.from.iter());
        for address in addresses {
            if !address.contains('@') || address.trim().is_empty() {
                return invalid("an address is not valid");
            }
        }
        let one_line = |s: &str| !s.contains(['\r', '\n', '\0']);
        let lines = self
            .to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .chain(self.from.iter())
            .map(String::as_str)
            .chain(std::iter::once(self.subject.as_str()))
            .chain(
                self.headers
                    .iter()
                    .flat_map(|(n, v)| [n.as_str(), v.as_str()]),
            );
        for line in lines {
            if !one_line(line) {
                return invalid("an address, the subject or a header has a line break");
            }
        }
        if self.headers.iter().any(|(name, _)| name.trim().is_empty()) {
            return invalid("a header has no name");
        }
        if self.text.as_deref().is_none_or(str::is_empty)
            && self.html.as_deref().is_none_or(str::is_empty)
        {
            return invalid("the message has no body");
        }
        if self.attachments.len() > MAX_ATTACHMENTS {
            return invalid("the message has too many attachments");
        }
        let mut total = 0usize;
        for attachment in &self.attachments {
            clean_attachment_name(&attachment.name)?;
            let Some(size) = attachment.size() else {
                return invalid("an attachment's data is not base64");
            };
            if size > MAX_ATTACHMENT_BYTES {
                return invalid("an attachment is larger than 10 MB");
            }
            total += size;
        }
        if total > MAX_ATTACHMENTS_BYTES {
            return invalid("the attachments are larger than 25 MB together");
        }
        Ok(())
    }
}

/// The value of the filter [`MC_MAIL_TRANSPORT`]: the message, and the transport's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailTransport {
    /// The message to send.
    pub message: MailMessage,
    /// Set by the plugin that sent it: the provider's id for the message.
    #[serde(default)]
    pub id: Option<String>,
    /// Set by the plugin that tried and failed: why, for the owner. Never a secret.
    #[serde(default)]
    pub error: Option<String>,
}

/// Why a message was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    /// The message is not one that can be sent.
    Invalid(String),
    /// No plugin answered the filter [`MC_MAIL_TRANSPORT`].
    NoTransport,
    /// A transport tried and failed, with its message.
    Failed(String),
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "The email was not sent: {why}."),
            Self::NoTransport => f.write_str(NO_TRANSPORT),
            Self::Failed(why) => write!(f, "The email could not be sent: {why}"),
        }
    }
}

impl std::error::Error for MailError {}

/// Sends `message` through the active mail transport and returns the provider's id for it. Every
/// mail of the app goes through here: the password reset, the new user mail, the 404 notice.
///
/// The message is checked ([`MailMessage::validate`]), passed through the filter [`MC_MAIL`],
/// checked again, then offered to the plugins on [`MC_MAIL_TRANSPORT`]. Plugins run on the
/// calling thread: call it from a multi-thread runtime or a blocking thread, as the plugin
/// host requires.
///
/// # Errors
///
/// [`MailError::Invalid`] for a message that cannot be sent, [`MailError::NoTransport`] when no
/// plugin answered, and [`MailError::Failed`] with the transport's message when it failed.
pub async fn mc_send_mail(
    db: &Database,
    hooks: &Hooks,
    message: MailMessage,
) -> Result<String, MailError> {
    let recipients = message
        .to
        .iter()
        .chain(&message.cc)
        .chain(&message.bcc)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let subject = message.subject.clone();
    let result = send_through_transports(hooks, message).await;
    // Every attempt is recorded, sent or failed. A log that cannot be written does not stop the
    // mail that was sent (or refused): the error goes to the site's log.
    let transport = crate::content::get_option(db, "MAIL_MAILER")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|s| !s.is_empty());
    let entry = match &result {
        Ok(id) => crate::mail_log::Entry {
            outcome: crate::mail_log::Outcome::Sent,
            transport,
            recipients,
            subject,
            provider_id: Some(id.clone()),
            error: None,
        },
        Err(why) => crate::mail_log::Entry {
            outcome: crate::mail_log::Outcome::Failed,
            transport,
            recipients,
            subject,
            provider_id: None,
            error: Some(why.to_string()),
        },
    };
    if let Err(e) = crate::mail_log::record(db, &entry).await {
        log::error!("the mail attempt could not be logged: {e}");
    }
    result
}

async fn send_through_transports(hooks: &Hooks, message: MailMessage) -> Result<String, MailError> {
    message.validate()?;
    let message = hooks.apply_filters(MAIL, message);
    message.validate()?;
    let answer = hooks.apply_filters(
        MAIL_TRANSPORT,
        MailTransport {
            message,
            id: None,
            error: None,
        },
    );
    match answer {
        MailTransport { id: Some(id), .. } if !id.is_empty() => Ok(id),
        MailTransport {
            error: Some(why), ..
        } if !why.is_empty() => Err(MailError::Failed(why)),
        _ => Err(MailError::NoTransport),
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    fn folder(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mc-t49-attach-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_inside_the_root_is_read_with_its_name_and_type() {
        let root = folder("inside");
        let file = root.join("report.pdf");
        std::fs::write(&file, b"%PDF-49").unwrap();
        let a = MailAttachment::from_file(&file, &root, None).unwrap();
        assert_eq!(a.name, "report.pdf");
        assert_eq!(a.content_type, "application/pdf");
        assert_eq!(a.size(), Some(7));
        let named = MailAttachment::from_file(&file, &root, Some("Q3 report.pdf")).unwrap();
        assert_eq!(named.name, "Q3 report.pdf");
    }

    #[test]
    fn a_file_outside_the_root_is_refused_even_through_a_link() {
        let root = folder("root");
        let outside = folder("outside");
        let secret = outside.join("secret.txt");
        std::fs::write(&secret, b"x").unwrap();
        let err = MailAttachment::from_file(&secret, &root, None).unwrap_err();
        assert!(err.to_string().contains("outside the uploads folder"));
        #[cfg(unix)]
        {
            let link = root.join("link.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(MailAttachment::from_file(&link, &root, None).is_err());
        }
    }

    #[test]
    fn a_name_with_a_path_or_a_line_break_is_refused() {
        assert!(clean_attachment_name("../etc/passwd").is_err());
        assert!(clean_attachment_name("a\r\nBcc: x").is_err());
        assert!(clean_attachment_name("  ").is_err());
        assert!(clean_attachment_name(&"x".repeat(201)).is_err());
        assert_eq!(clean_attachment_name(" ok.txt ").unwrap(), "ok.txt");
    }

    #[test]
    fn a_message_checks_its_attachments() {
        let mut m = MailMessage::text("a@example.test", "Hi", "t");
        m.attachments = vec![MailAttachment {
            name: "a.txt".into(),
            content_type: "text/plain".into(),
            data: "not base64!".into(),
        }];
        assert!(m.validate().unwrap_err().to_string().contains("base64"));
        m.attachments = (0..=MAX_ATTACHMENTS)
            .map(|i| MailAttachment {
                name: format!("{i}.txt"),
                content_type: "text/plain".into(),
                data: STANDARD.encode(b"x"),
            })
            .collect();
        assert!(m.validate().unwrap_err().to_string().contains("too many"));
    }
}
