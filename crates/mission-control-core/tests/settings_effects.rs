//! Task A9: the settings that were stored with no effect now act as WordPress's do.
//!
//! - `default_comment_status` and `default_ping_status` are a new post's discussion statuses
//!   (`get_default_comment_status`, `wp-includes/comment.php`).
//! - `moderation_notify` and `comments_notify` decide the comment notices (`wp_notify_moderator`
//!   and `wp_notify_postauthor`, `wp-includes/pluggable.php`).
//! - A new `admin_email` waits for its confirmation (`update_option_new_admin_email`,
//!   `wp-admin/includes/misc.php`; `wp-admin/options.php`'s `adminhash`), and the old address is
//!   told of the change (`wp_site_admin_email_change_notification`).
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mission_control_core::admin::admin_email::{
    ADMINHASH, NEW_ADMIN_EMAIL, cancel_admin_email_change, confirm_admin_email_change,
    pending_admin_email, request_admin_email_change,
};
use mission_control_core::comments::{
    Comment, Notifier, mc_new_comment_notify_moderator, mc_new_comment_notify_postauthor,
    mc_notify_moderator, mc_notify_postauthor,
};
use mission_control_core::content::{
    CLOSED, CommentKind, NewPost, OPEN, Post, PostStatus, apply_default_discussion,
    get_default_comment_status, get_option, post_discussion, set_option, set_post_discussion,
};
use mission_control_core::hooks::{DEFAULT_PRIORITY, Hooks, Owner};
use mission_control_core::mail::{MAIL_TRANSPORT, MailMessage};
use mission_control_core::migrations::migrator;
use mission_control_core::users::{ADMINISTRATOR, EDITOR, InMemoryUserRoles, RoleAssignment};
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, raw};
use serde_json::{Value, json};

type Sent = Arc<Mutex<Vec<MailMessage>>>;

async fn setup(db: &Database) {
    create_users_table(db).await;
    migrator()
        .unwrap()
        .run(db)
        .await
        .expect("runs the migrations");
}

/// A user named `name`, with an address no other run has used; returns the id and the address.
async fn user(db: &Database, name: &str) -> (i64, String) {
    let email = unique_email(name);
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[name.into(), email.clone().into(), "hash".into()],
    )
    .await
    .expect("inserts a user");
    let id = raw::fetch_scalar(
        db,
        "SELECT id FROM users WHERE email = ?",
        &[email.clone().into()],
    )
    .await
    .expect("reads the user id");
    (id, email)
}

/// Hooks with a fake mail transport that keeps each message.
fn transport() -> (Hooks, Sent) {
    let hooks = Hooks::new();
    let sent: Sent = Arc::default();
    let seen = Arc::clone(&sent);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            let mut seen = seen.lock().unwrap();
            seen.push(t.message.clone());
            t.id = Some(format!("fake-{}", seen.len()));
            t
        },
    );
    (hooks, sent)
}

fn taken(sent: &Sent) -> Vec<MailMessage> {
    std::mem::take(&mut *sent.lock().unwrap())
}

async fn option(db: &Database, name: &str) -> Option<Value> {
    get_option(db, name).await.expect("reads the option")
}

