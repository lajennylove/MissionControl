//! Rewriting links to the old site in post content (`--rewrite-urls`, WP2MC W10). The rewrite is
//! a pure function over the content, the old site address and a map of old addresses to new ones.
//!
//! Rulings the tests pin down (WordPress's importer rewrites by the old site address and keeps the
//! path after it; see the module `wp2mc::rewrite`):
//! - Only links that start with the old site address and then `/`, `?`, `#` or the end of the
//!   link are the old site. `https://old.example.com.evil.test/x` is another site and is left alone.
//! - A link is matched by its address, with or without a trailing slash. A query or fragment after
//!   a mapped address is kept.
//! - A link to the old site with no target is left as it is and listed as unknown.

use mission_control_import::wp2mc::rewrite::{Targets, rewrite_links};

const OLD: &str = "https://old.example.com";

fn targets(pairs: &[(&str, &str)]) -> Targets {
    pairs
        .iter()
        .map(|(old, new)| ((*old).to_owned(), (*new).to_owned()))
        .collect()
}

#[test]
fn an_internal_post_link_is_rewritten_to_the_new_address() {
    let map = targets(&[(
        "https://old.example.com/2003/05/hello-world",
        "https://new.example.com/hello-world/",
    )]);
    let content = r#"<p>Read <a href="https://old.example.com/2003/05/hello-world/">this</a>.</p>"#;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(
        out.content,
        r#"<p>Read <a href="https://new.example.com/hello-world/">this</a>.</p>"#
    );
    assert_eq!(out.rewritten, 1);
    assert!(out.unknown.is_empty());
}

#[test]
fn a_query_and_fragment_after_a_mapped_address_are_kept() {
    let map = targets(&[(
        "https://old.example.com/about",
        "https://new.example.com/about/",
    )]);
    let content = r##"<a href="https://old.example.com/about?x=1#team">a</a>"##;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(
        out.content,
        r##"<a href="https://new.example.com/about/?x=1#team">a</a>"##
    );
    assert_eq!(out.rewritten, 1);
}

#[test]
fn an_external_link_is_left_unchanged_and_not_reported() {
    let map = targets(&[(
        "https://old.example.com/about",
        "https://new.example.com/about/",
    )]);
    let content = r#"<a href="https://elsewhere.test/about">x</a> <a href="https://old.example.com.evil.test/about">y</a>"#;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(out.content, content);
    assert_eq!(out.rewritten, 0);
    assert!(out.unknown.is_empty());
}

#[test]
fn an_upload_url_is_rewritten_to_the_local_uploads_path() {
    let map = targets(&[(
        "https://old.example.com/wp-content/uploads/2003/05/image.jpg",
        "https://new.example.com/mc-content/uploads/2003/05/image-1.jpg",
    )]);
    let content =
        r#"<img src="https://old.example.com/wp-content/uploads/2003/05/image.jpg" alt="">"#;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(
        out.content,
        r#"<img src="https://new.example.com/mc-content/uploads/2003/05/image-1.jpg" alt="">"#
    );
    assert_eq!(out.rewritten, 1);
}

#[test]
fn a_sized_upload_with_no_target_is_left_and_reported() {
    let map = targets(&[(
        "https://old.example.com/wp-content/uploads/2003/05/image.jpg",
        "https://new.example.com/mc-content/uploads/2003/05/image.jpg",
    )]);
    let content =
        r#"<img src="https://old.example.com/wp-content/uploads/2003/05/image-300x200.jpg">"#;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(out.content, content);
    assert_eq!(out.rewritten, 0);
    assert_eq!(
        out.unknown,
        vec!["https://old.example.com/wp-content/uploads/2003/05/image-300x200.jpg".to_owned()]
    );
}

#[test]
fn a_link_to_an_unknown_page_is_left_as_it_is_and_reported() {
    let map = targets(&[(
        "https://old.example.com/about",
        "https://new.example.com/about/",
    )]);
    let content = r#"<a href="https://old.example.com/gone/">a</a> <a href="https://old.example.com/gone/">b</a>"#;
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(out.content, content);
    assert_eq!(out.rewritten, 0);
    assert_eq!(
        out.unknown,
        vec!["https://old.example.com/gone/".to_owned()]
    );
}

#[test]
fn punctuation_after_a_link_is_text_not_part_of_the_address() {
    let map = targets(&[("https://old.example.com/a", "https://new.example.com/a/")]);
    let content = "Go to https://old.example.com/a. Or (https://old.example.com/a), or https://old.example.com/a!";
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(
        out.content,
        "Go to https://new.example.com/a/. Or (https://new.example.com/a/), or https://new.example.com/a/!"
    );
    assert_eq!(out.rewritten, 3);
}

#[test]
fn content_without_links_to_the_old_site_is_unchanged() {
    let map = targets(&[]);
    let content = "<p>No links here, just text about old.example.com.</p>";
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(out.content, content);
    assert_eq!(out.rewritten, 0);
    assert!(out.unknown.is_empty());
}

