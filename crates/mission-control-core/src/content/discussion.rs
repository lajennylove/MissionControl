//! A post's discussion settings (Task A9): whether it takes comments (`comment_status`) and pings
//! (`ping_status`), each `open` or `closed`, as WordPress stores them in `wp_posts`.
//!
//! A new post takes the site's defaults from the Discussion screen, as WordPress's
//! `get_default_comment_status` (`wp-includes/comment.php`) gives them to `wp_insert_post` and
//! `get_default_post_to_edit` (`wp-admin/includes/post.php`): a page is always `closed`; a type
//! that supports comments (or, for pings, trackbacks) takes `default_comment_status` (or
//! `default_ping_status`); any other type is `closed`.
//!
//! Mission Control has no comments yet (design: comments are phase 2), so the stored status
//! decides nothing on the site; it is what the post's Discussion box and the REST API show, and
//! what the comments feature will read.

use std::collections::HashMap;

use orbit_orm::{Database, Error, Value as Sql, raw};
use serde_json::Value;

use super::meta::{MetaError, get_option};

/// The status of a post that takes comments or pings.
pub const OPEN: &str = "open";

/// The status of a post that does not.
pub const CLOSED: &str = "closed";

/// How many ids one read binds.
const IDS_CHUNK: usize = 500;

/// Which status [`get_default_comment_status`] gives: WordPress's `$comment_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentKind {
    /// A comment (`comment`): the `comments` support and `default_comment_status`.
    Comment,
    /// A pingback or trackback: the `trackbacks` support and `default_ping_status`.
    Ping,
}

/// A post's two discussion statuses, each [`OPEN`] or [`CLOSED`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discussion {
    /// `comment_status`.
    pub comment_status: String,
    /// `ping_status`.
    pub ping_status: String,
}

impl Default for Discussion {
    /// Both closed, the column default.
    fn default() -> Self {
        Self {
            comment_status: CLOSED.to_owned(),
            ping_status: CLOSED.to_owned(),
        }
    }
}

/// The status a new post of `post_type` starts with, as WordPress's `get_default_comment_status`:
/// [`CLOSED`] for a page, the site's `default_comment_status` (or `default_ping_status` for
/// [`CommentKind::Ping`]) for a type that `supports` comments (or trackbacks), and [`CLOSED`]
/// otherwise. An option that is not set reads as WordPress installs it, `open`.
///
/// # Errors
///
/// The database's error while reading the option; a stored value that is not JSON reads as
/// unset.
pub async fn get_default_comment_status(
    db: &Database,
    post_type: &str,
    supports: bool,
    kind: CommentKind,
) -> Result<&'static str, Error> {
    if post_type == "page" || !supports {
        return Ok(CLOSED);
    }
    let option = match kind {
        CommentKind::Comment => "default_comment_status",
        CommentKind::Ping => "default_ping_status",
    };
    let value = match get_option(db, option).await {
        Ok(value) => value,
        Err(MetaError::InvalidJson(_)) => None,
        Err(MetaError::Database(e)) => return Err(e),
    };
    Ok(match value {
        None => OPEN,
        Some(Value::String(s)) if s == OPEN => OPEN,
        Some(_) => CLOSED,
    })
}

/// `value` as a status: [`OPEN`] for `open`, [`CLOSED`] for anything else.
fn status_of(value: &str) -> &'static str {
    if value == OPEN { OPEN } else { CLOSED }
}

/// The discussion statuses of post `post_id`, or `None` when there is no such post.
///
/// # Errors
///
/// The database's error.
pub async fn post_discussion(db: &Database, post_id: i64) -> Result<Option<Discussion>, Error> {
    Ok(post_discussions(db, &[post_id]).await?.remove(&post_id))
}

/// The discussion statuses of the posts `ids`, by id; an id with no post is left out.
///
/// # Errors
///
/// The database's error.
pub async fn post_discussions(
    db: &Database,
    ids: &[i64],
) -> Result<HashMap<i64, Discussion>, Error> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(IDS_CHUNK) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let binds: Vec<Sql> = chunk.iter().map(|id| Sql::from(*id)).collect();
        let rows: Vec<(i64, String, String)> = raw::fetch_all(
            db,
            &format!("SELECT id, comment_status, ping_status FROM posts WHERE id IN ({marks})"),
            &binds,
        )
        .await?;
        for (id, comment, ping) in rows {
            out.insert(
                id,
                Discussion {
                    comment_status: status_of(&comment).to_owned(),
                    ping_status: status_of(&ping).to_owned(),
                },
            );
        }
    }
    Ok(out)
}

/// Writes the statuses given of post `post_id`; `None` leaves that one as it is. A value that is
/// not `open` is stored as `closed`, as WordPress's post form does with an unticked box.
///
/// # Errors
///
/// The database's error.
pub async fn set_post_discussion(
    db: &Database,
    post_id: i64,
    comment_status: Option<&str>,
    ping_status: Option<&str>,
) -> Result<(), Error> {
    if let Some(status) = comment_status {
        raw::execute(
            db,
            "UPDATE posts SET comment_status = ? WHERE id = ?",
            &[Sql::from(status_of(status)), Sql::from(post_id)],
        )
        .await?;
    }
    if let Some(status) = ping_status {
        raw::execute(
            db,
            "UPDATE posts SET ping_status = ? WHERE id = ?",
            &[Sql::from(status_of(status)), Sql::from(post_id)],
        )
        .await?;
    }
    Ok(())
}

/// Writes the site's defaults ([`get_default_comment_status`]) to the new post `post_id` of
/// `post_type`, which `comments` and `trackbacks` say the type supports: what `wp_insert_post`
/// does for a post created without a status.
///
/// # Errors
///
/// The database's error.
pub async fn apply_default_discussion(
    db: &Database,
    post_id: i64,
    post_type: &str,
    comments: bool,
    trackbacks: bool,
) -> Result<(), Error> {
    let comment = get_default_comment_status(db, post_type, comments, CommentKind::Comment).await?;
    let ping = get_default_comment_status(db, post_type, trackbacks, CommentKind::Ping).await?;
    set_post_discussion(db, post_id, Some(comment), Some(ping)).await
}
