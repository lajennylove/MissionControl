//! The comment notices of the Discussion screen's "Email me whenever" options (Task A9), as
//! WordPress sends them:
//!
//! - **"Anyone posts a comment"** (`comments_notify`): [`mc_new_comment_notify_postauthor`] mails
//!   the post's author about an approved comment ([`mc_notify_postauthor`]), from WordPress's
//!   `wp_new_comment_notify_postauthor` (`wp-includes/comment.php`) and `wp_notify_postauthor`
//!   (`wp-includes/pluggable.php`). The recipient is the post's author, not `admin_email`, as in
//!   WordPress; the author is left out when they wrote the comment, when they are the user who
//!   approved it, or when they may no longer read the post.
//! - **"A comment is held for moderation"** (`moderation_notify`): [`mc_new_comment_notify_moderator`]
//!   mails a pending comment to the site's `admin_email`, and to the post's author when they may
//!   edit the comment and their address is another ([`mc_notify_moderator`]), from WordPress's
//!   `wp_new_comment_notify_moderator` and `wp_notify_moderator`.
//!
//! The text, the subjects and the links are WordPress's, with the admin's paths without `.php`
//! (`/mc-admin/comment?action=approve&c=7`), as the other admin links are.
//!
//! Mission Control has no comments yet (design: comments with moderation are phase 2): there is
//! no comments table, comment form or moderation queue, so nothing calls these functions yet. The
//! comment is given as a [`Comment`], and the number of comments waiting as a count. The comments
//! feature calls [`mc_new_comment_notify_moderator`] and [`mc_new_comment_notify_postauthor`]
//! where WordPress's `comment_post` action does, after a comment is stored. Left out until then:
//! WordPress's filters on these notices (`notify_moderator`, `notify_post_author`,
//! `comment_notification_recipients`, `comment_moderation_recipients`, the `_text`, `_subject`
//! and `_headers` filters), the reverse DNS name of the author's IP address (the address is shown
//! in its place, as `gethostbyaddr` gives it when the name is unknown), and the comment page in
//! the comment's link.

use orbit_orm::{Database, Error, Model, Value as Sql, raw};
use serde_json::Value;

use crate::admin::post_tools::SiteLinks;
use crate::content::{MetaError, Post, get_option};
use crate::front::post_links;
use crate::hooks::Hooks;
use crate::mail::{MailMessage, mc_send_mail};
use crate::text::decode_entities;
use crate::users::{Object, UserRoles, can};

/// The admin's path, which the moderation links are under.
const ADMIN_PATH: &str = "/mc-admin";

/// A comment the notices are about, with the fields of WordPress's `wp_comments` they read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comment {
    /// `comment_ID`.
    pub id: i64,
    /// `comment_post_ID`.
    pub post_id: i64,
    /// `comment_type`: `comment` (or empty), `pingback`, `trackback` or `note`.
    pub comment_type: String,
    /// `comment_approved`: `1` approved, `0` pending, `spam` or `trash`.
    pub approved: String,
    /// `comment_author`, the name given.
    pub author: String,
    /// `comment_author_email`.
    pub author_email: String,
    /// `comment_author_url`.
    pub author_url: String,
    /// `comment_author_IP`.
    pub author_ip: String,
    /// `comment_content`.
    pub content: String,
    /// `comment_parent`: the comment it replies to, or 0.
    pub parent: i64,
    /// `user_id`: the signed-in user who wrote it, or 0.
    pub user_id: i64,
}

/// What the notices need from the app: the database, the hooks the mail transport is on, and
/// where users' roles come from (to check the author's capabilities).
#[derive(Clone, Copy)]
pub struct Notifier<'a> {
    /// The site's database.
    pub db: &'a Database,
    /// The hooks [`mc_send_mail`] runs the transport on.
    pub hooks: &'a Hooks,
    /// The users' roles.
    pub user_roles: &'a dyn UserRoles,
}

