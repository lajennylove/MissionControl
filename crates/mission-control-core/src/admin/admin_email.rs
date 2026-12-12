//! The change of the site's administration email (Task A9), as WordPress makes it: a new address
//! typed on the General screen does not take effect until it is confirmed from that address.
//!
//! - [`request_admin_email_change`]: WordPress's `update_option_new_admin_email`
//!   (`wp-admin/includes/misc.php`), run when the General screen saves the field (WordPress's
//!   `new_admin_email` option, `wp-admin/options.php`'s `general` list). The address is kept in
//!   `new_admin_email`; when it is another valid address than `admin_email`, a hash and the
//!   address go in `adminhash`, and the new address gets "[Site] New Admin Email Address" with
//!   the confirmation link, `/mc-admin/options?adminhash=<hash>`.
//! - [`confirm_admin_email_change`]: `wp-admin/options.php` with `adminhash`. A link whose hash
//!   matches (compared in constant time, `hash_equals`) makes the address `admin_email` and
//!   deletes both options; the old address is then told, "[Site] Admin Email Changed"
//!   (WordPress's `wp_site_admin_email_change_notification`, `wp-includes/functions.php`, on
//!   `update_option_admin_email`).
//! - [`cancel_admin_email_change`]: `wp-admin/options.php` with `dismiss=new_admin_email`, the
//!   "Cancel request" link: both options are deleted.
//! - [`pending_admin_email`]: the address waiting for confirmation, which the General screen
//!   shows in its notices (`options-general.php`'s `$pending_new_admin_email`).
//!
//! The hash is 32 random hexadecimal characters, where WordPress's is the MD5 of the address,
//! the time and `wp_rand()`: as long, and not derived from anything guessable.
//!
//! The REST API's `email` setting writes `admin_email` directly, as WordPress's settings
//! endpoint does; it does not send the old address the "Admin Email Changed" notice yet (the
//! settings controller has no mail transport).

use orbit_orm::{Database, Error, Value as Sql, raw};
use serde_json::{Value, json};

use crate::content::{MetaError, delete_option, get_option, is_email, set_option};
use crate::hooks::Hooks;
use crate::mail::{MailMessage, mc_send_mail};
use crate::text::decode_entities;

/// The option that holds the address typed on the General screen.
pub const NEW_ADMIN_EMAIL: &str = "new_admin_email";

/// The option that holds the confirmation's hash and address: `{"hash": ..., "newemail": ...}`.
pub const ADMINHASH: &str = "adminhash";

/// The admin's path, where the confirmation link points.
const ADMIN_PATH: &str = "/mc-admin";

/// The General screen's notice after a confirmed change (`options-general.php`).
pub const ADMIN_EMAIL_UPDATED: &str = "Administration email updated.";

/// The field's description on the General screen.
pub const ADMIN_EMAIL_DESCRIPTION: &str = "This address is used for admin purposes. If you change \
     this, an email will be sent to your new address to confirm it. <strong>The new address will \
     not become active until confirmed.</strong>";

/// `update_option_new_admin_email`, for the address `value` typed on the General screen by user
/// `user_id`: stores it in `new_admin_email` and, when it is a valid address other than
/// `admin_email` and other than the one already waiting, stores `adminhash` and mails the
/// confirmation link to it. A value equal to the one already in `new_admin_email` changes
/// nothing, as WordPress's `update_option` runs its hook only on a change. Returns whether a
/// confirmation was asked for. A mail that is not sent is logged; the request stays, as
/// WordPress ignores `wp_mail`'s answer.
///
/// # Errors
///
/// The database's error.
pub async fn request_admin_email_change(
    db: &Database,
    hooks: Option<&Hooks>,
    value: &str,
    user_id: Option<i64>,
) -> Result<bool, Error> {
    let value = value.trim();
    let stored = text_option(db, NEW_ADMIN_EMAIL).await?;
    let had = option_exists(db, NEW_ADMIN_EMAIL).await?;
    if had && stored == value {
        return Ok(false);
    }
    set_option(db, NEW_ADMIN_EMAIL, &json!(value))
        .await
        .map_err(meta_error)?;
    if text_option(db, "admin_email").await? == value || !is_email(value) {
        return Ok(false);
    }
    let hash = new_hash()?;
    set_option(db, ADMINHASH, &json!({"hash": hash, "newemail": value}))
        .await
        .map_err(meta_error)?;

    let username = match user_id {
        Some(id) => raw::fetch_optional::<(String,)>(
            db,
            "SELECT name FROM users WHERE id = ?",
            &[Sql::from(id)],
        )
        .await?
        .map(|(name,)| name)
        .unwrap_or_default(),
        None => String::new(),
    };
    let home = text_option(db, "home").await?;
    let home = home.trim_end_matches('/');
    let blogname = decode_entities(&text_option(db, "blogname").await?);
    let link = format!("{home}{ADMIN_PATH}/options?adminhash={hash}");
    let text = format!(
        "Howdy,\n\n\
         A site administrator ({username}) recently requested to have the\n\
         administration email address changed on this site:\n\
         {home}\n\n\
         To confirm this change, please click on the following link:\n\
         {link}\n\n\
         You can safely ignore and delete this email if you do not want to\n\
         take this action.\n\n\
         This email has been sent to {value}\n\n\
         Regards,\n\
         All at {blogname}\n\
         {home}"
    );
    let site_title = if blogname.is_empty() {
        host_of(home)
    } else {
        blogname.clone()
    };
    let message = MailMessage {
        to: vec![value.to_owned()],
        subject: format!("[{site_title}] New Admin Email Address"),
        text: Some(text),
        ..MailMessage::default()
    };
    send(db, hooks, message, "the new admin email confirmation").await;
    Ok(true)
}