#[test]
fn several_links_in_one_text_are_each_rewritten_once() {
    let map = targets(&[
        ("https://old.example.com/a", "https://new.example.com/a/"),
        ("https://old.example.com/b", "https://new.example.com/b/"),
    ]);
    let content = "See https://old.example.com/a and https://old.example.com/b, then https://old.example.com/a again.";
    let out = rewrite_links(content, OLD, &map);
    assert_eq!(
        out.content,
        "See https://new.example.com/a/ and https://new.example.com/b/, then https://new.example.com/a/ again."
    );
    assert_eq!(out.rewritten, 3);
}

#[test]
fn an_empty_site_address_changes_nothing() {
    let map = targets(&[("https://old.example.com/a", "https://new.example.com/a/")]);
    let content = r#"<a href="https://old.example.com/a">a</a>"#;
    let out = rewrite_links(content, "", &map);
    assert_eq!(out.content, content);
    assert_eq!(out.rewritten, 0);
}

// ---------------------------------------------------------------------------------------------
// The rewrite in the database: the posts pass, the second pass and the run.

use std::collections::HashMap;

use mission_control_core::content::{NewPost, Post, PostStatus, set_option, set_post_meta};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::posts::{
    Authors, PostsOptions, import_posts, import_posts_with,
};
use mission_control_import::wp2mc::run::{RunOptions, run};
use mission_control_import::wxr::{Item, Meta, Wxr};
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, raw};
use serde_json::json;

const SITE: &str = "https://old.example.com";
const HOME: &str = "https://mc.example.test";

async fn user(db: &Database, login: &str) -> i64 {
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[login.into(), unique_email(login).into(), "hash".into()],
    )
    .await
    .expect("inserts a user");
    raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the user id")
}

/// A database with the core migrations, the admin, and the local settings the links are built
/// from: the home address and a pretty permalink structure.
async fn ready() -> (mission_control_testing::TestDatabase, Authors) {
    let test = database().await;
    let db = test.db();
    create_users_table(db).await;
    migrator()
        .expect("the core migrations are valid")
        .run(db)
        .await
        .expect("the core migrations run");
    let admin = user(db, "admin").await;
    set_option(db, "home", &json!(HOME))
        .await
        .expect("sets home");
    set_option(db, "permalink_structure", &json!("/%postname%/"))
        .await
        .expect("sets the permalink structure");
    let authors = Authors {
        by_login: HashMap::new(),
        admin,
    };
    (test, authors)
}

fn published(post_type: &str, post_id: i64, title: &str, post_name: &str, link: &str) -> Item {
    Item {
        post_id,
        title: title.into(),
        link: link.into(),
        post_name: post_name.into(),
        status: "publish".into(),
        post_type: post_type.into(),
        post_date_gmt: "2026-05-01 10:00:00".into(),
        post_modified_gmt: "2026-05-02 11:00:00".into(),
        ..Item::default()
    }
}

fn file(items: Vec<Item>) -> Wxr {
    Wxr {
        items,
        ..Wxr::default()
    }
}

/// The content of the stored post with this title.
async fn content_of(db: &Database, title: &str) -> String {
    let posts = Post::of_type("post").get(db).await.expect("lists posts");
    posts
        .into_iter()
        .find(|p| p.title == title)
        .map(|p| p.content)
        .expect("the post is stored")
}

/// A WXR attachment whose file is in the local uploads at `2003/05/image.jpg`, with its ledger
/// row and stored path. Returns the WXR item.
async fn local_upload(db: &Database, admin: i64) -> Item {
    let attachment = Post::create(
        db,
        NewPost {
            author_id: admin,
            post_type: "attachment".into(),
            status: PostStatus::Inherit,
            title: "image".into(),
            slug: "image".into(),
            content: String::new(),
            excerpt: String::new(),
            parent_id: None,
            menu_order: 0,
            published_at: None,
            password: None,
            mime_type: "image/jpeg".into(),
        },
    )
    .await
    .expect("creates the attachment");
    set_post_meta(
        db,
        attachment.id,
        "_wp_attached_file",
        &json!("2003/05/image.jpg"),
    )
    .await
    .expect("stores the file path");
    ledger::record(db, SourceKind::Attachment, SITE, 900, attachment.id)
        .await
        .expect("maps the attachment");
    Item {
        post_id: 900,
        post_type: "attachment".into(),
        attachment_url: format!("{SITE}/wp-content/uploads/2003/05/image.jpg"),
        meta: vec![Meta {
            key: "_wp_attached_file".into(),
            value: "2003/05/image.jpg".into(),
        }],
        ..Item::default()
    }
}

