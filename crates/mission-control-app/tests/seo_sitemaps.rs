//! XML sitemaps (SEOPress PRO feature 15, task MC-T17b): the index, the post, page, custom type
//! and term sitemaps mounted as WordPress's `wp-sitemap.xml`, the Video sitemap and the Google
//! News sitemap, the settings screen in both admin themes, and the editor's video field.

mod admin_support;
mod seo_support;

use admin_support::{
    choose_theme, get as admin_get, new_post, post, run, sidebar, sign_in, token, user,
};
use chrono::{Duration, Utc};
use mission_control_core::content::{
    NewPost, NewTerm, Post, PostStatus, Taxonomy, Term, get_post_meta, set_option, set_post_meta,
};
use mission_control_core::seo::sitemaps::{OPTION, VIDEOS_META};
use mission_control_core::types::code::{PostType, Taxonomy as CodeTaxonomy};
use mission_control_testing::unique_email;
use orbit_orm::raw;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use seo_support::Site;
use serde_json::json;

/// The status, `Content-Type` and body of `uri`.
async fn fetch(client: &Client, uri: &str) -> (Status, String, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    let kind = response
        .headers()
        .get_one("Content-Type")
        .unwrap_or_default()
        .to_owned();
    (
        status,
        kind,
        response.into_string().await.unwrap_or_default(),
    )
}

async fn recent_post(site: &Site, title: &str, slug: &str, age: Duration, content: &str) -> Post {
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: title.to_owned(),
            slug: slug.to_owned(),
            content: content.to_owned(),
            published_at: Some(Utc::now().naive_utc() - age),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap()
}

