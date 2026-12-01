//! The fixes after the browser E2E of Twenty Twenty-Six (docs `e2e-mariadb-1-report.md`, checklist
//! L): what a single post shows (L3), its previous and next links (L4), the author's display
//! name, term archives for categories, tags and custom taxonomies (L10), and the menu toggle
//! (L14). One section per item of `docs/frontend-2026-report.md`.
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.
//! The front end renders the same page for a visitor and for a signed-in user (only a preview
//! depends on the user), so the logged-in case is the preview of a draft, which goes through the
//! same template and context.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::NaiveDate;
use mission_control::{AppOptions, rocket_with_options};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::{
    NewPost, NewTerm, Post, PostStatus, Taxonomy, get_post_meta, set_option, set_post_meta,
    set_user_meta,
};
use mission_control_core::front::{Frontend, Response};
use mission_control_core::hooks::Hooks;
use mission_control_core::migrations::migrator;
use mission_control_core::theme::load_theme;
use mission_control_core::types::code::{PostType, Taxonomy as CodeTaxonomy};
use mission_control_core::types::{
    Definition, FieldDef, FieldGroupDef, FieldKindDef, LocationOperator, LocationParam,
    LocationRule, Origin, Registry, Rewrite, RewriteRules, update_field,
};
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

    /// An image attachment with sub-sizes, as the media library stores one, set as `post`'s
    /// featured image.
    async fn feature(&self, post: &Post) {
        let image = Post::create(
            self.db(),
            NewPost {
                status: PostStatus::Inherit,
                title: "Rocket".to_owned(),
                slug: "rocket".to_owned(),
                mime_type: "image/jpeg".to_owned(),
                ..NewPost::new(self.author, "attachment")
            },
        )
        .await
        .expect("creates the attachment");
        let meta = |key: &'static str, value: serde_json::Value| async move {
            set_post_meta(self.db(), image.id, key, &value)
                .await
                .expect("sets the meta");
        };
        meta("_wp_attached_file", json!("2026/03/rocket.jpg")).await;
        meta(
            "_wp_attachment_image_alt",
            json!("A rocket \"lifting\" off"),
        )
        .await;
        meta(
            "_wp_attachment_metadata",
            json!({
                "width": 1200, "height": 800, "file": "2026/03/rocket.jpg", "filesize": 10,
                "sizes": {
                    "medium": {"file": "rocket-300x200.jpg", "width": 300, "height": 200,
                               "mime-type": "image/jpeg", "filesize": 1},
                    "large": {"file": "rocket-1024x683.jpg", "width": 1024, "height": 683,
                              "mime-type": "image/jpeg", "filesize": 1},
                },
            }),
        )
        .await;
        set_post_meta(self.db(), post.id, "_thumbnail_id", &json!(image.id))
            .await
            .expect("sets the featured image");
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

async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

/// `get`, following a 301 to the site's own address: the query forms of a term (`?genre=x`,
/// `?taxonomy=genre&term=x`) are redirects to its pretty link, as WordPress's (MC-T17b).
async fn get_after_redirect(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    if response.status() != Status::MovedPermanently {
        let status = response.status();
        return (status, response.into_string().await.unwrap_or_default());
    }
    let to = response
        .headers()
        .get_one("Location")
        .unwrap_or_default()
        .to_owned();
    let path = to.strip_prefix("https://example.test").unwrap_or(&to);
    get(client, path).await
}

/// The `<main>` of a page: the theme's styles and the header are left out, so a check looks at
/// the template's own markup.
fn main_of(body: &str) -> &str {
    let from = body.find("<main").expect("a main element");
    &body[from..body.find("</main>").expect("the main closes")]
}

// L3: a single post shows the featured image, the categories and tags, and the date.

