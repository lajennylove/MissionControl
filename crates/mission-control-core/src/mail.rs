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

use serde::{Deserialize, Serialize};

use crate::hooks::{Filter, Hooks};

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
pub async fn mc_send_mail(hooks: &Hooks, message: MailMessage) -> Result<String, MailError> {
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