#[rocket::async_test]
async fn the_index_lists_the_sitemaps_and_a_post_is_in_its_sitemap() {
    let site = Site::new().await;
    site.post("post", "Hello", "hello", 1).await;
    site.post("page", "About", "about", 2).await;
    let draft = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Draft,
            title: "Draft".to_owned(),
            slug: "draft".to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    assert_eq!(draft.status, PostStatus::Draft);
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let hello = site.post("post", "Categorised", "categorised", 3).await;
    hello
        .sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;

    let (status, kind, index) = fetch(&client, "/wp-sitemap.xml").await;
    assert_eq!(status, Status::Ok, "{index}");
    assert_eq!(kind, "application/xml; charset=UTF-8");
    assert!(index.contains("<sitemapindex xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">"));
    for sitemap in [
        "https://example.test/wp-sitemap-posts-post-1.xml",
        "https://example.test/wp-sitemap-posts-page-1.xml",
        "https://example.test/wp-sitemap-taxonomies-category-1.xml",
    ] {
        assert!(
            index.contains(&format!("<sitemap><loc>{sitemap}</loc></sitemap>")),
            "{sitemap} in {index}"
        );
    }
    // No video, no news, and no tag with posts: those are not listed.
    assert!(!index.contains("video") && !index.contains("news-1") && !index.contains("post_tag"));
    assert!(index.contains("href=\"https://example.test/wp-sitemap-index.xsl\""));

    let (status, kind, posts) = fetch(&client, "/wp-sitemap-posts-post-1.xml").await;
    assert_eq!(status, Status::Ok, "{posts}");
    assert_eq!(kind, "application/xml; charset=UTF-8");
    assert!(
        posts.contains("<loc>https://example.test/hello/</loc>"),
        "{posts}"
    );
    assert!(posts.contains("<lastmod>20"), "{posts}");
    assert!(!posts.contains("/draft/"), "{posts}");
    let (_, _, pages) = fetch(&client, "/wp-sitemap-posts-page-1.xml").await;
    // The home page leads the pages when the site shows its posts on it.
    assert!(
        pages.contains("<loc>https://example.test/</loc>"),
        "{pages}"
    );
    assert!(
        pages.contains("<loc>https://example.test/about/</loc>"),
        "{pages}"
    );
    let (_, _, terms) = fetch(&client, "/wp-sitemap-taxonomies-category-1.xml").await;
    assert!(
        terms.contains("<loc>https://example.test/category/news/</loc>"),
        "{terms}"
    );
    // The stylesheets, and what has no sitemap.
    let (status, _, xsl) = fetch(&client, "/wp-sitemap.xsl").await;
    assert_eq!(status, Status::Ok);
    assert!(xsl.contains("xsl:stylesheet"));
    assert_eq!(
        fetch(&client, "/wp-sitemap-posts-post-2.xml").await.0,
        Status::NotFound
    );
    assert_eq!(
        fetch(&client, "/wp-sitemap-posts-nope-1.xml").await.0,
        Status::NotFound
    );
    assert_eq!(
        fetch(&client, "/wp-sitemap-video-1.xml").await.0,
        Status::NotFound
    );
}

/// WordPress's users sitemap lists the authors with a published post, and no one else.
#[rocket::async_test]
async fn the_users_sitemap_lists_the_authors_with_published_posts() {
    let site = Site::new().await;
    site.post("post", "Hello", "hello", 1).await;
    // A user whose only post is a draft, and a user with no posts: neither is listed.
    for name in ["drafter", "idle"] {
        raw::execute(
            site.db(),
            "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
            &[name.into(), unique_email(name).into(), "hash".into()],
        )
        .await
        .unwrap();
    }
    let drafter: i64 = raw::fetch_scalar(
        site.db(),
        "SELECT id FROM users WHERE name = ?",
        &["drafter".into()],
    )
    .await
    .unwrap();
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Draft,
            title: "Draft".to_owned(),
            slug: "draft".to_owned(),
            ..NewPost::new(drafter, "post")
        },
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    let (_, _, index) = fetch(&client, "/wp-sitemap.xml").await;
    assert!(
        index.contains("<sitemap><loc>https://example.test/wp-sitemap-users-1.xml</loc></sitemap>"),
        "{index}"
    );
    let (status, kind, users) = fetch(&client, "/wp-sitemap-users-1.xml").await;
    assert_eq!(status, Status::Ok, "{users}");
    assert_eq!(kind, "application/xml; charset=UTF-8");
    // The shared test database keeps users from earlier runs, so the author's nicename may carry
    // a suffix: read it rather than assume it.
    let names = mission_control_core::users::nicename::nicenames(site.db())
        .await
        .unwrap();
    let nicename = &names[&site.author];
    assert!(
        users.contains(&format!(
            "<loc>https://example.test/author/{nicename}/</loc>"
        )),
        "{users}"
    );
    assert!(
        !users.contains("drafter") && !users.contains("idle"),
        "{users}"
    );
    assert_eq!(users.matches("<loc>").count(), 1, "{users}");
    assert_eq!(
        fetch(&client, "/wp-sitemap-users-2.xml").await.0,
        Status::NotFound
    );
}

#[rocket::async_test]
async fn custom_types_and_taxonomies_have_sitemaps_and_settings_leave_them_out() {
    let site = Site::new().await;
    site.post("book", "Dune", "dune", 1).await;
    let genre = Term::create(
        site.db(),
        &Taxonomy::new("genre", false, vec!["book".to_owned()]),
        NewTerm::new("Fiction"),
    )
    .await
    .unwrap();
    let book = Post::of_type("book")
        .get(site.db())
        .await
        .unwrap()
        .remove(0);
    book.sync_terms(
        site.db(),
        &Taxonomy::new("genre", false, vec!["book".to_owned()]),
        &[genre.term_taxonomy_id],
    )
    .await
    .unwrap();
    let client = site
        .client(vec![
            PostType::new("book")
                .public(true)
                .has_archive(true)
                .labels("Books", "Book")
                .build()
                .unwrap()
                .into(),
            CodeTaxonomy::new("genre")
                .object_type("book")
                .build()
                .unwrap()
                .into(),
        ])
        .await;
    let (_, _, index) = fetch(&client, "/wp-sitemap.xml").await;
    assert!(index.contains("wp-sitemap-posts-book-1.xml"), "{index}");
    assert!(
        index.contains("wp-sitemap-taxonomies-genre-1.xml"),
        "{index}"
    );
    let (_, _, books) = fetch(&client, "/wp-sitemap-posts-book-1.xml").await;
    assert!(books.contains("https://example.test/book/dune/"), "{books}");
    let (_, _, genres) = fetch(&client, "/wp-sitemap-taxonomies-genre-1.xml").await;
    assert!(
        genres.contains("https://example.test/genre/fiction/"),
        "{genres}"
    );

    set_option(
        site.db(),
        OPTION,
        &json!({"exclude_post_types": ["book"], "exclude_taxonomies": ["genre"]}),
    )
    .await
    .unwrap();
    let (_, _, index) = fetch(&client, "/wp-sitemap.xml").await;
    assert!(
        !index.contains("book") && !index.contains("genre"),
        "{index}"
    );
    assert_eq!(
        fetch(&client, "/wp-sitemap-posts-book-1.xml").await.0,
        Status::NotFound
    );
}

#[rocket::async_test]
async fn a_video_post_is_in_the_video_sitemap() {
    let site = Site::new().await;
    site.post("post", "Plain", "plain", 1).await;
    let youtube = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "Watch this".to_owned(),
            slug: "watch-this".to_owned(),
            content:
                "<p>Intro</p><iframe src=\"https://www.youtube.com/embed/dQw4w9WgXcQ\"></iframe>\
                      <p>https://youtu.be/dQw4w9WgXcQ</p>"
                    .to_owned(),
            published_at: Some(seo_support::at(2)),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    let manual = site.post("post", "By hand", "by-hand", 3).await;
    set_post_meta(
        site.db(),
        manual.id,
        VIDEOS_META,
        &json!([{
            "url": "https://example.test/files/movie.mp4",
            "title": "The movie",
            "description": "A short movie.",
            "thumbnail": "https://example.test/files/movie.jpg",
            "duration": "93"
        }]),
    )
    .await
    .unwrap();
    // A video file with no thumbnail anywhere cannot be listed (Google requires one).
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "No thumb".to_owned(),
            slug: "no-thumb".to_owned(),
            content: "<video src=\"/files/a.mp4\"></video>".to_owned(),
            published_at: Some(seo_support::at(4)),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (_, _, index) = fetch(&client, "/wp-sitemap.xml").await;
    assert!(
        index.contains("<loc>https://example.test/wp-sitemap-video-1.xml</loc>"),
        "{index}"
    );
    let (status, kind, video) = fetch(&client, "/wp-sitemap-video-1.xml").await;
    assert_eq!(status, Status::Ok, "{video}");
    assert_eq!(kind, "application/xml; charset=UTF-8");
    assert!(video.contains("xmlns:video=\"http://www.google.com/schemas/sitemap-video/1.1\""));
    assert!(
        video.contains("<loc>https://example.test/watch-this/</loc>"),
        "{video}"
    );
    // The YouTube video is listed once although the content names it twice.
    assert_eq!(
        video
            .matches("https://www.youtube.com/embed/dQw4w9WgXcQ")
            .count(),
        1,
        "{video}"
    );
    assert!(
        video.contains("<video:thumbnail_loc>https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
    );
    assert!(video.contains("<video:title>Watch this</video:title>"));
    // The editor's row.
    assert!(
        video.contains("<loc>https://example.test/by-hand/</loc>"),
        "{video}"
    );
    assert!(video.contains("<video:content_loc>https://example.test/files/movie.mp4"));
    assert!(video.contains("<video:title>The movie</video:title>"));
    assert!(video.contains("<video:duration>93</video:duration>"));
    assert!(
        !video.contains("/plain/") && !video.contains("/no-thumb/"),
        "{video}"
    );
    let _ = youtube;
    // Switched off, the sitemap is gone and the index forgets it.
    set_option(site.db(), OPTION, &json!({"video": false}))
        .await
        .unwrap();
    assert_eq!(
        fetch(&client, "/wp-sitemap-video-1.xml").await.0,
        Status::NotFound
    );
    assert!(!fetch(&client, "/wp-sitemap.xml").await.2.contains("video"));
}

#[rocket::async_test]
async fn the_news_sitemap_lists_only_the_last_two_days() {
    let site = Site::new().await;
    recent_post(
        &site,
        "Fresh & new",
        "fresh",
        Duration::hours(3),
        "<p>x</p>",
    )
    .await;
    recent_post(
        &site,
        "Yesterday",
        "yesterday",
        Duration::hours(30),
        "<p>x</p>",
    )
    .await;
    recent_post(&site, "Old news", "old-news", Duration::days(3), "<p>x</p>").await;
    let client = site.client(Vec::new()).await;
    // Off by default.
    assert_eq!(
        fetch(&client, "/wp-sitemap-news-1.xml").await.0,
        Status::NotFound
    );
    set_option(
        site.db(),
        OPTION,
        &json!({"news": true, "news_name": "The Test Times"}),
    )
    .await
    .unwrap();
    let (_, index) = {
        let (_, _, body) = fetch(&client, "/wp-sitemap.xml").await;
        ((), body)
    };
    assert!(
        index.contains("<loc>https://example.test/wp-sitemap-news-1.xml</loc>"),
        "{index}"
    );
    let (status, kind, news) = fetch(&client, "/wp-sitemap-news-1.xml").await;
    assert_eq!(status, Status::Ok, "{news}");
    assert_eq!(kind, "application/xml; charset=UTF-8");
    assert!(news.contains("xmlns:news=\"http://www.google.com/schemas/sitemap-news/0.9\""));
    assert!(
        news.contains("<loc>https://example.test/fresh/</loc>"),
        "{news}"
    );
    assert!(
        news.contains("<loc>https://example.test/yesterday/</loc>"),
        "{news}"
    );
    assert!(!news.contains("old-news"), "{news}");
    assert!(news.contains("<news:name>The Test Times</news:name>"));
    assert!(news.contains("<news:language>en</news:language>"));
    assert!(
        news.contains("<news:title>Fresh &amp; new</news:title>"),
        "{news}"
    );
    assert!(news.contains("<news:publication_date>20"));
}

#[rocket::async_test]
async fn sitemaps_are_off_for_a_site_that_discourages_search_engines_and_work_with_plain_links() {
    let site = Site::new().await;
    site.post("post", "Hello", "hello", 1).await;
    site.option("permalink_structure", json!("")).await;
    let client = site.client(Vec::new()).await;
    let (status, _, index) = fetch(&client, "/?sitemap=index").await;
    assert_eq!(status, Status::Ok, "{index}");
    assert!(
        index.contains(
            "<loc>https://example.test/?sitemap=posts&amp;sitemap-subtype=post&amp;paged=1</loc>"
        ),
        "{index}"
    );
    let (status, _, posts) = fetch(&client, "/?sitemap=posts&sitemap-subtype=post&paged=1").await;
    assert_eq!(status, Status::Ok, "{posts}");
    assert!(posts.contains("<loc>https://example.test/?p="), "{posts}");
    site.option("blog_public", json!("0")).await;
    assert_eq!(fetch(&client, "/?sitemap=index").await.0, Status::NotFound);
    site.option("blog_public", json!("1")).await;
    set_option(site.db(), OPTION, &json!({"enabled": false}))
        .await
        .unwrap();
    assert_eq!(fetch(&client, "/?sitemap=index").await.0, Status::NotFound);
}

#[test]
fn the_screen_and_the_editor_field_work_in_both_themes() {
    run("seo_sitemaps", |client, db| async move {
        let (_, admin) = user(&db, "seomap", "administrator").await;
        sign_in(&client, &admin).await;
        set_option(&db, "home", &json!("https://example.test"))
            .await
            .unwrap();
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-sitemaps/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("XML sitemaps"), "{theme}");
            for name in [
                "enabled",
                "exclude_post_types",
                "video",
                "news",
                "news_name",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            assert!(
                sidebar(&html).contains("/mc-admin/seo-sitemaps"),
                "{theme}: sidebar"
            );
            for screen in ["post", "page"] {
                let (status, html) = admin_get(&client, &format!("/mc-admin/{screen}/new")).await;
                assert_eq!(status, Status::Ok, "{theme}");
                assert!(
                    html.contains("data-ignite-field=\"field_mc_seo_videos\""),
                    "{theme} {screen}: the videos field"
                );
            }
        }
        // A save of the screen.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-sitemaps/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("enabled", "1"),
                ("news", "1"),
                ("news_name", "Daily Test"),
                ("exclude_post_types", "[\"page\"]"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let stored = mission_control_core::seo::sitemaps::Settings::load(&db)
            .await
            .unwrap();
        assert!(stored.enabled && stored.news && !stored.video);
        assert_eq!(stored.news_name, "Daily Test");
        // A video row saved from the editor reaches the sitemap.
        let id = new_post(
            &client,
            "post",
            &[
                ("title", "Clip"),
                ("slug", "clip"),
                ("status", "publish"),
                ("field_mc_seo_videos[0][_ignite_row]", "1"),
                (
                    "field_mc_seo_videos[0][url]",
                    "https://example.test/clip.mp4",
                ),
                (
                    "field_mc_seo_videos[0][thumbnail]",
                    "https://example.test/clip.jpg",
                ),
                ("field_mc_seo_videos[0][title]", "A clip"),
            ],
        )
        .await;
        // The repeater's count, then its first row's address, as ACF stores the rows.
        let stored = get_post_meta(&db, id, VIDEOS_META).await.unwrap().unwrap();
        assert_eq!(stored, json!(1));
        let url = get_post_meta(&db, id, &format!("{VIDEOS_META}_0_url"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(url, "https://example.test/clip.mp4");
        set_option(&db, OPTION, &json!({"video": true}))
            .await
            .unwrap();
        let (status, _, video) = fetch(&client, "/wp-sitemap-video-1.xml").await;
        assert_eq!(status, Status::Ok, "{video}");
        assert!(
            video.contains("<video:title>A clip</video:title>"),
            "{video}"
        );
        // The edit form shows the row.
        let (_, edit) = admin_get(&client, &format!("/mc-admin/post/{id}/edit")).await;
        assert!(edit.contains("clip.mp4"), "{edit}");
    });
}
