//! The post editor's SEO check (SEOPress PRO's redirect warning and internal-link suggestions,
//! features 6 and 14, task MC-T17d): while a post is edited, the box under the SEO fields shows
//! whether the post's address is redirected, and the posts its text mentions by title. The check
//! is answered by `admin-ajax?action=mc-seo-check` for the text in the box, saved or not.

mod admin_support;

use admin_support::{get as admin_get, post, run, sign_in, token, user};
use mission_control_core::content::{NewPost, Post, PostStatus, set_option};
use mission_control_core::seo::redirects::{self, NewRedirect};
use orbit_orm::Database;
use rocket::http::Status;
use serde_json::{Value, json};

async fn write(db: &Database, author: i64, title: &str, slug: &str, content: &str) -> Post {
    Post::create(
        db,
        NewPost {
            status: PostStatus::Publish,
            title: title.to_owned(),
            slug: slug.to_owned(),
            content: content.to_owned(),
            ..NewPost::new(author, "post")
        },
    )
    .await
    .expect("creates the post")
}

#[test]
fn the_editor_check_warns_about_redirects_and_suggests_links() {
    run("seo_editor_check", |client, db| async move {
        let (author, admin) = user(&db, "editorcheck", "administrator").await;
        set_option(&db, "home", &json!("https://example.test"))
            .await
            .unwrap();
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        let source = write(&db, author, "Install Tools", "install", "<p>Install.</p>").await;
        write(
            &db,
            author,
            "Rust Toolchains",
            "rust-toolchains",
            "<p>Toolchains.</p>",
        )
        .await;
        write(&db, author, "Plain Page", "plain", "<p>Plain.</p>").await;
        redirects::insert(&db, &NewRedirect::permanent("/install/", "/new-install/"))
            .await
            .unwrap();
        sign_in(&client, &admin).await;

        let (status, html) =
            admin_get(&client, &format!("/mc-admin/post/{}/edit", source.id)).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(
            html.contains("/js/seo-check.js"),
            "the editor has no check script"
        );

        let csrf = token(&client).await;
        let id = source.id.to_string();
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-seo-check",
            &[
                ("_token", &csrf),
                ("post_type", "post"),
                ("post", &id),
                ("title", "Install Tools"),
                ("content", "<p>Read about the rust toolchains first.</p>"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let found: Value = serde_json::from_str(&response.into_string().await.unwrap()).unwrap();
        let warning = found["redirect"].as_str().unwrap_or_default();
        assert!(
            warning.contains("301") && warning.contains("/new-install/"),
            "{found}"
        );
        assert_eq!(
            found["suggestions"][0]["title"], "Rust Toolchains",
            "{found}"
        );
        assert_eq!(found["suggestions"][0]["mentions"], 1);

        // A post whose address is not redirected has no warning.
        let plain = write(&db, author, "Plain Page Two", "plain-two", "<p>x</p>").await;
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-seo-check",
            &[
                ("_token", &csrf),
                ("post_type", "post"),
                ("post", &plain.id.to_string()),
                ("title", "Plain Page Two"),
                ("content", "<p>Nothing.</p>"),
            ],
        )
        .await;
        let found: Value = serde_json::from_str(&response.into_string().await.unwrap()).unwrap();
        assert!(found["redirect"].is_null(), "{found}");

        // A bad token is refused.
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-seo-check",
            &[
                ("_token", "wrong"),
                ("post_type", "post"),
                ("content", "<p>x</p>"),
            ],
        )
        .await;
        assert_eq!(response.status().code, 419);
    });
}
