//! The new user notices (WordPress's `wp_new_user_notification`, `wp-includes/pluggable.php`).
//! When an administrator creates a user, the site's administrator is told that a user was
//! created, and the new user gets the account email with a link to set the password. Both are
//! sent with [`mc_send_mail`], so the active mail transport sends them.
//!
//! The link is one of Ignite's password reset links. The panel's reset page at
//! `/mc-admin/password/reset/<token>?email=` checks the token against the row in
//! `password_reset_tokens`, and this module writes that row as Ignite's forgot-password form
//! does: the token's argon2 hash ([`ignite_core::hash_password`]), replacing the email's earlier
//! row. So the same page sets the password. The link works for [`EXPIRE_MINUTES`], as Ignite's do.
//!
//! The notices are sent from [`send`], which logs what it cannot send; creating the user does not
//! wait on it to succeed.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use orbit_orm::{Database, Value, raw};

use crate::content::get_option;
use crate::hooks::Hooks;
use crate::mail::{MailMessage, mc_send_mail};

/// The panel's mount, where Ignite's reset page is (as in `admin::plugins`).
const ADMIN_PATH: &str = "/mc-admin";

/// How long a reset link works, in minutes. Ignite's forgot-password email says the same.
pub const EXPIRE_MINUTES: i64 = 60;

/// Sends the two notices for the user `user_id`: first to the site's administrator (the
/// `admin_email` option), then to the user, with the reset link. A notice that is not sent is
/// logged, and the other is still tried.
pub async fn send(db: &Database, hooks: &Hooks, user_id: i64) {
    if let Err(e) = prepare_and_send(db, hooks, user_id).await {
        log::error!("The new user notices could not be prepared: {e}");
    }
}

async fn prepare_and_send(db: &Database, hooks: &Hooks, user_id: i64) -> Result<(), String> {
    let Some((name, email)) = raw::fetch_optional::<(String, String)>(
        db,
        "SELECT name, email FROM users WHERE id = ?",
        &[Value::from(user_id)],
    )
    .await
    .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let site = text_option(db, "blogname").await?;
    let site = crate::text::decode_entities(&site);

    let admin = text_option(db, "admin_email").await?;
    if !admin.is_empty() {
        let message = MailMessage {
            to: vec![admin],
            subject: format!("[{site}] New User Registration"),
            text: Some(format!(
                "New user registration on your site {site}:\n\nUsername: {name}\n\nEmail: {email}\n"
            )),
            ..MailMessage::default()
        };
        if let Err(e) = mc_send_mail(db, hooks, message).await {
            log::error!("The new user notice to the administrator was not sent: {e}");
        }
    }

    let token = make_link(db, &email).await?;
    let home = text_option(db, "home").await?;
    let link = format!(
        "{}{ADMIN_PATH}/password/reset/{token}?email={}",
        home.trim_end_matches('/'),
        encode_query(&email)
    );
    let message = MailMessage {
        to: vec![email],
        subject: format!("[{site}] Your username and password info"),
        text: Some(format!(
            "Username: {name}\n\nTo set your password, visit the following address:\n\n{link}\n\n\
             This link will expire in {EXPIRE_MINUTES} minutes.\n"
        )),
        ..MailMessage::default()
    };
    if let Err(e) = mc_send_mail(db, hooks, message).await {
        log::error!("The new user's account email was not sent: {e}");
    }
    Ok(())
}

/// Makes the reset link for `email` as Ignite's forgot-password form does, replacing the
/// email's earlier row, and returns the token to put in the URL.
async fn make_link(db: &Database, email: &str) -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let hash = ignite_core::hash_password(&token).map_err(|e| e.to_string())?;
    raw::execute(
        db,
        "DELETE FROM password_reset_tokens WHERE email = ?",
        &[Value::from(email)],
    )
    .await
    .map_err(|e| e.to_string())?;
    raw::execute(
        db,
        "INSERT INTO password_reset_tokens (email, token, created_at) VALUES (?, ?, ?)",
        &[
            Value::from(email),
            Value::from(hash),
            Value::DateTime(Utc::now().naive_utc()),
        ],
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(token)
}

/// A text option, empty when it is not set or is not text.
async fn text_option(db: &Database, name: &str) -> Result<String, String> {
    match get_option(db, name).await {
        Ok(Some(value)) => Ok(value.as_str().unwrap_or_default().to_owned()),
        Ok(None) => Ok(String::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// `value` in a query string: every byte but the unreserved characters is percent-encoded.
fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::encode_query;

    #[test]
    fn an_email_is_encoded_as_the_reset_form_expects() {
        assert_eq!(encode_query("eddie@example.test"), "eddie%40example.test");
        assert_eq!(encode_query("a+b c@x.test"), "a%2Bb%20c%40x.test");
    }
}
