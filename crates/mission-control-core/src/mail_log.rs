//! The mail log (MC-T49, phase d): every attempt that [`crate::mail::mc_send_mail`] makes, sent
//! or failed, in the `mail_log` table. The plugin stores nothing: the core records the attempt,
//! the transport the site named (`MAIL_MAILER`), and the provider's id or the reason it failed.

use chrono::{DateTime, Utc};
use orbit_orm::{Database, Error, Value, raw};

/// The outcome of an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The transport accepted the message.
    Sent,
    /// The message was refused, or no transport answered.
    Failed,
}

impl Outcome {
    /// The word stored and shown: `sent` or `failed`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Failed => "failed",
        }
    }
}

/// One attempt, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Sent or failed.
    pub outcome: Outcome,
    /// The mailer the site named when the attempt was made.
    pub transport: Option<String>,
    /// The recipients (to, cc and bcc), comma-separated.
    pub recipients: String,
    /// The subject.
    pub subject: String,
    /// The provider's id, for a sent message.
    pub provider_id: Option<String>,
    /// The reason, for a failed one. Never a secret.
    pub error: Option<String>,
}

/// A row of the log, as the screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The row's id.
    pub id: i64,
    /// When the attempt was made (UTC).
    pub created_at: DateTime<Utc>,
    /// `sent` or `failed`.
    pub status: String,
    /// The mailer, if the site had one named.
    pub transport: Option<String>,
    /// The recipients.
    pub recipients: String,
    /// The subject.
    pub subject: String,
    /// The provider's id, for a sent message.
    pub provider_id: Option<String>,
    /// The reason, for a failed one.
    pub error: Option<String>,
}

/// Writes one attempt.
///
/// # Errors
///
/// The database refused the row.
pub async fn record(db: &Database, entry: &Entry) -> Result<(), Error> {
    let opt = |v: &Option<String>| v.clone().map(Value::from).unwrap_or(Value::Null);
    raw::execute(
        db,
        "INSERT INTO mail_log (created_at, status, transport, recipients, subject, provider_id, error) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            Value::DateTime(Utc::now().naive_utc()),
            Value::from(entry.outcome.as_str()),
            opt(&entry.transport),
            Value::from(entry.recipients.as_str()),
            Value::from(entry.subject.chars().take(255).collect::<String>()),
            opt(&entry.provider_id),
            opt(&entry.error),
        ],
    )
    .await?;
    Ok(())
}

/// One row as the database returns it: id, time, status, transport, recipients, subject,
/// provider id, and error.
type LogRecord = (
    i64,
    chrono::NaiveDateTime,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
);

/// The newest `limit` attempts, newest first.
///
/// # Errors
///
/// The database could not be read.
pub async fn recent(db: &Database, limit: i64) -> Result<Vec<Row>, Error> {
    let rows: Vec<LogRecord> = raw::fetch_all(
        db,
        "SELECT id, created_at, status, transport, recipients, subject, provider_id, error \
             FROM mail_log ORDER BY id DESC LIMIT ?",
        &[Value::Int(limit)],
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, created, status, transport, recipients, subject, provider_id, error)| Row {
                id,
                created_at: created.and_utc(),
                status,
                transport,
                recipients,
                subject,
                provider_id,
                error,
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_words_are_sent_and_failed() {
        assert_eq!(Outcome::Sent.as_str(), "sent");
        assert_eq!(Outcome::Failed.as_str(), "failed");
    }
}
