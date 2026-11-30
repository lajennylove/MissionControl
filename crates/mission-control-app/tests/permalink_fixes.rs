//! The pretty-permalink failures MC-T16 found (docs `mc-t16-permalinks.md`), fixed in MC-T16c:
//! feeds, the trailing-slash redirect, the old link after a structure change, the post type
//! archive's title, and `?cat=` and `?author=`. Each test asserts the status and the `Location`
//! WordPress gives (`wp-includes/canonical.php`, `feed.php`).
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use mission_control::{AppOptions, rocket_with_options};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::{
    NewPost, NewTerm, Post, PostStatus, Taxonomy, Term, set_option,
};
use mission_control_core::migrations::migrator;
use mission_control_core::types::Definition;
use mission_control_core::types::code::PostType;
use mission_control_core::users::nicename::nicenames;
use mission_control_testing::{TestDatabase, create_users_table, database, unique_email};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::json;

const SLUG: &str = "twentytwentysix";

fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

/// A site with Twenty Twenty-Six active, `/%postname%/` links and an author named `e2eadmin`.
struct Site {
    test: TestDatabase,
    author: i64,
}

/// The author's nicename. The shared test database holds earlier users of the same name, so the
/// nicename is read from the database, not assumed (`users::nicename`).
async fn nicename_of(site: &Site) -> String {
    nicenames(site.db())
        .await
        .unwrap()
        .remove(&site.author)
        .expect("the author has a nicename")
}

impl Site {
    async fn new() -> Self {
        let test = database().await;
        let db = test.db();
        create_users_table(db).await;
        migrator()
            .unwrap()
            .run(db)
            .await
            .expect("runs the migrations");
        raw::execute(
            db,
            "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
            &["e2eadmin".into(), unique_email("e2e").into(), "hash".into()],
        )
        .await
        .expect("inserts the author");
        let author = raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
            .await
            .expect("reads the author id");
        let site = Self { test, author };
        site.option("blogname", json!("Test Site")).await;
        site.option("home", json!(HOME)).await;
        site.option("permalink_structure", json!("/%postname%/"))
            .await;
        site.option("stylesheet", json!(SLUG)).await;
        site
    }

    fn db(&self) -> &Database {
        self.test.db()
    }

    async fn option(&self, name: &str, value: serde_json::Value) {
        set_option(self.db(), name, &value)
            .await
            .expect("sets the option");
    }

    /// A published post of `post_type` made on `day` of March 2026.
    async fn post(&self, post_type: &str, title: &str, slug: &str, day: u32) -> Post {
        Post::create(
            self.db(),
            NewPost {
                status: PostStatus::Publish,
                title: title.to_owned(),
                slug: slug.to_owned(),
                content: format!("<p>Body of {title}.</p>"),
                published_at: Some(at(day)),
                ..NewPost::new(self.author, post_type)
            },
        )
        .await
        .expect("creates the post")
    }

    async fn client(&self, definitions: Vec<Definition>) -> Client {
        let config = Config {
            database_url: "unused: the database is passed in".to_owned(),
            secret_key: "unused".to_owned(),
            debug: false,
            upload_max_bytes: 1024,
            themes_dir: shipped_themes(),
            uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
            plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
            environment: Environment::Production,
            trusted_proxies: TrustedProxies::None,
        };
        let options = AppOptions {
            database: Some(self.test.shared()),
            definitions,
            ..AppOptions::default()
        };
        Client::tracked(rocket_with_options(config, options))
            .await
            .expect("the app ignites")
    }
}

fn at(day: u32) -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, day)
        .unwrap()
        .and_hms_opt(8, 5, 9)
        .unwrap()
}

const HOME: &str = "https://example.test";

/// The response to `uri`: status, the `Location` and `Content-Type` headers, and the body.
async fn fetch(client: &Client, uri: &str) -> (Status, Option<String>, Option<String>, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    let location = response.headers().get_one("Location").map(str::to_owned);
    let kind = response
        .headers()
        .get_one("Content-Type")
        .map(str::to_owned);
    (
        status,
        location,
        kind,
        response.into_string().await.unwrap_or_default(),
    )
}

/// The request answers 301 to `to`.
async fn assert_moved(client: &Client, uri: &str, to: &str) {
    let (status, location, _, body) = fetch(client, uri).await;
    assert_eq!(status, Status::MovedPermanently, "{uri}: {body}");
    assert_eq!(location.as_deref(), Some(to), "{uri}");
}