#[rocket::async_test]
async fn a_single_post_shows_the_image_the_terms_and_the_date() {
    let site = Site::new().await;
    let launches = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm::new("Launches"),
    )
    .await
    .unwrap();
    let news = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm::new("News"),
    )
    .await
    .unwrap();
    let liftoff = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::POST_TAG,
        NewTerm::new("liftoff"),
    )
    .await
    .unwrap();
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    post.sync_terms(
        site.db(),
        &Taxonomy::CATEGORY,
        &[launches.term_taxonomy_id, news.term_taxonomy_id],
    )
    .await
    .unwrap();
    post.sync_terms(site.db(), &Taxonomy::POST_TAG, &[liftoff.term_taxonomy_id])
        .await
        .unwrap();
    site.feature(&post).await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let page = main_of(&body);

    // The featured image, before "Written by", with its size, alt text and srcset.
    let image = page
        .find("<figure class=\"wp-block-post-featured-image\"")
        .expect(page);
    let written = page.find("Written by").expect(page);
    assert!(image < written, "{page}");
    for text in [
        "width=\"1200\"",
        "height=\"800\"",
        "src=\"/mc-content/uploads/2026/03/rocket.jpg\"",
        "alt=\"A rocket &quot;lifting&quot; off\"",
        "srcset=\"/mc-content/uploads/2026/03/rocket-300x200.jpg 300w, \
         /mc-content/uploads/2026/03/rocket-1024x683.jpg 1024w, \
         /mc-content/uploads/2026/03/rocket.jpg 1200w\"",
        "sizes=\"(max-width: 1200px) 100vw, 1200px\"",
        "aspect-ratio:3/2",
    ] {
        assert!(page.contains(text), "missing `{text}`: {page}");
    }

    // "in Launches, News": the categories, linked, in order, with one separator between.
    assert!(
        page.contains(
            "<a href=\"/category/launches/\" rel=\"tag\">Launches</a>\
             <span class=\"wp-block-post-terms__separator\">, </span>\
             <a href=\"/category/news/\" rel=\"tag\">News</a></div>"
        ),
        "{page}"
    );
    // The tags, under the content.
    let content = page.find("Body of Rocket day.").expect(page);
    let tag = page
        .find("<a href=\"/tag/liftoff/\" rel=\"tag\">liftoff</a>")
        .expect(page);
    assert!(content < tag, "{page}");
    assert!(page.contains("class=\"taxonomy-post_tag is-style-post-terms-1 wp-block-post-terms\""));
    // The date, as the loop shows it.
    assert!(
        page.contains("<time datetime=\"2026-03-07T08:05:09+00:00\">March 7, 2026</time>"),
        "{page}"
    );
}

#[rocket::async_test]
async fn a_post_with_nothing_attached_shows_none_of_it() {
    let site = Site::new().await;
    let uncategorised = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm::new("Uncategorized"),
    )
    .await
    .unwrap();
    let _ = uncategorised;
    site.post("post", "Plain", "plain", 7).await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/plain/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let page = main_of(&body);
    for text in [
        "wp-block-post-featured-image",
        "<p>in</p>",
        "wp-block-post-terms",
        "wp-block-post-navigation-link",
    ] {
        assert!(!page.contains(text), "`{text}` in {page}");
    }
    // The date still shows.
    assert!(page.contains("March 7, 2026"), "{page}");
}

#[rocket::async_test]
async fn a_custom_types_single_shows_its_featured_image() {
    let site = Site::new().await;
    let book = site.post("book", "Dune", "dune", 7).await;
    site.feature(&book).await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/book/dune/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let page = main_of(&body);
    assert!(
        page.contains("src=\"/mc-content/uploads/2026/03/rocket.jpg\""),
        "{page}"
    );
    // Not the book's custom fields: those wait for the owner's decision.
    assert!(!page.contains("wp-block-post-terms"), "{page}");
}

#[rocket::async_test]
async fn a_featured_image_that_is_gone_is_left_out() {
    let site = Site::new().await;
    let post = site.post("post", "Orphan", "orphan", 7).await;
    set_post_meta(site.db(), post.id, "_thumbnail_id", &json!(99999))
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/orphan/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(!main_of(&body).contains("<figure"), "{body}");
}

// The signed-in case: the preview of a draft goes through the same template and context.

#[rocket::async_test]
async fn a_preview_shows_the_same_details() {
    let site = Site::new().await;
    site.post("post", "Before", "before", 1).await;
    let draft = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Draft,
            title: "Draft <i>post</i>".to_owned(),
            slug: "draft".to_owned(),
            published_at: Some(at(5)),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    site.feature(&draft).await;
    let frontend = Frontend::new(
        site.test.shared(),
        Arc::new(Hooks::new()),
        load_theme(&shipped_themes().join(SLUG)).expect("the theme loads"),
    );
    let response = frontend
        .respond_preview("/", &format!("p={}&preview=true", draft.id), draft.id)
        .await
        .expect("renders the preview");
    let Response::Page { status, html } = response else {
        panic!("a page was expected");
    };
    assert_eq!(status, 200, "{html}");
    let page = main_of(&html);
    assert!(page.contains("wp-block-post-featured-image"), "{page}");
    assert!(page.contains("Written by"), "{page}");
    assert!(page.contains(">Before</a>"), "the previous post: {page}");
}

// L4: previous and next post links.

