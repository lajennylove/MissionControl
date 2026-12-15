//! Internal linking suggestions (SEOPress PRO feature 14, task MC-T17c): the published posts whose
//! title a post mentions and that it does not link to yet, listed on SEO > Internal links in both
//! admin themes.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
use mission_control_core::content::{NewPost, Post, PostStatus};
use mission_control_core::seo::internal_links;
use orbit_orm::Database;
use rocket::http::Status;
use seo_support::Site;
use serde_json::json;

async fn write(
    db: &Database,
    author: i64,
    title: &str,
    slug: &str,
    content: &str,
    status: PostStatus,
) -> Post {
    Post::create(
        db,
        NewPost {
            status,
            title: title.to_owned(),
            slug: slug.to_owned(),
            content: content.to_owned(),
            ..NewPost::new(author, "post")
        },
    )
    .await
    .expect("creates the post")
}

/// The source post mentions two titles, links to one, and mentions a draft; the other posts are
/// the candidates. Returns the source.
async fn seed(db: &Database, author: i64) -> Post {
    let w = |title: &'static str, slug: &'static str, content: &'static str, status| {
        write(db, author, title, slug, content, status)
    };
    let source = w(
        "Install Rust Toolchains",
        "install",
        "<p>First install the rust toolchains, then read the Deploy Guide. \
         Rust toolchains are fine. Also a draft rust topic, and an \
         <a href=\"https://example.test/deploy-guide/\">Deploy Guide</a> link.</p>",
        PostStatus::Publish,
    )
    .await;
    w(
        "Rust Toolchains",
        "rust-toolchains",
        "<p>Toolchains.</p>",
        PostStatus::Publish,
    )
    .await;
    w(
        "Deploy Guide",
        "deploy-guide",
        "<p>Deploy.</p>",
        PostStatus::Publish,
    )
    .await;
    w(
        "Unrelated Post",
        "unrelated",
        "<p>Nothing here.</p>",
        PostStatus::Publish,
    )
    .await;
    w(
        "Draft Rust Topic",
        "draft-topic",
        "<p>Draft.</p>",
        PostStatus::Draft,
    )
    .await;
    source
}

#[rocket::async_test]
async fn suggestions_are_published_titles_mentioned_and_not_yet_linked() {
    let site = Site::new().await;
    let source = seed(site.db(), site.author).await;
    let found = internal_links::suggestions(site.db(), source.id, 10)
        .await
        .unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].title, "Rust Toolchains");
    assert_eq!(found[0].url, "https://example.test/rust-toolchains/");
    assert_eq!(found[0].mentions, 2);
    assert!(
        internal_links::suggestions(site.db(), source.id, 0)
            .await
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_screen_lists_the_suggestions_in_both_themes() {
    run("seo_internal_links", |client, db| async move {
        let (author, admin) = user(&db, "seolinks", "administrator").await;
        for (name, value) in [
            ("home", json!("https://example.test")),
            ("permalink_structure", json!("/%postname%/")),
        ] {
            mission_control_core::content::set_option(&db, name, &value)
                .await
                .unwrap();
        }
        let source = seed(&db, author).await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-internal-links/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("data-ignite-field=\"post_id\""), "{theme}");
            assert!(
                html.contains("data-ignite-field=\"suggestions\""),
                "{theme}"
            );
        }
        let csrf = token(&client).await;
        let id = source.id.to_string();
        let response = post(
            &client,
            "/mc-admin/seo-internal-links/1",
            &[("_token", &csrf), ("_method", "PUT"), ("post_id", &id)],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let (_, html) = admin_get(&client, "/mc-admin/seo-internal-links/1/edit").await;
        assert!(html.contains("Rust Toolchains"), "{html}");
        assert!(
            html.contains("https://example.test/rust-toolchains/"),
            "{html}"
        );
    });
}
