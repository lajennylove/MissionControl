//! Writes the HTML of a Twenty Twenty-Six page for `scripts/theme-screenshot.sh`, which turns
//! it into `themes/twentytwentysix/screenshot.png` with macOS's `qlmanage` and `sips` (no
//! browser). Ignored in a normal run: it writes a file named by `MC_SCREENSHOT_HTML`.
//!
//! The page is the home page (the "Blog" list) of a scratch site with a few sample posts,
//! rendered by the theme itself, so the screenshot is the theme's own output. The theme's
//! styles are the global styles the page prints inline (from `theme.json`); the theme's built
//! CSS and fonts are not used, so the page shows in the system sans-serif.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::NaiveDate;
use mission_control_core::content::{NewPost, Post, PostStatus, set_option};
use mission_control_core::front::{Frontend, Response};
use mission_control_core::hooks::Hooks;
use mission_control_core::migrations::migrator;
use mission_control_core::theme::load_theme;
use mission_control_testing::{create_users_table, database};
use orbit_orm::raw;
use serde_json::json;

fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

#[rocket::async_test]
#[ignore = "writes the HTML for scripts/theme-screenshot.sh"]
async fn writes_the_home_page_of_the_theme() {
    let out = std::env::var("MC_SCREENSHOT_HTML").expect("MC_SCREENSHOT_HTML names the file");
    let test = database().await;
    let db = test.db();
    create_users_table(db).await;
    migrator().unwrap().run(db).await.expect("migrates");
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["editor".into(), "editor@example.test".into(), "hash".into()],
    )
    .await
    .expect("inserts the author");
    let author = raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the author id");
    for (name, value) in [
        ("blogname", json!("Mission Control")),
        (
            "blogdescription",
            json!("A site built with Twenty Twenty-Six"),
        ),
        ("permalink_structure", json!("/%postname%/")),
        ("stylesheet", json!("twentytwentysix")),
    ] {
        set_option(db, name, &value).await.expect("sets the option");
    }
    let day = |d| {
        NaiveDate::from_ymd_opt(2026, 3, d)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap()
    };
    for (title, slug, text, d) in [
        (
            "Welcome to your new site",
            "welcome",
            "Mission Control is a content management system written in Rust. This is your first post: edit it or delete it, then start writing.",
            12,
        ),
        (
            "Choosing a theme",
            "choosing-a-theme",
            "Themes decide how a site looks. Preview one from Appearance, Themes, and activate it when you like what you see.",
            9,
        ),
        (
            "Widgets and menus",
            "widgets-and-menus",
            "Menus and widget areas are declared by the theme and filled in the admin.",
            5,
        ),
    ] {
        Post::create(
            db,
            NewPost {
                status: PostStatus::Publish,
                title: title.to_owned(),
                slug: slug.to_owned(),
                content: format!("<p>{text}</p>"),
                published_at: Some(day(d)),
                ..NewPost::new(author, "post")
            },
        )
        .await
        .expect("creates the post");
    }
    let frontend = Frontend::new(
        test.shared(),
        Arc::new(Hooks::new()),
        load_theme(&shipped_themes().join("twentytwentysix")).expect("the theme loads"),
    );
    let Response::Page { status, html } = frontend.respond("/", "").await.expect("renders") else {
        panic!("a page was expected");
    };
    assert_eq!(status, 200);
    std::fs::write(&out, html).expect("writes the page");
}