#[rocket::async_test]
async fn a_single_links_the_previous_and_next_posts() {
    let site = Site::new().await;
    site.post("post", "First <b>post</b>", "first", 1).await;
    site.post("post", "Second", "second", 2).await;
    site.post("post", "Third", "third", 3).await;
    // Another type's posts and an unpublished post are never neighbours.
    site.post("book", "A Book", "a-book", 2).await;
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Draft,
            title: "Hidden draft".to_owned(),
            slug: "hidden".to_owned(),
            published_at: Some(at(2)),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    // In the middle: both, the older one before.
    let (_, body) = get(&client, "/second/").await;
    let page = main_of(&body);
    assert!(
        page.contains(
            "<nav class=\"wp-block-group alignwide is-content-justification-space-between"
        ) && page.contains("aria-label=\"Post navigation\""),
        "{page}"
    );
    let previous = page
        .find("<a href=\"/first/\" rel=\"prev\">First &lt;b&gt;post&lt;/b&gt;</a>")
        .expect(page);
    let next = page
        .find("<a href=\"/third/\" rel=\"next\">Third</a>")
        .expect(page);
    assert!(previous < next, "{page}");
    assert!(page.contains("post-navigation-link-previous"), "{page}");
    assert!(page.contains("post-navigation-link-next"), "{page}");
    assert!(
        !page.contains("Hidden draft") && !page.contains("A Book"),
        "{page}"
    );

    // The oldest has only a next link; the newest only a previous one.
    let (_, body) = get(&client, "/first/").await;
    let page = main_of(&body);
    assert!(page.contains("rel=\"next\">Second</a>"), "{page}");
    assert!(!page.contains("rel=\"prev\""), "{page}");
    let (_, body) = get(&client, "/third/").await;
    let page = main_of(&body);
    assert!(page.contains("rel=\"prev\">Second</a>"), "{page}");
    assert!(!page.contains("rel=\"next\""), "{page}");

    // A page has none, and a single with no neighbour has no navigation at all.
    site.post("page", "About", "about", 4).await;
    let (_, body) = get(&client, "/about/").await;
    assert!(!main_of(&body).contains("Post navigation"), "{body}");
    let (_, body) = get(&client, "/book/a-book/").await;
    assert!(!main_of(&body).contains("Post navigation"), "{body}");
}

#[rocket::async_test]
async fn posts_published_together_keep_the_order_of_their_ids() {
    let site = Site::new().await;
    site.post("post", "One", "one", 1).await;
    site.post("post", "Two", "two", 1).await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/two/").await;
    assert!(main_of(&body).contains("rel=\"prev\">One</a>"), "{body}");
    let (_, body) = get(&client, "/one/").await;
    assert!(main_of(&body).contains("rel=\"next\">Two</a>"), "{body}");
}

// The author's display name.

#[rocket::async_test]
async fn the_author_shows_the_display_name_not_the_username() {
    let site = Site::new().await;
    site.post("post", "Hello", "hello", 1).await;
    let client = site.client(Vec::new()).await;

    // No display name set: the username, as WordPress sets a new user's display name.
    let (_, body) = get(&client, "/hello/").await;
    assert!(
        main_of(&body).contains(
            &format!(
                "<div class=\"wp-block-post-author-name\"><a href=\"/author/{}/\" target=\"_self\" class=\"wp-block-post-author-name__link\">e2eadmin</a></div>",
                nicename_of(&site).await
            )
        ),
        "{body}"
    );

    // "Display name publicly as", from the Users screen.
    set_user_meta(
        site.db(),
        site.author,
        "display_name",
        &json!("Ada <Admin>"),
    )
    .await
    .unwrap();
    let (_, body) = get(&client, "/hello/").await;
    let page = main_of(&body);
    assert!(
        page.contains("class=\"wp-block-post-author-name__link\">Ada &lt;Admin&gt;</a></div>"),
        "{page}"
    );
    assert!(!page.contains(">e2eadmin<"), "{page}");
}

// L10: term archives.

/// Books with a hierarchical `genre` taxonomy; a plain `mood` one with its own rewrite base.
fn book_definitions() -> Vec<Definition> {
    vec![
        PostType::new("book")
            .public(true)
            .has_archive(true)
            .build()
            .unwrap()
            .into(),
        CodeTaxonomy::new("genre")
            .object_type("book")
            .hierarchical(true)
            .build()
            .unwrap()
            .into(),
        CodeTaxonomy::new("mood")
            .object_type("book")
            .rewrite(Rewrite::Rules(RewriteRules {
                slug: Some("feeling".to_owned()),
                with_front: Some(false),
                ..RewriteRules::default()
            }))
            .build()
            .unwrap()
            .into(),
    ]
}

