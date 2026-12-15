//! SEO alerts, reading (c) (decided for Mission Control; see the status doc): the new problems
//! of a site audit (reading b) and the problems a post's save would add (reading a) are mailed to
//! the recipient set on SEO > Site audit. The mail goes through [`mc_send_mail`], so it leaves by
//! the site's mail transport, the Mail plugin's. Nothing is sent without a recipient, and nothing
//! is sent when there is nothing new.
//!
//! The recipient is the option [`OPTION`], as `{"email": ...}`.

use std::sync::Arc;

use orbit_orm::{Database, Error, Model};
use serde_json::{Value, json};

use super::audit::{self, Page, meta_text};
use super::editor_check;
use super::meta;
use crate::content::{
    MetaError, Post, get_option, get_post_meta, is_email, set_option, set_post_meta,
};
use crate::hooks::payloads::SavePost;
use crate::hooks::{DEFAULT_PRIORITY, Hooks, Owner};
use crate::mail::{MailMessage, mc_send_mail};

/// The option that holds the alert recipient.
pub const OPTION: &str = "mc_seo_alerts";

/// The recipient of the alerts, when one is set.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn recipient(db: &Database) -> Result<Option<String>, Error> {
    match get_option(db, OPTION).await {
        Ok(Some(value)) => Ok(value
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_owned)),
        Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// Sets the recipient; an empty address turns the alerts off.
///
/// # Errors
///
/// The address is not an address, or the database refused the write.
pub async fn save_recipient(db: &Database, email: &str) -> Result<(), String> {
    let email = email.trim();
    if !email.is_empty() && !is_email(email) {
        return Err("The alert recipient is an email address.".to_owned());
    }
    match set_option(db, OPTION, &json!({"email": email})).await {
        Ok(()) => Ok(()),
        Err(_) => Err("The recipient could not be saved.".to_owned()),
    }
}

/// Mails the problems scan `scan_id` found that the scan before it did not (reading b). Returns
/// whether a mail was sent: false without a recipient, without an earlier scan, or with nothing
/// new.
///
/// # Errors
///
/// The database, or the transport refused the mail (the message says why).
pub async fn send_scan_alert(db: &Database, hooks: &Hooks, scan_id: i64) -> Result<bool, String> {
    let Some(to) = recipient(db).await.map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let new = audit::new_since_previous(db, scan_id)
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if new.is_empty() {
        return Ok(false);
    }
    let lines: Vec<String> = new
        .iter()
        .map(|f| format!("{}: {}", f.title, f.message))
        .collect();
    let subject = format!("SEO alert: {} new problem(s) in the site audit", new.len());
    send(db, hooks, &to, &subject, &lines).await?;
    Ok(true)
}

/// The post meta that holds the problems a post had at its last save (the kinds, as a list): the
/// previous save that a later save is compared with.
pub const SNAPSHOT_META: &str = "mc_seo_alert_issues";

/// After a save of post `post_id` (the `mc_save_post` action): records the problems the post has
/// now, and mails the ones its previous save did not have (reading a). Returns whether a mail was
/// sent. The first save of a post only records its problems, so it mails nothing; a post with no
/// recipient, or nothing new, is not mailed.
///
/// # Errors
///
/// The database, or the transport refused the mail (the message says why).
pub async fn on_save(db: &Database, hooks: &Hooks, post_id: i64) -> Result<bool, String> {
    let post = Post::query()
        .where_in(Post::PRIMARY_KEY, vec![post_id])
        .get(db)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();
    let Some(post) = post else {
        return Ok(false);
    };
    let page = Page {
        title: post.title.clone(),
        seo_title: meta_text(db, post_id, meta::TITLE)
            .await
            .map_err(|e| e.to_string())?,
        description: meta_text(db, post_id, meta::DESCRIPTION)
            .await
            .map_err(|e| e.to_string())?,
        content: post.content.clone(),
    };
    let duplicate = editor_check::duplicate_title(db, post_id, &page)
        .await
        .map_err(|e| e.to_string())?;
    let issues = audit::check(&page, duplicate);
    let previous = snapshot(db, post_id).await?;
    let kinds: Vec<&str> = issues.iter().map(|issue| issue.kind).collect();
    set_post_meta(db, post_id, SNAPSHOT_META, &json!(kinds))
        .await
        .map_err(|e| e.to_string())?;
    let Some(previous) = previous else {
        return Ok(false);
    };
    let new: Vec<String> = issues
        .iter()
        .filter(|issue| !previous.iter().any(|kind| kind == issue.kind))
        .map(|issue| {
            let title = if page.title.trim().is_empty() {
                "Untitled".to_owned()
            } else {
                page.title.trim().to_owned()
            };
            format!("{title}: {}", issue.message)
        })
        .collect();
    if new.is_empty() {
        return Ok(false);
    }
    let Some(to) = recipient(db).await.map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let subject = format!("SEO alert: {} new problem(s) on a post", new.len());
    send(db, hooks, &to, &subject, &new).await?;
    Ok(true)
}

/// The problems the post had at its last save, when a save has recorded them.
async fn snapshot(db: &Database, post_id: i64) -> Result<Option<Vec<String>>, String> {
    match get_post_meta(db, post_id, SNAPSHOT_META).await {
        Ok(Some(Value::Array(kinds))) => Ok(Some(
            kinds
                .iter()
                .filter_map(|k| k.as_str().map(str::to_owned))
                .collect(),
        )),
        Ok(_) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Registers the save alert on the `mc_save_post` action: every post save runs [`on_save`].
pub fn register(hooks: Arc<Hooks>, db: Arc<Database>) {
    let shared = Arc::clone(&hooks);
    hooks.mc_add_action_as(
        Owner::Core,
        crate::hooks::names::MC_SAVE_POST,
        move |args: Arc<SavePost>| {
            let db = Arc::clone(&db);
            let hooks = Arc::clone(&shared);
            async move {
                if let Err(e) = on_save(&db, &hooks, args.post_id).await {
                    log::error!("The SEO alert for a saved post failed: {e}");
                }
            }
        },
        DEFAULT_PRIORITY,
    );
}

async fn send(
    db: &Database,
    hooks: &Hooks,
    to: &str,
    subject: &str,
    lines: &[String],
) -> Result<(), String> {
    let message = MailMessage::text(to, subject, lines.join("\n") + "\n");
    mc_send_mail(db, hooks, message)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}