/// `wp_new_comment_notify_moderator`: mails the moderators about `comment` when it is pending
/// (`comment_approved` is `0`), with [`mc_notify_moderator`]. `waiting` is the number of
/// comments waiting for approval. Returns whether the notice was handled; `false` for a comment
/// that is not pending.
///
/// # Errors
///
/// The database's error.
pub async fn mc_new_comment_notify_moderator(
    notifier: Notifier<'_>,
    comment: &Comment,
    waiting: i64,
) -> Result<bool, Error> {
    if comment.approved != "0" {
        return Ok(false);
    }
    mc_notify_moderator(notifier, comment, waiting).await
}

/// `wp_new_comment_notify_postauthor`: mails the post's author about `comment` when it is
/// approved and `comments_notify` is on, with [`mc_notify_postauthor`]. `acting_user` is the
/// signed-in user who stored or approved it, if any. Returns whether a notice was sent.
///
/// # Errors
///
/// The database's error.
pub async fn mc_new_comment_notify_postauthor(
    notifier: Notifier<'_>,
    comment: &Comment,
    acting_user: Option<i64>,
) -> Result<bool, Error> {
    let maybe_notify = if comment.comment_type == "note" {
        flag_option(notifier.db, "wp_notes_notify", true).await?
    } else if comment.approved != "1" {
        false
    } else {
        flag_option(notifier.db, "comments_notify", true).await?
    };
    if !maybe_notify {
        return Ok(false);
    }
    mc_notify_postauthor(notifier, comment, acting_user).await
}

/// `wp_notify_moderator`: when `moderation_notify` is on, mails `comment` to `admin_email` and
/// to the post's author when they may edit the comment (`edit_comment`, which is `edit_post` on
/// its post) and their address is another, with the links to approve, trash or mark it as spam.
/// Returns `true`, as WordPress does, also when the option is off.
///
/// # Errors
///
/// The database's error.
pub async fn mc_notify_moderator(
    notifier: Notifier<'_>,
    comment: &Comment,
    waiting: i64,
) -> Result<bool, Error> {
    let db = notifier.db;
    if !flag_option(db, "moderation_notify", true).await? {
        return Ok(true);
    }
    let Some(post) = Post::query().find(db, comment.post_id).await? else {
        return Ok(true);
    };
    let admin_email = text_option(db, "admin_email").await?;
    let mut emails = vec![admin_email.clone()];
    if let Some(author_email) = user_email(db, post.author_id).await?
        && !author_email.is_empty()
        && may(notifier, post.author_id, "edit_post", &post).await?
        && !author_email.eq_ignore_ascii_case(&admin_email)
    {
        emails.push(author_email);
    }
    let blogname = decode_entities(&text_option(db, "blogname").await?);
    let links = SiteLinks::load(db).await?;
    let permalink = permalink(db, &links, &post).await?;
    let admin = format!("{}{ADMIN_PATH}", links.home);
    let fields = Fields::of(comment);
    let title = &post.title;
    let mut text = match comment.comment_type.as_str() {
        kind @ ("trackback" | "pingback") => {
            let name = if kind == "trackback" {
                "trackback"
            } else {
                "pingback"
            };
            let label = if kind == "trackback" {
                "Trackback"
            } else {
                "Pingback"
            };
            format!(
                "A new {name} on the post \"{title}\" is waiting for your approval\r\n\
                 {permalink}\r\n\r\n\
                 Website: {} (IP address: {}, {})\r\n\
                 URL: {}\r\n\
                 {label} excerpt: \r\n{}\r\n\r\n",
                fields.author, comment.author_ip, comment.author_ip, fields.url, fields.content
            )
        }
        _ => {
            let mut text = format!(
                "A new comment on the post \"{title}\" is waiting for your approval\r\n\
                 {permalink}\r\n\r\n\
                 Author: {} (IP address: {}, {})\r\n\
                 Email: {}\r\n\
                 URL: {}\r\n",
                fields.author, comment.author_ip, comment.author_ip, fields.email, fields.url
            );
            if comment.parent != 0 {
                text.push_str(&format!(
                    "In reply to: {admin}/comment?action=editcomment&c={}#wpbody-content\r\n",
                    comment.parent
                ));
            }
            text.push_str(&format!("Comment: \r\n{}\r\n\r\n", fields.content));
            text
        }
    };
    let id = comment.id;
    text.push_str(&format!(
        "Approve it: {admin}/comment?action=approve&c={id}#wpbody-content\r\n\
         Trash it: {admin}/comment?action=trash&c={id}#wpbody-content\r\n\
         Spam it: {admin}/comment?action=spam&c={id}#wpbody-content\r\n"
    ));
    let noun = if waiting == 1 {
        "comment is"
    } else {
        "comments are"
    };
    text.push_str(&format!(
        "Currently {waiting} {noun} waiting for approval. Please visit the moderation panel:\r\n\
         {admin}/edit-comments?comment_status=moderated#wpbody-content\r\n"
    ));
    let subject = format!("[{blogname}] Please moderate: \"{title}\"");
    for email in emails.into_iter().filter(|e| !e.is_empty()) {
        send(notifier, email, subject.clone(), text.clone(), Vec::new()).await;
    }
    Ok(true)
}