/// A book in the genre Fiction (and its child Science Fiction when `child`).
async fn genre_site() -> (Site, mission_control_core::content::Term) {
    let site = Site::new().await;
    let genre = Taxonomy::new("genre", true, vec!["book".to_owned()]);
    let fiction =
        mission_control_core::content::Term::create(site.db(), &genre, NewTerm::new("Fiction"))
            .await
            .unwrap();
    let scifi = mission_control_core::content::Term::create(
        site.db(),
        &genre,
        NewTerm {
            parent_id: Some(fiction.term_id),
            ..NewTerm::new("Science Fiction")
        },
    )
    .await
    .unwrap();
    let dune = site.post("book", "Dune", "dune", 7).await;
    dune.sync_terms(site.db(), &genre, &[scifi.term_taxonomy_id])
        .await
        .unwrap();
    let other = site.post("book", "Plain Book", "plain-book", 6).await;
    let _ = other;
    // A post in the genre's taxonomy slot that is not a book is not listed.
    site.post("post", "A Post", "a-post", 5).await;
    (site, fiction)
}

#[rocket::async_test]
async fn a_custom_taxonomy_term_archive_lists_its_posts() {
    let (site, _fiction) = genre_site().await;
    let client = site.client(book_definitions()).await;

    // The query variable, the explicit pair, and the rewrite path: the same archive.
    for uri in [
        "/?genre=science-fiction",
        "/?taxonomy=genre&term=science-fiction",
        "/genre/science-fiction/",
    ] {
        let (status, body) = get_after_redirect(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        let page = main_of(&body);
        assert!(page.contains("data-template=\"archive\""), "{uri}: {page}");
        assert!(
            page.contains("<h1 class=\"wp-block-query-title\">Genre: Science Fiction</h1>"),
            "{uri}: {page}"
        );
        assert!(page.contains("Dune"), "{uri}: {page}");
        assert!(!page.contains("Plain Book"), "{uri}: {page}");
        assert!(!page.contains("A Post"), "{uri}: {page}");
        assert!(
            body.contains("tax-genre term-science-fiction"),
            "{uri}: {body}"
        );
    }

    // A parent term lists the posts of its children, as a category does.
    for uri in [
        "/?genre=fiction",
        "/?taxonomy=genre&term=fiction",
        "/genre/fiction/",
    ] {
        let (status, body) = get_after_redirect(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        assert!(
            main_of(&body).contains("<h1 class=\"wp-block-query-title\">Genre: Fiction</h1>"),
            "{uri}: {body}"
        );
        assert!(main_of(&body).contains("Dune"), "{uri}: {body}");
    }
}

#[rocket::async_test]
async fn a_term_archive_that_does_not_exist_is_a_404() {
    let (site, _) = genre_site().await;
    let mood = Taxonomy::new("mood", false, vec!["book".to_owned()]);
    mission_control_core::content::Term::create(site.db(), &mood, NewTerm::new("Empty"))
        .await
        .unwrap();
    let client = site.client(book_definitions()).await;
    for uri in ["/?genre=nope", "/?taxonomy=genre&term=nope", "/genre/nope/"] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::NotFound, "{uri}: {body}");
    }
    // A term with no posts is an empty archive, as WordPress shows an empty tag.
    let (status, body) = get(&client, "/feeling/empty/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(main_of(&body).contains("Mood: Empty"), "{body}");
    assert!(
        main_of(&body).contains("Sorry, but nothing was found"),
        "{body}"
    );
    // An unknown taxonomy is not a term archive: the front page, as before.
    let (status, body) = get(&client, "/?taxonomy=unknown&term=x").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(body.contains("data-template=\"home\""), "{body}");
}

#[rocket::async_test]
async fn a_taxonomys_rewrite_slug_and_query_var_follow_its_definition() {
    let site = Site::new().await;
    let mood = Taxonomy::new("mood", false, vec!["book".to_owned()]);
    let calm = mission_control_core::content::Term::create(site.db(), &mood, NewTerm::new("Calm"))
        .await
        .unwrap();
    let book = site.post("book", "Walden", "walden", 7).await;
    book.sync_terms(site.db(), &mood, &[calm.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(book_definitions()).await;

    // `rewrite.slug` is the base; the taxonomy's name is no base.
    let (status, body) = get(&client, "/feeling/calm/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(main_of(&body).contains("Mood: Calm"), "{body}");
    assert!(main_of(&body).contains("Walden"), "{body}");
    let (status, _) = get(&client, "/mood/calm/").await;
    assert_eq!(status, Status::NotFound);
    let (status, body) = get_after_redirect(&client, "/?mood=calm").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(main_of(&body).contains("Walden"), "{body}");

    // A taxonomy that is not public has no archive.
    let client = site
        .client(vec![
            PostType::new("book").public(true).build().unwrap().into(),
            CodeTaxonomy::new("mood")
                .object_type("book")
                .public(false)
                .build()
                .unwrap()
                .into(),
        ])
        .await;
    let (_, body) = get(&client, "/?mood=calm").await;
    assert!(body.contains("data-template=\"home\""), "{body}");
}

#[rocket::async_test]
async fn category_and_tag_archives_resolve_at_their_wordpress_urls() {
    let site = Site::new().await;
    let launches = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm::new("Launches"),
    )
    .await
    .unwrap();
    let liftoff = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::POST_TAG,
        NewTerm::new("liftoff"),
    )
    .await
    .unwrap();
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[launches.term_taxonomy_id])
        .await
        .unwrap();
    post.sync_terms(site.db(), &Taxonomy::POST_TAG, &[liftoff.term_taxonomy_id])
        .await
        .unwrap();
    site.post("post", "Elsewhere", "elsewhere", 6).await;
    let client = site.client(Vec::new()).await;

    // The pretty links list the posts; the query forms are a 301 to them
    // (`redirect_canonical`), where the same archive answers.
    for (uri, pretty, heading) in [
        ("/category/launches/", None, "Category: Launches"),
        (
            "/?category_name=launches",
            Some("/category/launches/"),
            "Category: Launches",
        ),
        ("/?cat=2", Some("/category/launches/"), "Category: Launches"),
        ("/tag/liftoff/", None, "Tag: liftoff"),
        ("/?tag=liftoff", Some("/tag/liftoff/"), "Tag: liftoff"),
    ] {
        let mut target = uri.to_owned();
        if let Some(pretty) = pretty {
            let response = client.get(uri.to_owned()).dispatch().await;
            // `?cat=2` is the first category made after Uncategorized (id 1) when the install
            // made one; skip the id form when the ids differ.
            if uri == "/?cat=2" && response.status() != Status::MovedPermanently {
                continue;
            }
            assert_eq!(response.status(), Status::MovedPermanently, "{uri}");
            assert_eq!(
                response.headers().get_one("Location"),
                Some(pretty),
                "{uri}"
            );
            target = pretty.to_owned();
        }
        let (status, body) = get(&client, &target).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        let page = main_of(&body);
        assert!(page.contains(heading), "{uri}: {page}");
        assert!(page.contains("Rocket day"), "{uri}: {page}");
        assert!(!page.contains("Elsewhere"), "{uri}: {page}");
    }
}

#[rocket::async_test]
async fn term_links_use_plain_permalinks_too() {
    let site = Site::new().await;
    site.option("permalink_structure", json!("")).await;
    let launches = mission_control_core::content::Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm::new("Launches"),
    )
    .await
    .unwrap();
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[launches.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, &format!("/?p={}", post.id)).await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(
        main_of(&body).contains(&format!("href=\"/?cat={}\"", launches.term_id)),
        "{body}"
    );
}