/// The request answers `status` and does not redirect.
async fn assert_status(client: &Client, uri: &str, status: Status) -> String {
    let (got, location, _, body) = fetch(client, uri).await;
    assert_eq!(got, status, "{uri}: {body}");
    assert_eq!(location, None, "{uri}");
    body
}

fn item_count(xml: &str) -> usize {
    xml.matches("<item>").count()
}

async fn category(site: &Site, name: &str) -> Term {
    Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new(name))
        .await
        .expect("creates the category")
}

// Failure 1: `/feed/` is the RSS 2.0 feed of the site (`feed-rss2.php`).

#[rocket::async_test]
async fn the_site_feed_is_rss_2() {
    let site = Site::new().await;
    site.option("blogdescription", json!("Just another site"))
        .await;
    let news = category(&site, "News").await;
    let post = site
        .post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    site.post("post", "Second & third", "second", 8).await;
    // Pages are not in the posts feed.
    site.post("page", "About", "about", 9).await;
    let client = site.client(Vec::new()).await;

    let (status, location, kind, body) = fetch(&client, "/feed/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert_eq!(location, None);
    assert_eq!(kind.as_deref(), Some("application/rss+xml; charset=UTF-8"));
    assert!(
        body.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
        "{body}"
    );
    for text in [
        "<rss version=\"2.0\"",
        "<title>Test Site</title>",
        "<atom:link href=\"https://example.test/feed/\" rel=\"self\" type=\"application/rss+xml\" />",
        "<link>https://example.test</link>",
        "<description>Just another site</description>",
        "<language>en-US</language>",
        "<lastBuildDate>",
        "<title>Hello permalinks</title>",
        "<title>Second &amp; third</title>",
        "<link>https://example.test/hello-permalinks/</link>",
        "<dc:creator><![CDATA[e2eadmin]]></dc:creator>",
        "<pubDate>Sat, 07 Mar 2026 08:05:09 +0000</pubDate>",
        "<category><![CDATA[News]]></category>",
        "<description><![CDATA[Body of Hello permalinks.]]></description>",
        "<content:encoded><![CDATA[<p>Body of Hello permalinks.</p>",
    ] {
        assert!(body.contains(text), "missing `{text}`: {body}");
    }
    // The guid is the post's `?p=` address, not a permalink.
    assert!(
        body.contains(&format!(
            "<guid isPermaLink=\"false\">https://example.test/?p={}</guid>",
            post.id
        )),
        "{body}"
    );
    assert_eq!(item_count(&body), 2, "{body}");
    // Newest first.
    assert!(body.find("Second &amp; third").unwrap() < body.find("Hello permalinks").unwrap());

    // `/feed/rss2/` and `?feed=rss2` are the same feed.
    for uri in ["/feed/rss2/", "/?feed=rss2"] {
        let (status, _, kind, body) = fetch(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        assert_eq!(item_count(&body), 2, "{uri}");
        assert!(kind.unwrap().starts_with("application/rss+xml"), "{uri}");
    }
}

#[rocket::async_test]
async fn the_category_tag_and_author_feeds_list_their_posts() {
    let site = Site::new().await;
    // The nicename is the name's slug and the lowest id wins, so a shared database needs a name
    // no earlier test used.
    let writer = format!("writer{}", site.author);
    raw::execute(
        site.db(),
        "UPDATE users SET name = ? WHERE id = ?",
        &[writer.clone().into(), site.author.into()],
    )
    .await
    .unwrap();
    let news = category(&site, "News").await;
    let launch = Term::create(site.db(), &Taxonomy::POST_TAG, NewTerm::new("launch"))
        .await
        .unwrap();
    let inside = site.post("post", "In both", "in-both", 7).await;
    inside
        .sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    inside
        .sync_terms(site.db(), &Taxonomy::POST_TAG, &[launch.term_taxonomy_id])
        .await
        .unwrap();
    site.post("post", "Outside", "outside", 8).await;
    let client = site.client(Vec::new()).await;

    let author_uri = format!("/author/{writer}/feed/");
    let author_title = format!("<title>{writer} – Test Site</title>");
    for (uri, title) in [
        ("/category/news/feed/", "<title>News – Test Site</title>"),
        ("/tag/launch/feed/", "<title>launch – Test Site</title>"),
        (author_uri.as_str(), author_title.as_str()),
    ] {
        let (status, _, kind, body) = fetch(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        assert!(kind.unwrap().starts_with("application/rss+xml"), "{uri}");
        assert!(body.contains(title), "{uri}: {body}");
        assert!(body.contains("<title>In both</title>"), "{uri}: {body}");
        // Only the author's feed has the post outside the category and the tag.
        let all = uri.starts_with("/author/");
        assert_eq!(
            body.contains("<title>Outside</title>"),
            all,
            "{uri}: {body}"
        );
        assert!(
            body.contains("<category><![CDATA[launch]]></category>"),
            "{uri}"
        );
    }
    // A category that does not exist has no feed.
    assert_status(&client, "/category/nothing/feed/", Status::NotFound).await;
}

// Failure 2: `/comments/feed/` is the comments feed (`feed-rss2-comments.php`).

#[rocket::async_test]
async fn the_comments_feed_is_rss_2() {
    let site = Site::new().await;
    site.post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    let client = site.client(Vec::new()).await;

    let (status, location, kind, body) = fetch(&client, "/comments/feed/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert_eq!(location, None);
    assert_eq!(kind.as_deref(), Some("application/rss+xml; charset=UTF-8"));
    assert!(body.contains("<rss version=\"2.0\""), "{body}");
    assert!(
        body.contains("<title>Comments for Test Site</title>"),
        "{body}"
    );
    assert!(
        body.contains("<atom:link href=\"https://example.test/comments/feed/\""),
        "{body}"
    );
    // Mission Control has no comments yet: the channel has no items, as WordPress's has none
    // for a site without comments.
    assert_eq!(item_count(&body), 0, "{body}");

    // A post's comments feed.
    let (status, _, _, body) = fetch(&client, "/hello-permalinks/feed/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(
        body.contains("<title>Comments on: Hello permalinks</title>"),
        "{body}"
    );
    assert!(
        body.contains("<link>https://example.test/hello-permalinks/</link>"),
        "{body}"
    );
}

// Failure 3: a pretty URL without its trailing slash is a 301 to the slash link
// (`redirect_canonical`, `user_trailingslashit`).

#[rocket::async_test]
async fn a_post_without_the_trailing_slash_redirects_to_it() {
    let site = Site::new().await;
    site.post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    site.post("page", "About", "about", 9).await;
    category(&site, "News").await;
    let client = site.client(Vec::new()).await;

    assert_moved(
        &client,
        "/hello-permalinks",
        "https://example.test/hello-permalinks/",
    )
    .await;
    // The query string stays.
    assert_moved(
        &client,
        "/hello-permalinks?utm=1",
        "https://example.test/hello-permalinks/?utm=1",
    )
    .await;
    // Pages, archives and feeds are the same.
    assert_moved(&client, "/about", "https://example.test/about/").await;
    assert_moved(
        &client,
        "/category/news",
        "https://example.test/category/news/",
    )
    .await;
    assert_moved(&client, "/feed", "https://example.test/feed/").await;
    // The link with the slash, the root and a search stay.
    assert_status(&client, "/hello-permalinks/", Status::Ok).await;
    assert_status(&client, "/", Status::Ok).await;
    assert_status(&client, "/search/hello", Status::Ok).await;
    // A request that is not found is not redirected.
    assert_status(&client, "/no-such-page", Status::NotFound).await;
}

// Failure 4: the same under the day and name structure.

#[rocket::async_test]
async fn a_dated_post_without_the_trailing_slash_redirects_to_it() {
    let site = Site::new().await;
    site.option(
        "permalink_structure",
        json!("/%year%/%monthnum%/%day%/%postname%/"),
    )
    .await;
    site.post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    let client = site.client(Vec::new()).await;

    assert_moved(
        &client,
        "/2026/03/07/hello-permalinks",
        "https://example.test/2026/03/07/hello-permalinks/",
    )
    .await;
    assert_status(&client, "/2026/03/07/hello-permalinks/", Status::Ok).await;
}

#[rocket::async_test]
async fn a_structure_without_a_trailing_slash_removes_it() {
    let site = Site::new().await;
    site.option("permalink_structure", json!("/%postname%"))
        .await;
    site.post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    let client = site.client(Vec::new()).await;

    assert_moved(
        &client,
        "/hello-permalinks/",
        "https://example.test/hello-permalinks",
    )
    .await;
    assert_status(&client, "/hello-permalinks", Status::Ok).await;
}

// Failure 5: the old link of a post after the structure changes
// (`redirect_guess_404_permalink`).

#[rocket::async_test]
async fn the_old_link_after_a_structure_change_redirects_to_the_new_one() {
    let site = Site::new().await;
    let post = site
        .post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    site.option(
        "permalink_structure",
        json!("/%year%/%monthnum%/%day%/%postname%/"),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let dated = "https://example.test/2026/03/07/hello-permalinks/";

    assert_moved(&client, "/hello-permalinks/", dated).await;
    // The guess is loose, as WordPress's: the start of the slug is enough.
    assert_moved(&client, "/hello-perm/", dated).await;
    // The plain address still goes to the dated link.
    assert_moved(&client, &format!("/?p={}", post.id), dated).await;
    // A name no slug starts with is a 404.
    assert_status(&client, "/nothing-like-it/", Status::NotFound).await;
    // A draft's slug is not guessed.
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Draft,
            title: "Secret".to_owned(),
            slug: "secret-draft".to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    assert_status(&client, "/secret-draft/", Status::NotFound).await;
}

// Failure 6: the post type archive's title is the type's plural label (`post_type_archive_title`).

#[rocket::async_test]
async fn a_post_type_archive_is_titled_with_the_plural_label() {
    let site = Site::new().await;
    site.post("book", "Dune", "dune", 7).await;
    let client = site
        .client(vec![
            PostType::new("book")
                .public(true)
                .has_archive(true)
                .labels("Books", "Book")
                .build()
                .unwrap()
                .into(),
        ])
        .await;

    let body = assert_status(&client, "/book/", Status::Ok).await;
    assert!(body.contains("<title>Books – Test Site</title>"), "{body}");
    assert!(!body.contains("<title>book – Test Site</title>"), "{body}");
    assert!(body.contains("Dune"), "{body}");
}

// Failure 7: `?cat=` is a 301 to the category's link (`redirect_canonical`).

#[rocket::async_test]
async fn a_category_id_redirects_to_the_category_link() {
    let site = Site::new().await;
    let news = category(&site, "News").await;
    let post = site.post("post", "In news", "in-news", 7).await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;

    assert_moved(
        &client,
        &format!("/?cat={}", news.term_id),
        "https://example.test/category/news/",
    )
    .await;
    // The other variables stay, the category's go.
    assert_moved(
        &client,
        &format!("/?cat={}&utm=1", news.term_id),
        "https://example.test/category/news/?utm=1",
    )
    .await;
    assert_moved(
        &client,
        "/?category_name=news",
        "https://example.test/category/news/",
    )
    .await;
    // The tag's id and name are the same.
    let launch = Term::create(site.db(), &Taxonomy::POST_TAG, NewTerm::new("launch"))
        .await
        .unwrap();
    post.sync_terms(site.db(), &Taxonomy::POST_TAG, &[launch.term_taxonomy_id])
        .await
        .unwrap();
    assert_moved(&client, "/?tag=launch", "https://example.test/tag/launch/").await;
    // A category that does not exist is a 404, as it is.
    assert_status(&client, "/?cat=99999", Status::NotFound).await;
    // The pretty link answers.
    assert_status(&client, "/category/news/", Status::Ok).await;
}

// Failure 8: `?author=` is a 301 to the author's link (`redirect_canonical`).

#[rocket::async_test]
async fn an_author_id_redirects_to_the_author_link() {
    let site = Site::new().await;
    site.post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    let client = site.client(Vec::new()).await;

    let nicename = nicename_of(&site).await;
    assert_moved(
        &client,
        &format!("/?author={}", site.author),
        &format!("https://example.test/author/{nicename}/"),
    )
    .await;
    assert_moved(
        &client,
        &format!("/?author={}&utm=1", site.author),
        &format!("https://example.test/author/{nicename}/?utm=1"),
    )
    .await;
    assert_status(&client, &format!("/author/{nicename}/"), Status::Ok).await;
    // An author with no published post is not redirected: the archive answers where it is
    // (WordPress checks for a published post before it redirects).
    raw::execute(
        site.db(),
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[
            "silent".into(),
            unique_email("silent").into(),
            "hash".into(),
        ],
    )
    .await
    .unwrap();
    let id: i64 = raw::fetch_scalar(site.db(), "SELECT MAX(id) FROM users", &[])
        .await
        .unwrap();
    let (status, location, _, _) = fetch(&client, &format!("/?author={id}")).await;
    assert_eq!(location, None);
    assert_ne!(status, Status::MovedPermanently);
}

// The plain addresses of posts and pages still go to the pretty link.

#[rocket::async_test]
async fn plain_post_and_page_addresses_still_redirect() {
    let site = Site::new().await;
    let post = site
        .post("post", "Hello permalinks", "hello-permalinks", 7)
        .await;
    let page = site.post("page", "About", "about", 9).await;
    let client = site.client(Vec::new()).await;

    assert_moved(
        &client,
        &format!("/?p={}", post.id),
        "https://example.test/hello-permalinks/",
    )
    .await;
    assert_moved(
        &client,
        &format!("/?page_id={}", page.id),
        "https://example.test/about/",
    )
    .await;
}