/// `wp_notify_postauthor`: mails `comment` to the post's author, with the links to the
/// comments and, when the author may edit the comment, to trash it or mark it as spam. The
/// author is left out when they wrote the comment, when they are `acting_user` (they moderated
/// it), or when they may not read the post. Returns whether a notice was sent.
///
/// # Errors
///
/// The database's error.
pub async fn mc_notify_postauthor(
    notifier: Notifier<'_>,
    comment: &Comment,
    acting_user: Option<i64>,
) -> Result<bool, Error> {
    let db = notifier.db;
    if comment.post_id == 0 {
        return Ok(false);
    }
    let Some(post) = Post::query().find(db, comment.post_id).await? else {
        return Ok(false);
    };
    let Some(email) = user_email(db, post.author_id)
        .await?
        .filter(|e| !e.is_empty())
    else {
        return Ok(false);
    };
    if comment.user_id == post.author_id
        || acting_user == Some(post.author_id)
        || !may(notifier, post.author_id, "read_post", &post).await?
    {
        return Ok(false);
    }
    let blogname = decode_entities(&text_option(db, "blogname").await?);
    let links = SiteLinks::load(db).await?;
    let permalink = permalink(db, &links, &post).await?;
    let admin = format!("{}{ADMIN_PATH}", links.home);
    let fields = Fields::of(comment);
    let title = &post.title;
    let ip = &comment.author_ip;
    let (mut text, subject) = match comment.comment_type.as_str() {
        kind @ ("trackback" | "pingback") => {
            let label = if kind == "trackback" {
                "Trackback"
            } else {
                "Pingback"
            };
            (
                format!(
                    "New {kind} on your post \"{title}\"\r\n\
                     Website: {} (IP address: {ip}, {ip})\r\n\
                     URL: {}\r\n\
                     Comment: \r\n{}\r\n\r\n\
                     You can see all {kind}s on this post here:\r\n",
                    fields.author, fields.url, fields.content
                ),
                format!("[{blogname}] {label}: \"{title}\""),
            )
        }
        "note" => (
            format!(
                "New note on your post \"{title}\"\r\n\
                 Author: {} (IP address: {ip}, {ip})\r\n\
                 Email: {}\r\n\
                 Note: \r\n{}\r\n\r\n\
                 You can see all notes on this post here:\r\n",
                fields.author,
                fields.email,
                if fields.content.is_empty() {
                    "resolved/reopened"
                } else {
                    &fields.content
                }
            ),
            format!("[{blogname}] Note: \"{title}\""),
        ),
        _ => {
            let mut text = format!(
                "New comment on your post \"{title}\"\r\n\
                 Author: {} (IP address: {ip}, {ip})\r\n\
                 Email: {}\r\n\
                 URL: {}\r\n",
                fields.author, fields.email, fields.url
            );
            if comment.parent != 0 && may(notifier, post.author_id, "edit_post", &post).await? {
                text.push_str(&format!(
                    "In reply to: {admin}/comment?action=editcomment&c={}#wpbody-content\r\n",
                    comment.parent
                ));
            }
            text.push_str(&format!(
                "Comment: \r\n{}\r\n\r\nYou can see all comments on this post here:\r\n",
                fields.content
            ));
            (text, format!("[{blogname}] Comment: \"{title}\""))
        }
    };
    if comment.comment_type == "note" {
        text.push_str(&format!("{admin}/post?post={}&action=edit\r\n", post.id));
    } else {
        text.push_str(&format!(
            "{permalink}#comments\r\n\r\nPermalink: {permalink}#comment-{}\r\n",
            comment.id
        ));
        if may(notifier, post.author_id, "edit_post", &post).await? {
            let id = comment.id;
            text.push_str(&format!(
                "Trash it: {admin}/comment?action=trash&c={id}#wpbody-content\r\n\
                 Spam it: {admin}/comment?action=spam&c={id}#wpbody-content\r\n"
            ));
        }
    }
    // WordPress's From is the comment author's name at the site's `wordpress@` address; here
    // the transport's sender is used (a plugin sets the site's From), with Reply-To the
    // commenter's address when it is one, as WordPress sets it.
    let mut headers = Vec::new();
    if crate::content::is_email(&fields.email) {
        let reply_to = if fields.author.is_empty() {
            fields.email.clone()
        } else {
            format!("\"{}\" <{}>", fields.email, fields.email)
        };
        headers.push(("Reply-To".to_owned(), reply_to));
    }
    Ok(send(notifier, email, subject, text, headers).await)
}