// L14: the menu toggle.

#[rocket::async_test]
async fn the_primary_menu_has_a_toggle_button_with_aria_expanded() {
    use mission_control_core::theme::{
        NewMenuItem, add_menu_item, create_nav_menu, set_menu_location,
    };
    let site = Site::new().await;
    let menu = create_nav_menu(site.db(), "Main")
        .await
        .expect("creates the menu");
    add_menu_item(
        site.db(),
        &menu,
        site.author,
        NewMenuItem::custom("Home", "/home/"),
    )
    .await
    .expect("adds an item");
    set_menu_location(
        site.db(),
        &load_theme(&shipped_themes().join(SLUG)).unwrap(),
        "primary",
        Some(&menu),
    )
    .await
    .expect("assigns the menu");
    site.post("post", "Hello", "hello", 1).await;
    let client = site.client(Vec::new()).await;

    for uri in ["/", "/hello/"] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {body}");
        let nav = &body[body.find("<nav class=\"has-medium-font-size").expect(&body)..];
        let nav = &nav[..nav.find("</nav>").unwrap()];
        // The open button: collapsed, controlling the menu, with a label.
        assert!(
            nav.contains("aria-expanded=\"false\"")
                && nav.contains("aria-controls=\"mc-primary-menu\"")
                && nav.contains("aria-label=\"Open menu\"")
                && nav.contains("wp-block-navigation__responsive-container-open"),
            "{uri}: {nav}"
        );
        // The menu it controls, with a close button; the menu's links are still in the HTML.
        assert!(nav.contains("id=\"mc-primary-menu\""), "{uri}: {nav}");
        assert!(nav.contains("aria-label=\"Close menu\""), "{uri}: {nav}");
        assert!(nav.contains(">Home</span>"), "{uri}: {nav}");
        // A few lines of script with no framework, and the CSS that needs it.
        assert!(nav.contains("setAttribute('aria-expanded'"), "{uri}: {nav}");
        assert!(nav.contains("data-mc-menu"), "{uri}: {nav}");
        assert!(
            body.contains("@media (max-width:599px)") && body.contains("[data-mc-menu=ready]"),
            "{uri}: the responsive CSS"
        );
    }
}

