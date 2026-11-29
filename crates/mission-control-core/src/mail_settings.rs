//! The Mail settings the admin saves (MC-T49, phase f): the non-secret `MAIL_*` values (and the
//! API and OAuth names that are not secret), stored as options and read by the plugin through
//! `config-get`. A secret is never stored here: API keys, the SMTP password and the OAuth client
//! secret come from the `.env` file, and their presence is shown by name only.

use orbit_orm::Database;
use serde_json::Value;

use crate::content::{MetaError, delete_option, get_option, set_option};

/// The mailers `MAIL_MAILER` may name, as the plugin reads them.
pub const MAILERS: [&str; 16] = [
    "smtp",
    "emailit",
    "elasticemail",
    "mailgun",
    "mailersend",
    "mailjet",
    "mandrill",
    "postmark",
    "resend",
    "sendgrid",
    "sendpulse",
    "brevo",
    "smtp2go",
    "sparkpost",
    "gmail",
    "outlook",
];

/// The settings the screen saves, in the order it shows them. Every name is a non-secret option.
pub const SETTINGS: [&str; 35] = [
    "MAIL_DKIM_SELECTOR",
    "MAIL_MAILER",
    "MAIL_FROM_ADDRESS",
    "MAIL_FROM_NAME",
    "MAIL_HOST",
    "MAIL_PORT",
    "MAIL_ENCRYPTION",
    "MAIL_USERNAME",
    "MAIL_AUTH",
    "MAILGUN_DOMAIN",
    "MAILGUN_ENDPOINT",
    "SENDGRID_REGION",
    "SPARKPOST_REGION",
    "GMAIL_CLIENT_ID",
    "OUTLOOK_CLIENT_ID",
    "GMAIL_REFRESH_TOKEN",
    "OUTLOOK_REFRESH_TOKEN",
    "MAIL_PASSWORD",
    "EMAILIT_API_KEY",
    "ELASTICEMAIL_API_KEY",
    "MAILGUN_SECRET",
    "MAILERSEND_API_KEY",
    "MAILJET_API_KEY",
    "MAILJET_SECRET_KEY",
    "MANDRILL_SECRET",
    "POSTMARK_TOKEN",
    "RESEND_KEY",
    "SENDGRID_API_KEY",
    "SENDPULSE_API_KEY",
    "SENDPULSE_SECRET_KEY",
    "BREVO_API_KEY",
    "SMTP2GO_API_KEY",
    "SPARKPOST_API_KEY",
    "GMAIL_CLIENT_SECRET",
    "OUTLOOK_CLIENT_SECRET",
];

/// The settings that are secrets: entered on the Mail settings screen, stored sealed with the site
/// secret, and never shown in full (only the last four characters, once saved). Round 6: the
/// owner's rule is that no secret comes from `.env`.
pub const SECRETS: [&str; 20] = [
    "MAIL_PASSWORD",
    "EMAILIT_API_KEY",
    "ELASTICEMAIL_API_KEY",
    "MAILGUN_SECRET",
    "MAILERSEND_API_KEY",
    "MAILJET_API_KEY",
    "MAILJET_SECRET_KEY",
    "MANDRILL_SECRET",
    "POSTMARK_TOKEN",
    "RESEND_KEY",
    "SENDGRID_API_KEY",
    "SENDPULSE_API_KEY",
    "SENDPULSE_SECRET_KEY",
    "BREVO_API_KEY",
    "SMTP2GO_API_KEY",
    "SPARKPOST_API_KEY",
    "GMAIL_CLIENT_SECRET",
    "OUTLOOK_CLIENT_SECRET",
    "GMAIL_REFRESH_TOKEN",
    "OUTLOOK_REFRESH_TOKEN",
];

/// Whether `name` is a secret (sealed at rest).
pub fn is_secret(name: &str) -> bool {
    SECRETS.contains(&name)
}

/// The shown form of a saved secret: the last four characters, after a mask.
pub fn masked(plain: &str) -> String {
    let count = plain.chars().count();
    let last: String = plain.chars().skip(count.saturating_sub(4)).collect();
    format!("\u{2022}\u{2022}\u{2022}\u{2022}{last}")
}

/// What is saved for a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStatus {
    /// Nothing is saved.
    NotSet,
    /// Saved, and it opens with the site secret: the masked value.
    Set(String),
    /// Saved, but it does not open with the site secret (the key changed): enter it again.
    Unreadable,
}

/// The status of secret `name`, from the database and the site secret. The value is never
/// returned in full.
///
/// # Errors
///
/// The database could not be read.
pub async fn secret_status(
    db: &Database,
    name: &str,
    site_secret: &str,
) -> Result<SecretStatus, MetaError> {
    let stored = match get_option(db, name).await? {
        Some(Value::String(stored)) if !stored.is_empty() => stored,
        _ => return Ok(SecretStatus::NotSet),
    };
    Ok(match crate::secrets::reveal(&stored, site_secret) {
        Ok(plain) if !plain.is_empty() => SecretStatus::Set(masked(&plain)),
        Ok(_) => SecretStatus::NotSet,
        Err(_) => SecretStatus::Unreadable,
    })
}

