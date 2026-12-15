//! SEO alerts, reading (a) (decided for Mission Control; see the status doc): while a post is
//! edited, the editor's SEO box warns about a problem the form would add compared with the post's
//! previous save. The checks are the site audit's. Its own binary: two `run` flows in one binary
//! interfere with each other's post types.

mod admin_support;

use admin_support::{post, run, sign_in, token, user};
use mission_control_core::content::{NewPost, Post, PostStatus, set_option, set_post_meta};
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

/// SEO alerts, reading (a) (SEOPress has no alert; decided for Mission Control, see the status
/// doc): while a post is edited, the box warns about a problem the form would add compared with
/// the post's previous save. The checks are the site audit's. A problem the saved post already has
/// is not new, and a post that is not saved yet has no previous save to compare with.
#[test]
fn the_editor_warns_about_a_problem_that_the_form_adds_since_the_last_save() {
    run("seo_editor_alerts", |client, db| async move {
        let (author, admin) = user(&db, "editoralerts", "administrator").await;
        set_option(&db, "home", &json!("https://example.test"))
            .await
            .unwrap();
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        // Saved with a meta description; the form below removes it.
        let described = write(&db, author, "Described Page", "described", "<p>Text.</p>").await;
        set_post_meta(
            &db,
            described.id,
            mission_control_core::seo::meta::DESCRIPTION,
            &json!("A description saved with the post."),
        )
        .await
        .unwrap();
        // Saved without a description: the form leaves it out, so nothing is new.
        let plain = write(&db, author, "Plain Page", "plain-alert", "<p>Text.</p>").await;
        sign_in(&client, &admin).await;
        let csrf = token(&client).await;

        let check = |id: String, title: &str, description: &str| {
            let client = &client;
            let csrf = csrf.clone();
            let title = title.to_owned();
            let description = description.to_owned();
            async move {
                let mut fields: Vec<(&str, &str)> = vec![
                    ("_token", csrf.as_str()),
                    ("post_type", "post"),
                    ("title", title.as_str()),
                    ("field_mc_seo_description", description.as_str()),
                    ("content", "<p>Text.</p>"),
                ];
                if !id.is_empty() {
                    fields.push(("post", id.as_str()));
                }
                let response =
                    post(client, "/mc-admin/admin-ajax?action=mc-seo-check", &fields).await;
                let status = response.status();
                let text = response.into_string().await.unwrap_or_default();
                assert_eq!(status, Status::Ok, "post {id} title {title}: {text}");
                let found: Value = serde_json::from_str(&text).unwrap();
                found["problems"].clone()
            }
        };

        let removed = check(described.id.to_string(), "Described Page", "").await;
        assert!(
            removed
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "The page has no meta description."),
            "{removed}"
        );
        let kept = check(
            described.id.to_string(),
            "Described Page",
            "Still described.",
        )
        .await;
        assert_eq!(kept, json!([]), "{kept}");
        let already = check(plain.id.to_string(), "Plain Page", "").await;
        assert_eq!(already, json!([]), "{already}");
        let new_post = check(String::new(), "Brand New", "").await;
        assert_eq!(new_post, json!([]), "{new_post}");
    });
}