async fn site(db: &Database) {
    for (name, value) in [
        ("blogname", "Tom &amp; Jerry"),
        ("home", "https://example.test"),
        ("admin_email", "owner@example.test"),
    ] {
        set_option(db, name, &json!(value)).await.unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// default_comment_status and default_ping_status

#[tokio::test]
async fn new_posts_take_the_discussion_defaults_as_get_default_comment_status_gives_them() {
    let test = database().await;
    let db = test.db();
    setup(db).await;

    // Not set: WordPress installs both as `open`.
    let status = |post_type: &'static str, supports: bool, kind: CommentKind| async move {
        get_default_comment_status(db, post_type, supports, kind)
            .await
            .unwrap()
    };
    assert_eq!(status("post", true, CommentKind::Comment).await, OPEN);
    assert_eq!(status("post", true, CommentKind::Ping).await, OPEN);
    // A page is always closed, and so is a type without the support.
    assert_eq!(status("page", true, CommentKind::Comment).await, CLOSED);
    assert_eq!(status("book", false, CommentKind::Comment).await, CLOSED);

    set_option(db, "default_comment_status", &json!("closed"))
        .await
        .unwrap();
    set_option(db, "default_ping_status", &json!("open"))
        .await
        .unwrap();
    assert_eq!(status("post", true, CommentKind::Comment).await, CLOSED);
    assert_eq!(status("post", true, CommentKind::Ping).await, OPEN);
    assert_eq!(status("book", true, CommentKind::Ping).await, OPEN);

    // A post row starts closed; the defaults are written by the paths that know the type.
    let (author, _) = user(db, "ann").await;
    let post = Post::create(db, NewPost::new(author, "post"))
        .await
        .unwrap();
    let read = post_discussion(db, post.id).await.unwrap().unwrap();
    assert_eq!(
        (read.comment_status.as_str(), read.ping_status.as_str()),
        (CLOSED, CLOSED)
    );
    set_option(db, "default_comment_status", &json!("open"))
        .await
        .unwrap();
    apply_default_discussion(db, post.id, "post", true, true)
        .await
        .unwrap();
    let read = post_discussion(db, post.id).await.unwrap().unwrap();
    assert_eq!(
        (read.comment_status.as_str(), read.ping_status.as_str()),
        (OPEN, OPEN)
    );
    // A page stays closed whatever the defaults.
    let page = Post::create(db, NewPost::new(author, "page"))
        .await
        .unwrap();
    apply_default_discussion(db, page.id, "page", true, false)
        .await
        .unwrap();
    let read = post_discussion(db, page.id).await.unwrap().unwrap();
    assert_eq!(
        (read.comment_status.as_str(), read.ping_status.as_str()),
        (CLOSED, CLOSED)
    );

    // The post form's boxes: one written, the other left; anything but `open` is `closed`.
    set_post_discussion(db, post.id, Some("closed"), None)
        .await
        .unwrap();
    let read = post_discussion(db, post.id).await.unwrap().unwrap();
    assert_eq!(
        (read.comment_status.as_str(), read.ping_status.as_str()),
        (CLOSED, OPEN)
    );
    set_post_discussion(db, post.id, Some("open"), Some("maybe"))
        .await
        .unwrap();
    let read = post_discussion(db, post.id).await.unwrap().unwrap();
    assert_eq!(
        (read.comment_status.as_str(), read.ping_status.as_str()),
        (OPEN, CLOSED)
    );
    assert!(post_discussion(db, 999_999).await.unwrap().is_none());
}

// ---------------------------------------------------------------------------------------------
// comments_notify and moderation_notify

fn comment(post_id: i64, approved: &str) -> Comment {
    Comment {
        id: 7,
        post_id,
        comment_type: "comment".to_owned(),
        approved: approved.to_owned(),
        author: "Vera\r\nVisitor".to_owned(),
        author_email: "vera@example.test".to_owned(),
        author_url: "https://vera.example.test".to_owned(),
        author_ip: "192.0.2.4".to_owned(),
        content: "Nice post &amp; thanks".to_owned(),
        parent: 0,
        user_id: 0,
    }
}

/// A site with an administrator (the admin email) and an editor who wrote a published post;
/// returns the administrator's id, the post, the roles and the editor's address.
async fn comment_site(db: &Database) -> (i64, Post, InMemoryUserRoles, String) {
    setup(db).await;
    site(db).await;
    let (admin, _) = user(db, "owner").await;
    let (editor, editor_email) = user(db, "eddie").await;
    let roles = InMemoryUserRoles::new();
    roles.assign(admin, RoleAssignment::new([ADMINISTRATOR], BTreeMap::new()));
    roles.assign(editor, RoleAssignment::new([EDITOR], BTreeMap::new()));
    let post = Post::create(
        db,
        NewPost {
            status: PostStatus::Publish,
            title: "Hello world".into(),
            slug: "hello-world".into(),
            ..NewPost::new(editor, "post")
        },
    )
    .await
    .unwrap();
    (admin, post, roles, editor_email)
}

#[tokio::test]
async fn moderation_notify_mails_a_held_comment_to_the_admin_email_and_the_post_author() {
    let test = database().await;
    let db = test.db();
    let (_, post, roles, editor_email) = comment_site(db).await;
    let (hooks, sent) = transport();
    let notifier = Notifier {
        db,
        hooks: &hooks,
        user_roles: &roles,
    };

    // On by default (WordPress installs `moderation_notify` as 1).
    assert!(
        mc_new_comment_notify_moderator(notifier, &comment(post.id, "0"), 1)
            .await
            .unwrap()
    );
    let mails = taken(&sent);
    let to: Vec<&str> = mails.iter().map(|m| m.to[0].as_str()).collect();
    assert_eq!(to, ["owner@example.test", editor_email.as_str()]);
    let mail = &mails[0];
    assert_eq!(
        mail.subject,
        "[Tom & Jerry] Please moderate: \"Hello world\""
    );
    let text = mail.text.clone().unwrap();
    for line in [
        "A new comment on the post \"Hello world\" is waiting for your approval\r\n",
        "https://example.test/?p=",
        "Author: Vera Visitor (IP address: 192.0.2.4, 192.0.2.4)\r\n",
        "Email: vera@example.test\r\n",
        "URL: https://vera.example.test\r\n",
        "Comment: \r\nNice post & thanks\r\n",
        "Approve it: https://example.test/mc-admin/comment?action=approve&c=7#wpbody-content\r\n",
        "Trash it: https://example.test/mc-admin/comment?action=trash&c=7#wpbody-content\r\n",
        "Spam it: https://example.test/mc-admin/comment?action=spam&c=7#wpbody-content\r\n",
        "Currently 1 comment is waiting for approval. Please visit the moderation panel:\r\n",
        "https://example.test/mc-admin/edit-comments?comment_status=moderated#wpbody-content\r\n",
    ] {
        assert!(text.contains(line), "{line:?} is not in {text}");
    }

    // An approved comment is not held: no moderation notice.
    assert!(
        !mc_new_comment_notify_moderator(notifier, &comment(post.id, "1"), 0)
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());

    // Off: nothing is sent, and the notice counts as handled, as WordPress returns true.
    set_option(db, "moderation_notify", &json!(0))
        .await
        .unwrap();
    assert!(
        mc_notify_moderator(notifier, &comment(post.id, "0"), 3)
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());
}

#[tokio::test]
async fn comments_notify_mails_an_approved_comment_to_the_post_author_only() {
    let test = database().await;
    let db = test.db();
    let (admin, post, roles, editor_email) = comment_site(db).await;
    let (hooks, sent) = transport();
    let notifier = Notifier {
        db,
        hooks: &hooks,
        user_roles: &roles,
    };

    // On by default; the post's author gets it, not the admin email.
    assert!(
        mc_new_comment_notify_postauthor(notifier, &comment(post.id, "1"), Some(admin))
            .await
            .unwrap()
    );
    let mails = taken(&sent);
    assert_eq!(mails.len(), 1, "{mails:?}");
    let mail = &mails[0];
    assert_eq!(mail.to, [editor_email.as_str()]);
    assert_eq!(mail.subject, "[Tom & Jerry] Comment: \"Hello world\"");
    assert!(
        mail.headers.contains(&(
            "Reply-To".to_owned(),
            "\"vera@example.test\" <vera@example.test>".to_owned()
        )),
        "{:?}",
        mail.headers
    );
    let text = mail.text.clone().unwrap();
    for line in [
        "New comment on your post \"Hello world\"\r\n",
        "Author: Vera Visitor (IP address: 192.0.2.4, 192.0.2.4)\r\n",
        "You can see all comments on this post here:\r\n",
        "#comments\r\n\r\nPermalink: https://example.test/?p=",
        "#comment-7\r\n",
        "Trash it: https://example.test/mc-admin/comment?action=trash&c=7#wpbody-content\r\n",
    ] {
        assert!(text.contains(line), "{line:?} is not in {text}");
    }

    // A pending comment is not announced to the author.
    assert!(
        !mc_new_comment_notify_postauthor(notifier, &comment(post.id, "0"), None)
            .await
            .unwrap()
    );
    // The author wrote it, or approved it: no notice.
    let own = Comment {
        user_id: post.author_id,
        ..comment(post.id, "1")
    };
    assert!(!mc_notify_postauthor(notifier, &own, None).await.unwrap());
    assert!(
        !mc_notify_postauthor(notifier, &comment(post.id, "1"), Some(post.author_id))
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());

    // Off: nothing is sent.
    set_option(db, "comments_notify", &json!(0)).await.unwrap();
    assert!(
        !mc_new_comment_notify_postauthor(notifier, &comment(post.id, "1"), None)
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());
}

// ---------------------------------------------------------------------------------------------
// admin_email

#[tokio::test]
async fn a_new_admin_email_waits_for_the_confirmation_mailed_to_it() {
    let test = database().await;
    let db = test.db();
    setup(db).await;
    site(db).await;
    let (admin, _) = user(db, "owner").await;
    let (hooks, sent) = transport();

    // The same address asks for nothing.
    assert!(
        !request_admin_email_change(db, Some(&hooks), "owner@example.test", Some(admin))
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());
    assert_eq!(pending_admin_email(db).await.unwrap(), None);

    // A new address: kept in `new_admin_email`, with a hash in `adminhash`, and mailed.
    assert!(
        request_admin_email_change(db, Some(&hooks), "new@example.test", Some(admin))
            .await
            .unwrap()
    );
    assert_eq!(
        option(db, "admin_email").await,
        Some(json!("owner@example.test")),
        "not active until confirmed"
    );
    assert_eq!(
        option(db, NEW_ADMIN_EMAIL).await,
        Some(json!("new@example.test"))
    );
    assert_eq!(
        pending_admin_email(db).await.unwrap().as_deref(),
        Some("new@example.test")
    );
    let hash = option(db, ADMINHASH).await.unwrap()["hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(hash.len(), 32);
    let mails = taken(&sent);
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].to, ["new@example.test"]);
    assert_eq!(mails[0].subject, "[Tom & Jerry] New Admin Email Address");
    let text = mails[0].text.clone().unwrap();
    for line in [
        "A site administrator (owner) recently requested to have the\n",
        &format!("https://example.test/mc-admin/options?adminhash={hash}\n"),
        "This email has been sent to new@example.test\n",
        "All at Tom & Jerry\nhttps://example.test",
    ] {
        assert!(text.contains(line), "{line:?} is not in {text}");
    }

    // Saving the same new address again sends nothing more (`update_option` has no change).
    assert!(
        !request_admin_email_change(db, Some(&hooks), "new@example.test", Some(admin))
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());

    // A wrong hash changes nothing.
    assert!(
        !confirm_admin_email_change(db, Some(&hooks), "0123456789abcdef0123456789abcdef")
            .await
            .unwrap()
    );
    assert_eq!(
        option(db, "admin_email").await,
        Some(json!("owner@example.test"))
    );

    // The link's hash makes it the admin email, clears the request and tells the old address.
    assert!(
        confirm_admin_email_change(db, Some(&hooks), &hash)
            .await
            .unwrap()
    );
    assert_eq!(
        option(db, "admin_email").await,
        Some(json!("new@example.test"))
    );
    assert_eq!(option(db, ADMINHASH).await, None);
    assert_eq!(option(db, NEW_ADMIN_EMAIL).await, None);
    assert_eq!(pending_admin_email(db).await.unwrap(), None);
    let mails = taken(&sent);
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].to, ["owner@example.test"]);
    assert_eq!(mails[0].subject, "[Tom & Jerry] Admin Email Changed");
    let text = mails[0].text.clone().unwrap();
    assert!(
        text.contains("The new admin email address is new@example.test.\n"),
        "{text}"
    );
    // The link works once.
    assert!(
        !confirm_admin_email_change(db, Some(&hooks), &hash)
            .await
            .unwrap()
    );

    // Cancel request: the waiting address and its hash are gone.
    assert!(
        request_admin_email_change(db, Some(&hooks), "third@example.test", Some(admin))
            .await
            .unwrap()
    );
    cancel_admin_email_change(db).await.unwrap();
    assert_eq!(option(db, ADMINHASH).await, None);
    assert_eq!(option(db, NEW_ADMIN_EMAIL).await, None);
    assert_eq!(pending_admin_email(db).await.unwrap(), None);
    assert_eq!(
        option(db, "admin_email").await,
        Some(json!("new@example.test"))
    );
    // An address that is not one is kept in `new_admin_email` but asks for nothing.
    taken(&sent);
    assert!(
        !request_admin_email_change(db, Some(&hooks), "nope", Some(admin))
            .await
            .unwrap()
    );
    assert!(taken(&sent).is_empty());
}
