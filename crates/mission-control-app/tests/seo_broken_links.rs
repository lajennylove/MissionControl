//! The broken link checker (SEOPress PRO feature 8, task MC-T17c-links): a batch of published
//! posts is checked each run, its external links are tested, and the ones that fail are kept
//! with their status. Batches are run by the scheduler, and the screen runs one by hand.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, run, sign_in, user};
use mission_control_core::content::{NewPost, Post, PostStatus};
use mission_control_core::seo::broken_links::{self, LinkCheck};
use rocket::http::Status;
use seo_support::Site;

/// Answers 404 for `bad.test`, and no answer for `down.test`; every other address is fine.
struct Fixed;

impl LinkCheck for Fixed {
    fn status(&self, url: &str) -> Result<u16, String> {
        if url.contains("bad.test") {
            Ok(404)
        } else if url.contains("down.test") {
            Err("connection refused".to_owned())
        } else {
            Ok(200)
        }
    }
}

async fn write(site: &Site, title: &str, slug: &str, content: &str, status: PostStatus) {
    Post::create(
        site.db(),
        NewPost {
            status,
            title: title.to_owned(),
            slug: slug.to_owned(),
            content: content.to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .expect("creates the post");
}

#[rocket::async_test]
async fn batches_check_each_post_once_and_keep_the_failures() {
    let site = Site::new().await;
    write(
        &site,
        "Links A",
        "a",
        "<a href=\"https://ok.test/a\">ok</a><img src=\"https://bad.test/i.png\"><a href=\"/relative\">r</a>",
        PostStatus::Publish,
    )
    .await;
    write(
        &site,
        "Links B",
        "b",
        "<a href=\"https://bad.test/b\">b</a><a href=\"https://down.test/d\">d</a>",
        PostStatus::Publish,
    )
    .await;
    write(
        &site,
        "Links C",
        "c",
        "<p>No links.</p>",
        PostStatus::Publish,
    )
    .await;
    write(
        &site,
        "Draft",
        "draft",
        "<a href=\"https://bad.test/draft\">x</a>",
        PostStatus::Draft,
    )
    .await;
    let db = site.db();

    let first = broken_links::run_batch(db, &Fixed, 1).await.unwrap();
    assert_eq!(first.posts_checked, 1);
    assert!(!first.finished);
    let second = broken_links::run_batch(db, &Fixed, 1).await.unwrap();
    assert_eq!(second.posts_checked, 1);
    let third = broken_links::run_batch(db, &Fixed, 1).await.unwrap();
    assert_eq!(third.posts_checked, 1);

    let found = broken_links::list(db).await.unwrap();
    let mut urls: Vec<(&str, u16)> = found.iter().map(|b| (b.url.as_str(), b.status)).collect();
    urls.sort();
    assert_eq!(
        urls,
        vec![
            ("https://bad.test/b", 404),
            ("https://bad.test/i.png", 404),
            ("https://down.test/d", 0),
        ],
        "the draft's link is not checked"
    );
    let down = found.iter().find(|b| b.url.contains("down.test")).unwrap();
    assert_eq!(down.message, "connection refused");

    // The batch after the last post reports that the cycle is finished and starts another.
    let done = broken_links::run_batch(db, &Fixed, 1).await.unwrap();
    assert_eq!(done.posts_checked, 0);
    assert!(done.finished);
    let again = broken_links::run_batch(db, &Fixed, 1).await.unwrap();
    assert_eq!(again.posts_checked, 1);
    assert_eq!(
        broken_links::list(db).await.unwrap().len(),
        3,
        "no duplicates"
    );
}

#[test]
fn the_screen_shows_the_settings_and_the_report_in_both_themes() {
    run("seo_broken_links", |client, db| async move {
        let (_, admin) = user(&db, "linkscreen", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-broken-links/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in ["enabled", "batch", "run_now", "report"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
    });
}

#[rocket::async_test]
async fn a_background_run_checks_every_post_and_reports_its_progress() {
    let site = Site::new().await;
    write(
        &site,
        "Run A",
        "run-a",
        "<a href=\"https://ok.test/a\">ok</a><img src=\"https://bad.test/i.png\">",
        PostStatus::Publish,
    )
    .await;
    write(
        &site,
        "Run B",
        "run-b",
        "<a href=\"https://bad.test/b\">b</a>",
        PostStatus::Publish,
    )
    .await;
    write(&site, "Run C", "run-c", "<p>None.</p>", PostStatus::Publish).await;
    let db = site.shared_db();
    assert!(broken_links::progress(&db).await.unwrap().is_none());
    assert!(
        broken_links::start_background(std::sync::Arc::clone(&db), std::sync::Arc::new(Fixed), 1)
            .await
            .unwrap()
    );
    let mut finished = None;
    for _ in 0..500 {
        let p = broken_links::progress(&db)
            .await
            .unwrap()
            .expect("a run is recorded");
        if !p.running {
            finished = Some(p);
            break;
        }
        rocket::tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let p = finished.expect("the background run finishes");
    assert_eq!(p.posts, 3);
    assert_eq!(p.broken, 2);
    assert_eq!(broken_links::list(&db).await.unwrap().len(), 2);
}