#[tokio::test]
async fn links_in_posts_are_rewritten_by_the_posts_pass() {
    let (test, authors) = ready().await;
    let db = test.db();
    let upload = local_upload(db, authors.admin).await;
    // The post comes first, so its link to the page is not known yet: the second pass rewrites it.
    let content = format!(
        r#"<p><a href="{SITE}/rw-about/">about</a> <img src="{SITE}/wp-content/uploads/2003/05/image.jpg"> <a href="https://elsewhere.test/x">x</a> <a href="{SITE}/rw-missing/">m</a></p>"#
    );
    let post = Item {
        content,
        ..published(
            "post",
            11,
            "RW news",
            "rw-news",
            &format!("{SITE}/2003/05/rw-news/"),
        )
    };
    let page = published(
        "page",
        10,
        "RW about",
        "rw-about",
        &format!("{SITE}/rw-about/"),
    );
    let wxr = file(vec![upload, post, page]);

    let pass = import_posts_with(
        db,
        SITE,
        &wxr,
        &authors,
        &PostsOptions { rewrite_urls: true },
    )
    .await
    .expect("the posts pass runs");

    assert_eq!(
        content_of(db, "RW news").await,
        format!(
            r#"<p><a href="{HOME}/rw-about/">about</a> <img src="{HOME}/mc-content/uploads/2003/05/image.jpg"> <a href="https://elsewhere.test/x">x</a> <a href="{SITE}/rw-missing/">m</a></p>"#
        )
    );
    assert_eq!(pass.links_rewritten, 2);
    assert_eq!(pass.unknown_links.len(), 1);
    assert_eq!(pass.unknown_links[0].source_id, 11);
    assert!(pass.unknown_links[0].reason.contains("/rw-missing/"));
}

#[tokio::test]
async fn a_post_linking_to_a_page_from_an_earlier_run_is_rewritten_in_the_first_pass() {
    let (test, authors) = ready().await;
    let db = test.db();
    let page = published(
        "page",
        20,
        "EX about",
        "ex-about",
        &format!("{SITE}/ex-about/"),
    );
    import_posts(db, SITE, &file(vec![page.clone()]), &authors)
        .await
        .expect("the first run imports the page");

    let post = Item {
        content: format!(r#"<a href="{SITE}/ex-about/">about</a>"#),
        ..published(
            "post",
            21,
            "EX news",
            "ex-news",
            &format!("{SITE}/ex-news/"),
        )
    };
    let pass = import_posts_with(
        db,
        SITE,
        &file(vec![page, post]),
        &authors,
        &PostsOptions { rewrite_urls: true },
    )
    .await
    .expect("the second run runs");

    assert_eq!(
        content_of(db, "EX news").await,
        format!(r#"<a href="{HOME}/ex-about/">about</a>"#)
    );
    assert_eq!(pass.links_rewritten, 1);
    assert!(pass.unknown_links.is_empty());
}

#[tokio::test]
async fn without_the_option_links_are_left_as_they_are() {
    let (test, authors) = ready().await;
    let db = test.db();
    let page = published(
        "page",
        30,
        "OFF about",
        "off-about",
        &format!("{SITE}/off-about/"),
    );
    let content = format!(r#"<a href="{SITE}/off-about/">about</a>"#);
    let post = Item {
        content: content.clone(),
        ..published(
            "post",
            31,
            "OFF news",
            "off-news",
            &format!("{SITE}/off-news/"),
        )
    };
    let pass = import_posts(db, SITE, &file(vec![post, page]), &authors)
        .await
        .expect("the posts pass runs");

    assert_eq!(content_of(db, "OFF news").await, content);
    assert_eq!(pass.links_rewritten, 0);
    assert!(pass.unknown_links.is_empty());
}

#[tokio::test]
async fn a_dry_run_writes_nothing_and_a_real_run_rewrites_the_links() {
    let (test, authors) = ready().await;
    let db = test.db();
    let post = Item {
        content: format!(r#"<a href="{SITE}/dr-about/">about</a>"#),
        ..published(
            "post",
            41,
            "DR news",
            "dr-news",
            &format!("{SITE}/dr-news/"),
        )
    };
    let page = published(
        "page",
        40,
        "DR about",
        "dr-about",
        &format!("{SITE}/dr-about/"),
    );
    let wxr = file(vec![post, page]);
    let options = |dry_run| RunOptions {
        site: SITE,
        admin: authors.admin,
        dry_run,
        media: None,
        fetch: None,
        rewrite_urls: true,
    };

    let report = run(db, &wxr, &options(true))
        .await
        .expect("the dry run runs");
    assert!(report.dry_run);
    let dry = report
        .passes
        .iter()
        .find(|p| p.name == "posts")
        .expect("a posts pass");
    assert_eq!(dry.links_rewritten, 1);
    let stored: i64 = raw::fetch_scalar(
        db,
        "SELECT COUNT(*) FROM posts WHERE title IN ('DR news', 'DR about')",
        &[],
    )
    .await
    .expect("counts the posts");
    assert_eq!(stored, 0, "a dry run writes no posts");

    run(db, &wxr, &options(false))
        .await
        .expect("the real run runs");
    assert_eq!(
        content_of(db, "DR news").await,
        format!(r#"<a href="{HOME}/dr-about/">about</a>"#)
    );
}