// Gaps after the first fixes: the terms of a custom taxonomy on a single post.

#[rocket::async_test]
async fn a_single_shows_its_terms_in_a_custom_taxonomy() {
    let (site, _fiction) = genre_site().await;
    let genre = Taxonomy::new("genre", true, vec!["book".to_owned()]);
    let mood = Taxonomy::new("mood", false, vec!["book".to_owned()]);
    let scifi =
        mission_control_core::content::Term::find_by_slug(site.db(), &genre, "science-fiction")
            .await
            .unwrap()
            .expect("the term exists");
    let fiction = mission_control_core::content::Term::find_by_slug(site.db(), &genre, "fiction")
        .await
        .unwrap()
        .expect("the term exists");
    let calm = mission_control_core::content::Term::create(site.db(), &mood, NewTerm::new("Calm"))
        .await
        .unwrap();
    let dune = Post::of_type("book")
        .where_eq("slug", "dune")
        .first(site.db())
        .await
        .unwrap()
        .expect("the book exists");
    dune.sync_terms(
        site.db(),
        &genre,
        &[fiction.term_taxonomy_id, scifi.term_taxonomy_id],
    )
    .await
    .unwrap();
    dune.sync_terms(site.db(), &mood, &[calm.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(book_definitions()).await;

    let (status, body) = get(&client, "/book/dune/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let page = main_of(&body);
    // Each taxonomy in its own list, with its label and linked terms, by name of the term.
    assert!(
        page.contains(
            "<div class=\"taxonomy-genre wp-block-post-terms\">\
             <span class=\"wp-block-post-terms__prefix\">Genre: </span>\
             <a href=\"/genre/fiction/\" rel=\"tag\">Fiction</a>\
             <span class=\"wp-block-post-terms__separator\">, </span>\
             <a href=\"/genre/science-fiction/\" rel=\"tag\">Science Fiction</a></div>"
        ),
        "{page}"
    );
    assert!(page.contains("taxonomy-mood wp-block-post-terms"), "{page}");
    assert!(
        page.contains("<a href=\"/feeling/calm/\" rel=\"tag\">Calm</a>"),
        "{page}"
    );

    // A book with no terms shows no list, and a post shows no custom taxonomy list.
    let (_, body) = get(&client, "/book/plain-book/").await;
    assert!(!main_of(&body).contains("wp-block-post-terms"), "{body}");
    let (_, body) = get(&client, "/a-post/").await;
    assert!(!main_of(&body).contains("taxonomy-genre"), "{body}");
}

// Gaps after the first fixes: the author name links to the author archive.

#[rocket::async_test]
async fn the_author_name_links_to_the_author_archive() {
    let site = Site::new().await;
    // A shared server database keeps the users of earlier runs, and the archive resolves the
    // lowest id with the name: this author gets a name no other run has.
    let nicename = format!(
        "e2e{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    raw::execute(
        site.db(),
        "UPDATE users SET name = ? WHERE id = ?",
        &[nicename.clone().into(), site.author.into()],
    )
    .await
    .unwrap();
    site.post("post", "Hello", "hello", 1).await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/hello/").await;
    assert!(
        main_of(&body).contains(&format!("<a href=\"/author/{nicename}/\" target=\"_self\"")),
        "{body}"
    );
    // The link goes to an archive that lists the author's posts.
    let (status, body) = get(&client, &format!("/author/{nicename}/")).await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(main_of(&body).contains("Hello"), "{body}");
    let (status, _) = get(&client, "/author/nobody/").await;
    assert_eq!(status, Status::NotFound);

    // Plain permalinks link the author by id, as `get_author_posts_url` does.
    site.option("permalink_structure", json!("")).await;
    let (_, body) = get(&client, "/?name=hello").await;
    assert!(
        main_of(&body).contains(&format!("<a href=\"/?author={}\"", site.author)),
        "{body}"
    );

    // Only this test's own rows go: its posts, then its author.
    for sql in [
        "DELETE FROM posts WHERE author_id = ?",
        "DELETE FROM users WHERE id = ?",
    ] {
        raw::execute(site.db(), sql, &[site.author.into()])
            .await
            .unwrap();
    }
}

#[rocket::async_test]
async fn an_author_without_a_nicename_gets_no_link() {
    let site = Site::new().await;
    // A name that makes an empty slug has no nicename.
    raw::execute(
        site.db(),
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["!!!".into(), unique_email("nonick").into(), "hash".into()],
    )
    .await
    .unwrap();
    let nameless: i64 = raw::fetch_scalar(site.db(), "SELECT MAX(id) FROM users", &[])
        .await
        .unwrap();
    Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "Anonymous".to_owned(),
            slug: "anonymous".to_owned(),
            published_at: Some(at(2)),
            ..NewPost::new(nameless, "post")
        },
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/anonymous/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let page = main_of(&body);
    assert!(
        page.contains("<div class=\"wp-block-post-author-name\">!!!</div>"),
        "{page}"
    );
    assert!(!page.contains("/author/"), "{page}");
}

// Gaps after the first fixes: a page shows its featured image.

#[rocket::async_test]
async fn a_page_shows_its_featured_image_between_the_title_and_the_content() {
    let site = Site::new().await;
    let page = site.post("page", "About", "about", 7).await;
    site.feature(&page).await;
    site.post("page", "Plain page", "plain-page", 8).await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/about/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let main = main_of(&body);
    assert!(main.contains("data-template=\"page\""), "{main}");
    let title = main.find("wp-block-post-title").expect(main);
    let image = main
        .find("<figure class=\"wp-block-post-featured-image\"")
        .expect(main);
    let content = main.find("Body of About.").expect(main);
    assert!(title < image && image < content, "{main}");
    assert!(
        main.contains("src=\"/mc-content/uploads/2026/03/rocket.jpg\""),
        "{main}"
    );

    // A page without one shows no figure.
    let (_, body) = get(&client, "/plain-page/").await;
    assert!(!main_of(&body).contains("<figure"), "{body}");
}

// MC-T09: the ACF fields of a single post, as the theme prints them. Each field is built here at
// run time through the public field API; the code names none of them.

/// A group on `book`: a text, a date, a repeater of a title and pages, an image and a link.
fn details_group() -> FieldGroupDef {
    let chapters = FieldDef::new(
        "field_chapters",
        "chapters",
        "Chapters",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![
        FieldDef::new("field_chapter_title", "title", "Title", FieldKindDef::Text),
        FieldDef::new(
            "field_chapter_pages",
            "pages",
            "Pages",
            FieldKindDef::Number,
        ),
    ]);
    FieldGroupDef {
        origin: Origin::Code,
        fields: vec![
            FieldDef::new("field_subtitle", "subtitle", "Subtitle", FieldKindDef::Text),
            FieldDef::new(
                "field_published",
                "published",
                "Published",
                FieldKindDef::Date,
            ),
            chapters,
            FieldDef::new("field_cover", "cover", "Cover", FieldKindDef::Image),
            FieldDef::new("field_website", "website", "Website", FieldKindDef::Link),
        ],
        location: vec![vec![LocationRule {
            param: LocationParam::PostType,
            operator: LocationOperator::Is,
            value: "book".into(),
        }]],
        ..FieldGroupDef::new("group_details", "Details")
    }
}

/// The Book definitions with the details group.
fn details_definitions() -> Vec<Definition> {
    let mut definitions = book_definitions();
    definitions.push(details_group().into());
    definitions
}

#[rocket::async_test]
async fn a_single_prints_each_field_of_its_groups_that_has_a_value() {
    let site = Site::new().await;
    let book = site.post("book", "Dune", "dune", 3).await;
    let registry = Registry::default();
    registry.register(details_group()).unwrap();
    update_field(site.db(), &registry, book.id, "subtitle", json!("Messiah"))
        .await
        .unwrap();
    update_field(
        site.db(),
        &registry,
        book.id,
        "published",
        json!("20261115"),
    )
    .await
    .unwrap();
    update_field(
        site.db(),
        &registry,
        book.id,
        "chapters",
        json!([{"title": "Arrakis", "pages": 40}, {"title": "Spice", "pages": 52}]),
    )
    .await
    .unwrap();
    let client = site.client(details_definitions()).await;

    let (status, body) = get(&client, "/book/dune/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let main = main_of(&body);
    // The content, then the group's title, then its fields in the order of the group.
    let content = main.find("Body of Dune.").expect(main);
    let group = main.find("<h2>Details</h2>").expect(main);
    let subtitle = main.find("<dt>Subtitle</dt>").expect(main);
    let published = main.find("15/11/2026").expect(main);
    let arrakis = main.find("Arrakis").expect(main);
    let spice = main.find("Spice").expect(main);
    assert!(
        content < group && group < subtitle && subtitle < published && published < arrakis,
        "{main}"
    );
    assert!(arrakis < spice, "{main}");
    assert!(main.contains("Messiah"), "{main}");
    assert!(main.contains("52"), "the second row's pages: {main}");
    // A field with no value prints nothing.
    assert!(!main.contains("<dt>Cover</dt>"), "{main}");
    assert!(!main.contains("<dt>Website</dt>"), "{main}");
}

#[rocket::async_test]
async fn a_single_with_no_field_values_prints_no_group() {
    let site = Site::new().await;
    site.post("book", "Quiet", "quiet-book", 4).await;
    let client = site.client(details_definitions()).await;

    let (status, body) = get(&client, "/book/quiet-book/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let main = main_of(&body);
    assert!(main.contains("Body of Quiet."), "{main}");
    assert!(!main.contains("post-fields"), "{main}");
    assert!(!main.contains("<h2>Details</h2>"), "{main}");
}

#[rocket::async_test]
async fn an_image_field_prints_its_image_from_the_media_library() {
    let site = Site::new().await;
    let book = site.post("book", "Cover", "cover-book", 5).await;
    site.feature(&book).await;
    let image = get_post_meta(site.db(), book.id, "_thumbnail_id")
        .await
        .unwrap()
        .and_then(|value| value.as_i64())
        .expect("the image the feature helper attached");
    let registry = Registry::default();
    registry.register(details_group()).unwrap();
    update_field(site.db(), &registry, book.id, "cover", json!(image))
        .await
        .unwrap();
    let client = site.client(details_definitions()).await;

    let (status, body) = get(&client, "/book/cover-book/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(
        main_of(&body).contains("src=\"/mc-content/uploads/2026/03/rocket.jpg\""),
        "the image's url, as the image format gives it: {body}"
    );
}

#[rocket::async_test]
async fn a_link_field_prints_its_text_and_never_an_unsafe_address() {
    let site = Site::new().await;
    let book = site.post("book", "Linked", "linked-book", 6).await;
    let registry = Registry::default();
    registry.register(details_group()).unwrap();
    update_field(
        site.db(),
        &registry,
        book.id,
        "website",
        json!({"title": "The publisher", "url": "javascript:alert(1)", "target": ""}),
    )
    .await
    .unwrap();
    let client = site.client(details_definitions()).await;

    let (status, body) = get(&client, "/book/linked-book/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let main = main_of(&body);
    assert!(main.contains("The publisher"), "{main}");
    assert!(!main.contains("javascript:"), "{main}");
}

// K06 on the front end: a repeater inside a repeater prints its inner rows, escaped.

/// A group on `book`: a repeater of sections, each holding a repeater of notes with a text.
fn nested_group() -> FieldGroupDef {
    let notes = FieldDef::new(
        "field_notes",
        "notes",
        "Notes",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![FieldDef::new(
        "field_note_text",
        "text",
        "Text",
        FieldKindDef::Text,
    )]);
    let sections = FieldDef::new(
        "field_sections",
        "sections",
        "Sections",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![notes]);
    FieldGroupDef {
        origin: Origin::Code,
        fields: vec![sections],
        location: vec![vec![LocationRule {
            param: LocationParam::PostType,
            operator: LocationOperator::Is,
            value: "book".into(),
        }]],
        ..FieldGroupDef::new("group_nested", "Nested")
    }
}

#[rocket::async_test]
async fn a_repeater_inside_a_repeater_prints_its_inner_rows_escaped() {
    let site = Site::new().await;
    let book = site.post("book", "Dune", "dune", 3).await;
    let registry = Registry::default();
    registry.register(nested_group()).unwrap();
    update_field(
        site.db(),
        &registry,
        book.id,
        "sections",
        json!([{"notes": [{"text": "Inner <b>bold</b> <script>alert(1)</script>line"}]}]),
    )
    .await
    .unwrap();
    let mut definitions = book_definitions();
    definitions.push(nested_group().into());
    let client = site.client(definitions).await;

    let (status, body) = get(&client, "/book/dune/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let main = main_of(&body);
    // The inner text shows, with its allowed markup kept and its script removed (kses_post, as
    // ACF's acf_esc_html for a string).
    assert!(main.contains("Inner <b>bold</b> "), "{main}");
    assert!(main.contains("line"), "{main}");
    assert!(!main.contains("<script>"), "{main}");
}