/// The comment's author fields as WordPress puts them in a notice: on one line each (line
/// breaks taken out of the name, email and URL, `$isolate_header_value`), and the text with its
/// entities decoded.
struct Fields {
    author: String,
    email: String,
    url: String,
    content: String,
}

impl Fields {
    fn of(comment: &Comment) -> Self {
        let one_line = |value: &str| {
            value
                .split(['\r', '\n'])
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_owned()
        };
        Self {
            author: one_line(&comment.author),
            email: one_line(&comment.author_email),
            url: one_line(&comment.author_url),
            content: decode_entities(&comment.content),
        }
    }
}

/// Sends one notice, logging a failure; returns whether it was sent.
async fn send(
    notifier: Notifier<'_>,
    to: String,
    subject: String,
    text: String,
    headers: Vec<(String, String)>,
) -> bool {
    let message = MailMessage {
        to: vec![to],
        subject,
        text: Some(text),
        headers,
        ..MailMessage::default()
    };
    match mc_send_mail(notifier.db, notifier.hooks, message).await {
        Ok(_) => true,
        Err(e) => {
            log::error!("A comment notice was not sent: {e}");
            false
        }
    }
}

/// Whether user `user_id` has `cap` (`edit_post` or `read_post`) on `post`.
async fn may(notifier: Notifier<'_>, user_id: i64, cap: &str, post: &Post) -> Result<bool, Error> {
    let caps = notifier
        .user_roles
        .roles(notifier.db, user_id)
        .await?
        .user_caps(user_id);
    Ok(can(&caps, cap, Some(&Object::Post(post))))
}

/// The address of user `user_id`, or `None` when there is no such user.
async fn user_email(db: &Database, user_id: i64) -> Result<Option<String>, Error> {
    raw::fetch_optional::<(String,)>(
        db,
        "SELECT email FROM users WHERE id = ?",
        &[Sql::from(user_id)],
    )
    .await
    .map(|row| row.map(|(email,)| email))
}

/// `post`'s link, as `get_permalink` gives it, with the site address.
async fn permalink(db: &Database, links: &SiteLinks, post: &Post) -> Result<String, Error> {
    let paths = post_links(db, &links.structure, std::slice::from_ref(post)).await?;
    Ok(format!(
        "{}{}",
        links.home,
        paths.into_iter().next().unwrap_or_default()
    ))
}

/// A text option, empty when it is not set or is not text.
async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Value::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// A yes/no option as WordPress reads it (`(bool) get_option()`): `default` when it is not set.
async fn flag_option(db: &Database, name: &str, default: bool) -> Result<bool, Error> {
    Ok(match get_option(db, name).await {
        Ok(None) | Err(MetaError::InvalidJson(_)) => default,
        Ok(Some(value)) => match value {
            Value::Bool(b) => b,
            Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
            Value::String(s) => !s.is_empty() && s != "0",
            Value::Null => false,
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
        },
        Err(MetaError::Database(e)) => return Err(e),
    })
}