/// The secrets each mailer needs (names only; the values are saved sealed).
pub fn secrets_of(mailer: &str) -> &'static [&'static str] {
    match mailer {
        "smtp" => &["MAIL_PASSWORD"],
        "emailit" => &["EMAILIT_API_KEY"],
        "elasticemail" => &["ELASTICEMAIL_API_KEY"],
        "mailgun" => &["MAILGUN_SECRET"],
        "mailersend" => &["MAILERSEND_API_KEY"],
        "mailjet" => &["MAILJET_API_KEY", "MAILJET_SECRET_KEY"],
        "mandrill" => &["MANDRILL_SECRET"],
        "postmark" => &["POSTMARK_TOKEN"],
        "resend" => &["RESEND_KEY"],
        "sendgrid" => &["SENDGRID_API_KEY"],
        "sendpulse" => &["SENDPULSE_API_KEY", "SENDPULSE_SECRET_KEY"],
        "brevo" => &["BREVO_API_KEY"],
        "smtp2go" => &["SMTP2GO_API_KEY"],
        "sparkpost" => &["SPARKPOST_API_KEY"],
        "gmail" => &["GMAIL_CLIENT_SECRET"],
        "outlook" => &["OUTLOOK_CLIENT_SECRET"],
        _ => &[],
    }
}

/// Checks one setting's value (trimmed; empty is allowed for every setting: it removes it).
///
/// # Errors
///
/// The name is not a setting, or the value is not one that setting takes; the message says which.
pub fn validate(name: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(());
    }
    let one_of = |allowed: &[&str]| -> Result<(), String> {
        if allowed.contains(&value) {
            Ok(())
        } else {
            Err(format!("{name} must be {}", allowed.join(", ")))
        }
    };
    let host = |v: &str| {
        !v.is_empty()
            && v.len() <= 253
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
    };
    let no_control = |v: &str| !v.chars().any(char::is_control);
    match name {
        "MAIL_MAILER" => one_of(&MAILERS),
        "MAIL_ENCRYPTION" => one_of(&["none", "null", "tls", "ssl"]),
        "MAIL_AUTH" => one_of(&["plain", "login"]),
        "SENDGRID_REGION" | "SPARKPOST_REGION" => one_of(&["us", "eu"]),
        "MAILGUN_ENDPOINT" => one_of(&["api.mailgun.net", "api.eu.mailgun.net"]),
        "MAIL_FROM_ADDRESS" => {
            if value.contains('@') && !value.contains(char::is_whitespace) && value.len() <= 254 {
                Ok(())
            } else {
                Err(format!("{name} must be an email address"))
            }
        }
        "MAIL_PORT" => match value.parse::<u16>() {
            Ok(port) if port > 0 => Ok(()),
            _ => Err(format!("{name} must be a port number from 1 to 65535")),
        },
        "MAIL_HOST" | "MAILGUN_DOMAIN" => {
            if host(value) {
                Ok(())
            } else {
                Err(format!("{name} must be a host name"))
            }
        }
        "MAIL_DKIM_SELECTOR" => {
            if value.len() <= 63
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                Ok(())
            } else {
                Err(format!(
                    "{name} must be a DKIM selector (letters, digits, - and _)"
                ))
            }
        }
        "MAIL_FROM_NAME"
        | "MAIL_USERNAME"
        | "GMAIL_CLIENT_ID"
        | "OUTLOOK_CLIENT_ID"
        | "GMAIL_REFRESH_TOKEN"
        | "OUTLOOK_REFRESH_TOKEN" => {
            if no_control(value) && value.len() <= 500 {
                Ok(())
            } else {
                Err(format!("{name} is not valid"))
            }
        }
        name if is_secret(name) => {
            if no_control(value) && value.len() <= 500 {
                Ok(())
            } else {
                Err(format!("{name} is not valid"))
            }
        }
        _ => Err(format!("{name} is not a Mail setting")),
    }
}

/// The saved value of each setting, as text: only the names with a value are returned.
///
/// # Errors
///
/// The database could not be read.
pub async fn load(db: &Database) -> Result<Vec<(String, String)>, MetaError> {
    let mut out = Vec::new();
    for name in SETTINGS {
        if let Some(Value::String(value)) = get_option(db, name).await? {
            out.push((name.to_owned(), value));
        }
    }
    Ok(out)
}

