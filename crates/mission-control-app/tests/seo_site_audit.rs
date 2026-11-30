//! The site audit (SEOPress PRO feature 2, task MC-T17c-audit): a scan of the published posts
//! with its history, run from SEO > Site audit in both admin themes.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
use mission_control_core::content::{NewPost, Post, PostStatus};
use mission_control_core::seo::audit;
use orbit_orm::Database;
use rocket::http::Status;
use seo_support::Site;

fn words(n: usize) -> String {
    "word ".repeat(n)
}

async fn write(
    db: &Database,
    author: i64,
    title: &str,
    slug: &str,
    content: &str,
    status: PostStatus,
) {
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
    .expect("creates the post");
}

/// Four posts: two share a title and one is thin (3 issues, 2 issues), one has an image without
/// alt (2 issues), and a draft that is not scanned.
async fn seed(db: &Database, author: i64) {
    write(
        db,
        author,
        "Same",
        "a",
        &format!("<p>{}</p>", words(300)),
        PostStatus::Publish,
    )
    .await;
    write(db, author, "Same", "b", "<p>short</p>", PostStatus::Publish).await;
    write(
        db,
        author,
        "Other",
        "c",
        &format!("<p>{}</p><img src=\"x.jpg\">", words(300)),
        PostStatus::Publish,
    )
    .await;
    write(db, author, "Draft", "d", "<p>x</p>", PostStatus::Draft).await;
}

#[rocket::async_test]
async fn a_scan_counts_pages_and_problems_and_keeps_history() {
    {
        let site = Site::new().await;
        let db = site.db();
        seed(db, site.author).await;
        let id = audit::scan(db).await.unwrap();
        let scans = audit::history(db, 5).await.unwrap();
        assert_eq!(scans.len(), 1);
        let scan = &scans[0];
        assert_eq!(scan.id, id);
        assert_eq!(scan.pages, 3, "the draft is not scanned");
        assert_eq!(scan.issues, 7);
        assert_eq!(scan.score, 0, "every page has a problem");
        let found = audit::findings(db, id).await.unwrap();
        assert_eq!(found.len(), 7);
        assert!(
            found
                .iter()
                .any(|f| f.kind == "content_thin" && f.title == "Same")
        );
        assert!(
            found
                .iter()
                .any(|f| f.kind == "image_alt_missing" && f.title == "Other")
        );
    }
}

#[test]
fn the_screen_runs_a_scan_in_both_themes() {
    run("seo_site_audit_screen", |client, db| async move {
        let (author, admin) = user(&db, "auditscreen", "administrator").await;
        seed(&db, author).await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-site-audit/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in ["run", "history", "findings"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-site-audit/1",
            &[("_token", &csrf), ("_method", "PUT"), ("run", "1")],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let (_, html) = admin_get(&client, "/mc-admin/seo-site-audit/1/edit").await;
        assert!(html.contains("3 pages, 7 issues, score 0"), "{html}");
        assert!(html.contains("Same"), "{html}");
    });
}