/// `options.php?adminhash=`: when `hash` matches the stored request, makes its address
/// `admin_email`, deletes `adminhash` and `new_admin_email`, and mails the old address the
/// "Admin Email Changed" notice (`wp_site_admin_email_change_notification`). Returns whether the
/// address changed.
///
/// # Errors
///
/// The database's error.
pub async fn confirm_admin_email_change(
    db: &Database,
    hooks: Option<&Hooks>,
    hash: &str,
) -> Result<bool, Error> {
    let stored = match get_option(db, ADMINHASH).await {
        Ok(value) => value,
        Err(MetaError::InvalidJson(_)) => None,
        Err(MetaError::Database(e)) => return Err(e),
    };
    let Some(Value::Object(details)) = stored else {
        return Ok(false);
    };
    let (Some(Value::String(expected)), Some(Value::String(new_email))) =
        (details.get("hash"), details.get("newemail"))
    else {
        return Ok(false);
    };
    if new_email.is_empty() || !hash_equals(expected, hash) {
        return Ok(false);
    }
    let old_email = text_option(db, "admin_email").await?;
    set_option(db, "admin_email", &json!(new_email))
        .await
        .map_err(meta_error)?;
    delete_option(db, ADMINHASH).await.map_err(meta_error)?;
    delete_option(db, NEW_ADMIN_EMAIL)
        .await
        .map_err(meta_error)?;
    if old_email != *new_email {
        site_admin_email_change_notification(db, hooks, &old_email, new_email).await?;
    }
    Ok(true)
}

/// `options.php?dismiss=new_admin_email`: cancels the waiting change, deleting `adminhash` and
/// `new_admin_email`.
///
/// # Errors
///
/// The database's error.
pub async fn cancel_admin_email_change(db: &Database) -> Result<(), Error> {
    delete_option(db, ADMINHASH).await.map_err(meta_error)?;
    delete_option(db, NEW_ADMIN_EMAIL)
        .await
        .map_err(meta_error)?;
    Ok(())
}

/// The address waiting for confirmation: `new_admin_email` when it is set and is not
/// `admin_email` (`options-general.php`'s `$pending_new_admin_email`).
///
/// # Errors
///
/// The database's error.
pub async fn pending_admin_email(db: &Database) -> Result<Option<String>, Error> {
    let new_email = text_option(db, NEW_ADMIN_EMAIL).await?;
    if new_email.is_empty() || new_email == text_option(db, "admin_email").await? {
        return Ok(None);
    }
    Ok(Some(new_email))
}

/// `wp_site_admin_email_change_notification`: tells `old_email` that the address is now
/// `new_email`. Not sent to an empty address or to WordPress's placeholder `you@example.com`.
async fn site_admin_email_change_notification(
    db: &Database,
    hooks: Option<&Hooks>,
    old_email: &str,
    new_email: &str,
) -> Result<(), Error> {
    if old_email.is_empty() || old_email == "you@example.com" {
        return Ok(());
    }
    let site_name = decode_entities(&text_option(db, "blogname").await?);
    let home = text_option(db, "home").await?;
    let text = format!(
        "Hi,\n\n\
         This notice confirms that the admin email address was changed on {site_name}.\n\n\
         The new admin email address is {new_email}.\n\n\
         This email has been sent to {old_email}\n\n\
         Regards,\n\
         All at {site_name}\n\
         {}",
        home.trim_end_matches('/')
    );
    let message = MailMessage {
        to: vec![old_email.to_owned()],
        subject: format!("[{site_name}] Admin Email Changed"),
        text: Some(text),
        ..MailMessage::default()
    };
    send(db, hooks, message, "the admin email change notice").await;
    Ok(())
}

/// Sends `message`, logging why it was not sent (no hooks, or the transport's error).
async fn send(db: &Database, hooks: Option<&Hooks>, message: MailMessage, what: &str) {
    let Some(hooks) = hooks else {
        log::error!("{what} was not sent: the settings screens have no mail transport");
        return;
    };
    if let Err(e) = mc_send_mail(db, hooks, message).await {
        log::error!("{what} was not sent: {e}");
    }
}

/// 32 random hexadecimal characters.
fn new_hash() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| Error::Database(sqlx::Error::Protocol(format!("no random bytes: {e}"))))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `a` and `b` are equal, compared in constant time for strings of one length.
fn hash_equals(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The host of the address `home`, for a site with no title (`parse_url( home_url(),
/// PHP_URL_HOST )`).
fn host_of(home: &str) -> String {
    let rest = home.split_once("://").map_or(home, |(_, rest)| rest);
    rest.split(['/', ':', '?', '#'])
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Whether option `name` is stored.
async fn option_exists(db: &Database, name: &str) -> Result<bool, Error> {
    match get_option(db, name).await {
        Ok(value) => Ok(value.is_some()),
        Err(MetaError::InvalidJson(_)) => Ok(true),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// A text option, empty when it is not set or is not text.
async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Value::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

fn meta_error(e: MetaError) -> Error {
    match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => Error::Database(sqlx::Error::Protocol(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_compare_whole() {
        assert!(hash_equals("abc", "abc"));
        assert!(!hash_equals("abc", "abd"));
        assert!(!hash_equals("abc", "ab"));
        assert_eq!(new_hash().unwrap().len(), 32);
    }

    #[test]
    fn the_host_is_the_site_address_without_scheme_port_or_path() {
        assert_eq!(host_of("https://example.test:8080/blog"), "example.test");
        assert_eq!(host_of("example.test"), "example.test");
    }
}