/// The plain text of a saved secret, for the transport or the OAuth exchange (the one place a
/// secret is opened for use). `None` when nothing is saved.
///
/// # Errors
///
/// The database could not be read, or the saved value does not open with `site_secret`.
pub async fn open_secret(
    db: &Database,
    name: &str,
    site_secret: &str,
) -> Result<Option<String>, String> {
    let stored = match get_option(db, name).await {
        Ok(Some(Value::String(stored))) if !stored.is_empty() => stored,
        Ok(_) => return Ok(None),
        Err(_) => return Err(format!("{name} could not be read")),
    };
    crate::secrets::reveal(&stored, site_secret)
        .map(|plain| (!plain.is_empty()).then_some(plain))
        .map_err(|_| {
            format!("{name} does not open with the site secret (IGNITE_SECRET_KEY): enter it again")
        })
}

/// Saves the given values. A plain setting is saved as it is (an empty value removes it). A
/// secret is sealed with `site_secret` before it is stored; an empty secret keeps what is saved,
/// and a name in `clear` removes it. Nothing is saved when any value is refused.
///
/// # Errors
///
/// A value is not valid (the message names it), the site secret is missing for a secret, or the
/// database refused a write. A message never holds a value.
pub async fn save(
    db: &Database,
    values: &[(String, String)],
    clear: &[String],
    site_secret: &str,
) -> Result<(), String> {
    for (name, value) in values {
        validate(name, value)?;
        if is_secret(name) && !value.trim().is_empty() && value.trim().chars().count() < 4 {
            return Err(format!("{name} is too short to be a key"));
        }
    }
    let mut sealed: Vec<(String, Option<String>)> = Vec::new();
    for (name, value) in values {
        let value = value.trim();
        if is_secret(name) {
            if value.is_empty() {
                continue; // kept as it is
            }
            if site_secret.is_empty() {
                return Err(
                    "the site secret (IGNITE_SECRET_KEY) is not set, so a secret cannot be saved"
                        .to_owned(),
                );
            }
            let stored = crate::secrets::seal(site_secret, value)
                .map_err(|_| format!("{name} could not be sealed"))?;
            sealed.push((name.clone(), Some(stored)));
        } else {
            sealed.push((name.clone(), (!value.is_empty()).then(|| value.to_owned())));
        }
    }
    for name in clear {
        if is_secret(name) {
            sealed.push((name.clone(), None));
        }
    }
    for (name, value) in sealed {
        let result = match value {
            Some(value) => set_option(db, &name, &Value::String(value)).await,
            None => delete_option(db, &name).await.map(|_| ()),
        };
        result.map_err(|_| format!("{name} could not be saved"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_values_are_checked_by_name() {
        assert!(validate("MAIL_MAILER", "smtp").is_ok());
        assert!(
            validate("MAIL_MAILER", "carrier-pigeon")
                .unwrap_err()
                .contains("MAIL_MAILER")
        );
        assert!(validate("MAIL_ENCRYPTION", "tls").is_ok());
        assert!(validate("MAIL_ENCRYPTION", "starttls").is_err());
        assert!(validate("MAIL_PORT", "587").is_ok());
        assert!(validate("MAIL_PORT", "0").is_err());
        assert!(validate("MAIL_PORT", "smtp").is_err());
        assert!(validate("MAIL_FROM_ADDRESS", "noreply@rocketboost.rs").is_ok());
        assert!(validate("MAIL_FROM_ADDRESS", "not an address").is_err());
        assert!(validate("MAIL_HOST", "smtp.example.test").is_ok());
        assert!(validate("MAIL_HOST", "smtp example").is_err());
        assert!(validate("MAIL_FROM_NAME", "Rocket\nBcc: x").is_err());
        assert!(
            validate("MAIL_PASSWORD", "secret-4444").is_ok(),
            "a secret is valid, and is sealed on save"
        );
        assert!(validate("MAIL_BOGUS", "x").is_err());
    }

    #[test]
    fn an_empty_value_is_allowed_for_every_setting() {
        assert!(validate("MAIL_PORT", "").is_ok());
        assert!(validate("MAIL_MAILER", "   ").is_ok());
    }

    #[test]
    fn a_secret_is_masked_to_its_last_four_characters() {
        assert_eq!(
            masked("sk-live-ABCD1234"),
            "\u{2022}\u{2022}\u{2022}\u{2022}1234"
        );
        assert_eq!(masked("ab"), "\u{2022}\u{2022}\u{2022}\u{2022}ab");
        assert!(is_secret("EMAILIT_API_KEY"));
        assert!(!is_secret("MAIL_HOST"));
    }

    #[test]
    fn every_mailer_names_its_secrets() {
        for mailer in MAILERS {
            assert!(!secrets_of(mailer).is_empty(), "{mailer} names no secret");
        }
        assert!(secrets_of("nothing").is_empty());
    }
}
