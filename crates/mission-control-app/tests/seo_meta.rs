//! The core SEO metadata (SEOPress's titles and metas, social tags and robots; task MC-T40): a
//! post's or term's SEO title, meta description, canonical address, robots directives and Open
//! Graph and Twitter tags are printed by `mc_head()` and the document title, the dynamic tags
//! expand, values are escaped, and the editor and the site defaults screen save and reload them
//! in both admin themes.
//!
//! The front tests run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when
//! it is unset; so does the admin flow, on a database of its own (see `admin_support`).

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, new_post, post, run, sign_in, token, user};
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_option, get_post_meta, get_term_meta, set_post_meta, set_term_meta,
};
use mission_control_core::seo::meta::{
    CANONICAL, DESCRIPTION, FB_DESC, FB_IMG, FB_TITLE, OPTION, PRIMARY_CAT, ROBOTS_FOLLOW,
    ROBOTS_IMAGEINDEX, ROBOTS_INDEX, ROBOTS_SNIPPET, TITLE, TWITTER_DESC, TWITTER_IMG,
    TWITTER_TITLE,
};
use rocket::http::Status;
use seo_support::{Site, get, head_of};
use serde_json::json;

async fn meta(site: &Site, id: i64, key: &str, value: serde_json::Value) {
    set_post_meta(site.db(), id, key, &value).await.unwrap();
}

/// The text of the first `<title>` of `head`.
fn title_of(head: &str) -> String {
    let from = head.find("<title>").expect("a title") + "<title>".len();
    head[from..from + head[from..].find("</title>").unwrap()].to_owned()
}

#[rocket::async_test]
async fn a_post_with_an_seo_title_and_description_prints_them_in_the_head() {
    let site = Site::new().await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    meta(&site, post.id, TITLE, json!("Launch day | Test Site")).await;
    meta(&site, post.id, DESCRIPTION, json!("How the rocket flew.")).await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let head = head_of(&body);
    assert_eq!(title_of(head), "Launch day | Test Site", "{head}");
    assert_eq!(head.matches("<title>").count(), 1, "{head}");
    assert!(
        head.contains("<meta name=\"description\" content=\"How the rocket flew.\">"),
        "{head}"
    );
    // The site's own description is not printed as well.
    assert_eq!(head.matches("name=\"description\"").count(), 1, "{head}");
    // A post with no SEO title keeps WordPress's title; with no description, the tagline.
    site.post("post", "Plain", "plain", 8).await;
    let (_, body) = get(&client, "/plain/").await;
    let head = head_of(&body);
    assert_eq!(title_of(head), "Plain – Test Site", "{head}");
    assert!(
        head.contains("<meta name=\"description\" content=\"Just a test\">"),
        "{head}"
    );
}

#[rocket::async_test]
async fn open_graph_tags_print_the_saved_values_and_empty_ones_print_nothing() {
    let site = Site::new().await;
    site.option("blogdescription", json!("")).await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    meta(&site, post.id, FB_TITLE, json!("Share title")).await;
    meta(&site, post.id, FB_DESC, json!("Share description")).await;
    meta(
        &site,
        post.id,
        FB_IMG,
        json!("https://example.test/img/og.png"),
    )
    .await;
    site.post("page", "Bare page", "bare-page", 9).await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    for tag in [
        "<meta property=\"og:title\" content=\"Share title\">",
        "<meta property=\"og:description\" content=\"Share description\">",
        "<meta property=\"og:image\" content=\"https://example.test/img/og.png\">",
        "<meta property=\"og:type\" content=\"article\">",
        "<meta property=\"og:url\" content=\"https://example.test/rocket-day/\">",
        "<meta property=\"og:site_name\" content=\"Test Site\">",
    ] {
        assert!(head.contains(tag), "{tag}\n{head}");
    }

    // A page has no value saved, and the site has no description and no default image: the
    // title is the page's, and nothing is printed for the rest.
    let (_, body) = get(&client, "/bare-page/").await;
    let head = head_of(&body);
    assert!(
        head.contains("<meta property=\"og:title\" content=\"Bare page\">"),
        "{head}"
    );
    assert!(
        head.contains("<meta property=\"og:type\" content=\"website\">"),
        "{head}"
    );
    assert!(!head.contains("og:image"), "{head}");
    assert!(!head.contains("og:description"), "{head}");
    assert!(!head.contains("name=\"description\""), "{head}");
    assert!(!head.contains("twitter:image"), "{head}");
    assert!(!head.contains("twitter:description"), "{head}");
}

#[rocket::async_test]
async fn twitter_card_tags_print() {
    let site = Site::new().await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    meta(&site, post.id, TWITTER_TITLE, json!("Tweet title")).await;
    meta(&site, post.id, TWITTER_DESC, json!("Tweet description")).await;
    meta(
        &site,
        post.id,
        TWITTER_IMG,
        json!("https://example.test/img/tw.png"),
    )
    .await;
    let plain = site.post("post", "Plain", "plain", 8).await;
    meta(&site, plain.id, DESCRIPTION, json!("Only a description")).await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    for tag in [
        "<meta name=\"twitter:card\" content=\"summary\">",
        "<meta name=\"twitter:title\" content=\"Tweet title\">",
        "<meta name=\"twitter:description\" content=\"Tweet description\">",
        "<meta name=\"twitter:image\" content=\"https://example.test/img/tw.png\">",
    ] {
        assert!(head.contains(tag), "{tag}\n{head}");
    }
    // Without an image the tags fall back to the page's own.
    let (_, body) = get(&client, "/plain/").await;
    let head = head_of(&body);
    assert!(
        head.contains("<meta name=\"twitter:card\" content=\"summary\">"),
        "{head}"
    );
    assert!(
        head.contains("<meta name=\"twitter:title\" content=\"Plain – Test Site\">")
            || head.contains("<meta name=\"twitter:title\" content=\"Plain\">"),
        "{head}"
    );
    assert!(
        head.contains("<meta name=\"twitter:description\" content=\"Only a description\">"),
        "{head}"
    );
    assert!(!head.contains("twitter:image"), "{head}");
}

#[rocket::async_test]
async fn the_canonical_link_is_the_saved_one_or_the_page_address() {
    let site = Site::new().await;
    let moved = site.post("post", "Moved", "moved", 7).await;
    meta(
        &site,
        moved.id,
        CANONICAL,
        json!("https://example.test/original/"),
    )
    .await;
    site.post("post", "Own", "own", 8).await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/moved/").await;
    let head = head_of(&body);
    assert!(
        head.contains("<link rel=\"canonical\" href=\"https://example.test/original/\">"),
        "{head}"
    );
    assert_eq!(head.matches("rel=\"canonical\"").count(), 1, "{head}");
    let (_, body) = get(&client, "/own/").await;
    assert!(
        head_of(&body).contains("<link rel=\"canonical\" href=\"https://example.test/own/\">"),
        "{}",
        head_of(&body)
    );
}

#[rocket::async_test]
async fn noindex_prints_the_robots_meta_and_no_directive_prints_none_of_them() {
    let site = Site::new().await;
    let hidden = site.post("post", "Hidden", "hidden", 7).await;
    meta(&site, hidden.id, ROBOTS_INDEX, json!(true)).await;
    meta(&site, hidden.id, ROBOTS_FOLLOW, json!("yes")).await;
    site.post("post", "Visible", "visible", 8).await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/hidden/").await;
    let head = head_of(&body);
    // One robots tag: the page's directives, as SEOPress prints them (`nofollow` with `noindex`
    // leaves nothing else).
    assert_eq!(head.matches("name='robots'").count(), 1, "{head}");
    assert!(
        head.contains("<meta name='robots' content='noindex, nofollow' />"),
        "{head}"
    );
    // No directive set: SEOPress's default, index and follow with the snippet and image limits.
    let (_, body) = get(&client, "/visible/").await;
    let head = head_of(&body);
    assert_eq!(head.matches("name='robots'").count(), 1, "{head}");
    assert!(
        head.contains(
            "<meta name='robots' content='index, follow, max-snippet:-1, max-image-preview:large, max-video-preview:-1' />"
        ),
        "{head}"
    );
    assert!(!head.contains("noarchive"), "{head}");
    assert!(!head.contains("nosnippet"), "{head}");
    assert!(!head.contains("noimageindex"), "{head}");
}

#[rocket::async_test]
async fn every_robots_directive_prints_in_seopress_order() {
    let site = Site::new().await;
    let post = site.post("post", "All set", "all-set", 7).await;
    for key in [
        ROBOTS_INDEX,
        ROBOTS_FOLLOW,
        ROBOTS_SNIPPET,
        ROBOTS_IMAGEINDEX,
    ] {
        meta(&site, post.id, key, json!(true)).await;
    }
    // A noarchive saved by an older version is not a directive SEOPress sends.
    meta(&site, post.id, "_seopress_robots_archive", json!(true)).await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/all-set/").await;
    let head = head_of(&body);
    assert_eq!(head.matches("name='robots'").count(), 1, "{head}");
    assert!(
        head.contains(
            "<meta name='robots' content='noindex, nofollow, noimageindex, nosnippet' />"
        ),
        "{head}"
    );
    assert!(!head.contains("noarchive"), "{head}");
}

/// SEO > Titles and metas: the search results' noindex (SEOPress's
/// `seopress_titles_archives_search_title_noindex`), on by default as SEOPress's install sets it.
/// Off, a search result has SEOPress's default robots.
#[rocket::async_test]
async fn search_results_follow_the_noindex_setting() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    let default = "<meta name='robots' content='follow, noindex' />";
    let (_, body) = get(&client, "/?s=rockets").await;
    assert!(head_of(&body).contains(default), "{}", head_of(&body));

    site.option(OPTION, json!({"search_noindex": false})).await;
    let (_, body) = get(&client, "/?s=rockets").await;
    let head = head_of(&body);
    assert!(
        head.contains(
            "<meta name='robots' content='index, follow, max-snippet:-1, max-image-preview:large, max-video-preview:-1' />"
        ),
        "{head}"
    );

    site.option(OPTION, json!({"search_noindex": true})).await;
    let (_, body) = get(&client, "/?s=rockets").await;
    assert!(head_of(&body).contains(default), "{}", head_of(&body));
}

/// SEO > Titles and metas: the X / Twitter card's image size (SEOPress: `default` is `summary`,
/// `large` is `summary_large_image`); `summary` when the option is not set.
#[rocket::async_test]
async fn the_twitter_card_follows_the_image_size_setting() {
    let site = Site::new().await;
    site.post("post", "Plain", "plain", 8).await;
    let client = site.client(Vec::new()).await;
    let card = |body: &str| {
        let head = head_of(body);
        let start = head.find("<meta name=\"twitter:card\"").expect("a card");
        head[start..start + head[start..].find('>').unwrap() + 1].to_owned()
    };
    let (_, body) = get(&client, "/plain/").await;
    assert_eq!(
        card(&body),
        "<meta name=\"twitter:card\" content=\"summary\">"
    );

    site.option(OPTION, json!({"twitter_card_size": "large"}))
        .await;
    let (_, body) = get(&client, "/plain/").await;
    assert_eq!(
        card(&body),
        "<meta name=\"twitter:card\" content=\"summary_large_image\">"
    );

    site.option(OPTION, json!({"twitter_card_size": "default"}))
        .await;
    let (_, body) = get(&client, "/plain/").await;
    assert_eq!(
        card(&body),
        "<meta name=\"twitter:card\" content=\"summary\">"
    );
}

/// SEOPress prints `follow, noindex` on a 404, and none of its social tags.
#[rocket::async_test]
async fn a_not_found_page_prints_follow_and_noindex() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/no-such-page/").await;
    assert_eq!(status, Status::NotFound, "{body}");
    let head = head_of(&body);
    assert_eq!(head.matches("name='robots'").count(), 1, "{head}");
    assert!(
        head.contains("<meta name='robots' content='follow, noindex' />"),
        "{head}"
    );
    assert!(!head.contains("og:image"), "{head}");
    assert!(!head.contains("twitter:card"), "{head}");
}

/// SEOPress's card is `summary` by default whether or not the page has an image.
#[rocket::async_test]
async fn the_twitter_card_is_summary_with_or_without_a_featured_image() {
    let site = Site::new().await;
    site.post("post", "No image", "no-image", 7).await;
    let featured = site.post("post", "Featured", "featured", 8).await;
    let photo = site.image("2026/11/photo.jpg", 1200, 630, "A photo").await;
    meta(&site, featured.id, "_thumbnail_id", json!(photo)).await;
    let client = site.client(Vec::new()).await;

    for slug in ["no-image", "featured"] {
        let (status, body) = get(&client, &format!("/{slug}/")).await;
        assert_eq!(status, Status::Ok, "{slug}\n{body}");
        let head = head_of(&body);
        assert!(
            head.contains("<meta name=\"twitter:card\" content=\"summary\">"),
            "{slug}\n{head}"
        );
        assert!(!head.contains("summary_large_image"), "{slug}\n{head}");
    }
    let (_, body) = get(&client, "/featured/").await;
    let head = head_of(&body);
    assert!(
        head.contains(
            "<meta property=\"og:image\" content=\"https://example.test/mc-content/uploads/2026/11/photo.jpg\">"
        ),
        "{head}"
    );
}

/// SEOPress prints the image's size and alt text when the image is in the media library, and the
/// secure address on https; an image from elsewhere has only its address.
#[rocket::async_test]
async fn the_open_graph_image_prints_its_size_and_alt_when_the_library_has_it() {
    let site = Site::new().await;
    let library = site.post("post", "Library", "library", 7).await;
    let outside = site.post("post", "Outside", "outside", 8).await;
    site.image("2026/11/photo.jpg", 1200, 630, "A photo").await;
    meta(
        &site,
        library.id,
        FB_IMG,
        json!("https://example.test/mc-content/uploads/2026/11/photo.jpg"),
    )
    .await;
    meta(
        &site,
        outside.id,
        FB_IMG,
        json!("https://cdn.example.org/elsewhere.png"),
    )
    .await;
    let client = site.client(Vec::new()).await;

    let (_, body) = get(&client, "/library/").await;
    let head = head_of(&body);
    for tag in [
        "<meta property=\"og:image\" content=\"https://example.test/mc-content/uploads/2026/11/photo.jpg\">",
        "<meta property=\"og:image:secure_url\" content=\"https://example.test/mc-content/uploads/2026/11/photo.jpg\">",
        "<meta property=\"og:image:width\" content=\"1200\">",
        "<meta property=\"og:image:height\" content=\"630\">",
        "<meta property=\"og:image:alt\" content=\"A photo\">",
    ] {
        assert!(head.contains(tag), "{tag}\n{head}");
    }

    let (_, body) = get(&client, "/outside/").await;
    let head = head_of(&body);
    assert!(
        head.contains(
            "<meta property=\"og:image\" content=\"https://cdn.example.org/elsewhere.png\">"
        ),
        "{head}"
    );
    assert!(
        head.contains(
            "<meta property=\"og:image:secure_url\" content=\"https://cdn.example.org/elsewhere.png\">"
        ),
        "{head}"
    );
    assert!(!head.contains("og:image:width"), "{head}");
    assert!(!head.contains("og:image:height"), "{head}");
    assert!(!head.contains("og:image:alt"), "{head}");
}

/// A term's Open Graph title keeps its text as a post's does and is escaped once, on output.
#[rocket::async_test]
async fn a_term_og_title_keeps_its_text_and_is_escaped_once() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    set_term_meta(
        site.db(),
        news.term_id,
        FB_TITLE,
        &json!("Term <OG> & \"T\""),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/category/news/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let head = head_of(&body);
    assert!(
        head.contains(
            "<meta property=\"og:title\" content=\"Term &lt;OG&gt; &amp; &quot;T&quot;\">"
        ),
        "{head}"
    );
}

#[rocket::async_test]
async fn dynamic_tags_expand_in_the_title_and_the_description() {
    let site = Site::new().await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let tag = Term::create(site.db(), &Taxonomy::POST_TAG, NewTerm::new("Space"))
        .await
        .unwrap();
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    post.sync_terms(site.db(), &Taxonomy::POST_TAG, &[tag.term_taxonomy_id])
        .await
        .unwrap();
    meta(&site, post.id, TITLE, json!("%%title%% - %%sitename%%")).await;
    meta(
        &site,
        post.id,
        DESCRIPTION,
        json!("%%title%% %%sep%% %%category%% / %%tag%% / %%excerpt%%"),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    assert_eq!(title_of(head), "Rocket day - Test Site", "{head}");
    assert!(
        head.contains("content=\"Rocket day – News / Space / Body of Rocket day.\">"),
        "{head}"
    );

    // The site template (SEO > Titles and metas) is the default title, with its separator, and
    // the primary category leads `%%category%%`.
    let second = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("Local"))
        .await
        .unwrap();
    let plain = site.post("post", "Plain", "plain", 8).await;
    plain
        .sync_terms(
            site.db(),
            &Taxonomy::CATEGORY,
            &[news.term_taxonomy_id, second.term_taxonomy_id],
        )
        .await
        .unwrap();
    meta(&site, plain.id, PRIMARY_CAT, json!(second.term_id)).await;
    site.option(
        "mc_seo_titles",
        json!({
            "template": "%%title%% %%sep%% %%category%% %%sep%% %%sitename%%",
            "separator": "|",
            "description": "Site: %%sitename%%",
            "og_image": "/img/default.png",
        }),
    )
    .await;
    let (_, body) = get(&client, "/plain/").await;
    let head = head_of(&body);
    assert_eq!(title_of(head), "Plain | Local | Test Site", "{head}");
    assert!(
        head.contains("<meta name=\"description\" content=\"Site: Test Site\">"),
        "{head}"
    );
    // The default Open Graph image is made absolute.
    assert!(
        head.contains(
            "<meta property=\"og:image\" content=\"https://example.test/img/default.png\">"
        ),
        "{head}"
    );
}

#[rocket::async_test]
async fn values_are_escaped_in_every_tag() {
    let site = Site::new().await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    let tricky = "\"Quoted\" <b>bold</b> & 'single'";
    for key in [TITLE, DESCRIPTION, FB_TITLE, TWITTER_TITLE] {
        meta(&site, post.id, key, json!(tricky)).await;
    }
    meta(
        &site,
        post.id,
        CANONICAL,
        json!("https://example.test/a?b=1&c=\"2\"<x>"),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    assert!(!head.contains("<b>"), "{head}");
    assert!(!head.contains("<x>"), "{head}");
    let escaped = "&quot;Quoted&quot; &lt;b&gt;bold&lt;/b&gt; &amp; &#039;single&#039;";
    assert!(title_of(head).contains("&lt;b&gt;bold&lt;/b&gt;"), "{head}");
    for tag in [
        format!("<meta name=\"description\" content=\"{escaped}\">"),
        format!("<meta property=\"og:title\" content=\"{escaped}\">"),
        format!("<meta name=\"twitter:title\" content=\"{escaped}\">"),
        "<link rel=\"canonical\" href=\"https://example.test/a?b=1&amp;c=&quot;2&quot;&lt;x&gt;\">"
            .to_owned(),
    ] {
        assert!(head.contains(&tag), "{tag}\n{head}");
    }
}

/// The second theme: the tags reach the page through `mc_head()` whatever the theme, and the
/// title through the document title; the layouts print neither on their own.
#[rocket::async_test]
async fn both_themes_print_the_tags_through_mc_head() {
    for theme in ["twentytwentysix", "default"] {
        let site = Site::new().await;
        site.option("stylesheet", json!(theme)).await;
        let post = site.post("post", "Rocket day", "rocket-day", 7).await;
        meta(&site, post.id, TITLE, json!("Themed title")).await;
        meta(&site, post.id, DESCRIPTION, json!("Themed description")).await;
        meta(&site, post.id, ROBOTS_INDEX, json!(true)).await;
        let client = site.client(Vec::new()).await;
        let (status, body) = get(&client, "/rocket-day/").await;
        assert_eq!(status, Status::Ok, "{theme}");
        let head = head_of(&body);
        assert_eq!(title_of(head), "Themed title", "{theme}: {head}");
        assert_eq!(head.matches("name=\"description\"").count(), 1, "{theme}");
        assert!(
            head.contains("content=\"Themed description\""),
            "{theme}: {head}"
        );
        assert!(head.contains("noindex"), "{theme}: {head}");
        assert!(head.contains("rel=\"canonical\""), "{theme}: {head}");
        // Printed by `mc_head`, after the robots tag.
        assert!(
            head.find("name='robots'").unwrap() < head.find("name=\"description\"").unwrap(),
            "{theme}: {head}"
        );
    }
}

#[rocket::async_test]
async fn a_term_archive_prints_its_own_values() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    set_term_meta(
        site.db(),
        news.term_id,
        TITLE,
        &json!("%%term_title%% archive"),
    )
    .await
    .unwrap();
    set_term_meta(site.db(), news.term_id, ROBOTS_INDEX, &json!(true))
        .await
        .unwrap();
    set_term_meta(
        site.db(),
        news.term_id,
        DESCRIPTION,
        &json!("All the news."),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/category/news/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let head = head_of(&body);
    assert_eq!(title_of(head), "News archive", "{head}");
    assert!(head.contains("noindex"), "{head}");
    assert!(head.contains("content=\"All the news.\""), "{head}");
    assert!(
        head.contains("<link rel=\"canonical\" href=\"https://example.test/category/news/\">"),
        "{head}"
    );
    assert!(
        head.contains("<meta property=\"og:type\" content=\"object\">"),
        "{head}"
    );
}

/// The admin: the SEO box on the post, page and term screens and the Titles and metas screen,
/// in both themes; a save stores SEOPress's meta keys and the form shows them again.
#[test]
fn the_fields_save_and_reload_in_both_admin_themes() {
    run("seo_meta", |client, db| async move {
        let (_, email) = user(&db, "seometa", "administrator").await;
        sign_in(&client, &email).await;
        for (name, value) in [
            ("permalink_structure", json!("/%postname%/")),
            ("blogname", json!("Meta Site")),
            ("home", json!("https://example.test")),
        ] {
            mission_control_core::content::set_option(&db, name, &value)
                .await
                .unwrap();
        }
        let fields = [
            "title",
            "description",
            "canonical",
            "noindex",
            "nofollow",
            "nosnippet",
            "noimageindex",
            "og_title",
            "og_description",
            "og_image_id",
            "og_image",
            "twitter_title",
            "twitter_description",
            "twitter_image",
        ];
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            for screen in ["post", "page"] {
                let (status, html) = admin_get(&client, &format!("/mc-admin/{screen}/new")).await;
                assert_eq!(status, Status::Ok, "{theme} {screen}: {html}");
                assert!(html.contains(">SEO settings</h2>"), "{theme} {screen}");
                for name in fields {
                    assert!(
                        html.contains(&format!("data-ignite-field=\"field_mc_seo_{name}\"")),
                        "{theme} {screen}: {name}"
                    );
                }
                // The primary category is the post's.
                assert_eq!(
                    html.contains("data-ignite-field=\"field_mc_seo_primary_cat\""),
                    screen == "post",
                    "{theme} {screen}: primary category"
                );
            }
            let (status, html) = admin_get(&client, "/mc-admin/seo-titles/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("Titles and metas"), "{theme}");
            for name in ["template", "separator", "description", "og_image"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            // The defaults show until the screen is saved.
            assert!(html.contains("%%title%% %%sep%% %%sitename%%"), "{theme}");
        }

        // A save stores the values under SEOPress's keys, and the front end prints them.
        let id = new_post(
            &client,
            "post",
            &[
                ("title", "Meta post"),
                ("slug", "meta-post"),
                ("status", "publish"),
                ("field_mc_seo_title", "Saved <SEO> title"),
                ("field_mc_seo_description", "Saved description"),
                ("field_mc_seo_canonical", "https://example.test/canon/"),
                ("field_mc_seo_noindex", "1"),
                ("field_mc_seo_og_title", "Saved <b>OG</b> title"),
                ("field_mc_seo_og_image", "https://example.test/og.png"),
                ("field_mc_seo_twitter_description", "Saved tweet"),
            ],
        )
        .await;
        let stored = |key: &'static str| {
            let db = &db;
            async move { get_post_meta(db, id, key).await.unwrap() }
        };
        assert_eq!(stored(TITLE).await, Some(json!("Saved <SEO> title")));
        assert_eq!(stored(DESCRIPTION).await, Some(json!("Saved description")));
        assert_eq!(
            stored(CANONICAL).await,
            Some(json!("https://example.test/canon/"))
        );
        assert_eq!(stored(ROBOTS_INDEX).await, Some(json!(true)));
        assert_eq!(stored(FB_TITLE).await, Some(json!("Saved OG title")));
        let (status, front) = admin_get(&client, "/meta-post/").await;
        assert_eq!(status, Status::Ok, "{front}");
        let head = head_of(&front);
        assert_eq!(title_of(head), "Saved &lt;SEO&gt; title", "{head}");
        assert!(head.contains("noindex"), "{head}");
        assert!(head.contains("content=\"Saved OG title\""), "{head}");
        assert!(head.contains("content=\"Saved tweet\""), "{head}");

        // The edit form shows the saved values, in both themes.
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, edit) = admin_get(&client, &format!("/mc-admin/post/{id}/edit")).await;
            assert_eq!(status, Status::Ok, "{theme}");
            for value in [
                "Saved &lt;SEO&gt; title",
                "Saved description",
                "https://example.test/canon/",
                "Saved OG title",
                "https://example.test/og.png",
                "Saved tweet",
            ] {
                assert!(edit.contains(value), "{theme}: {value}");
            }
        }

        // The term screen has the fields, and a save keeps them.
        let term = Term::create(&db, &Taxonomy::CATEGORY, NewTerm::new("Meta cat"))
            .await
            .unwrap();
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(
                &client,
                &format!("/mc-admin/category/{}/edit", term.term_id),
            )
            .await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in fields.iter().filter(|n| **n != "og_image_id") {
                assert!(
                    html.contains(&format!("data-ignite-field=\"field_mc_seo_{name}\"")),
                    "{theme}: term {name}"
                );
            }
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            &format!("/mc-admin/category/{}", term.term_id),
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("name", "Meta cat"),
                ("slug", "meta-cat"),
                ("field_mc_seo_title", "Term SEO title"),
                ("field_mc_seo_description", "Term description"),
                ("field_mc_seo_nofollow", "1"),
            ],
        )
        .await;
        assert!(
            matches!(response.status(), Status::SeeOther | Status::Ok),
            "{:?}",
            response.status()
        );
        let term_meta = |key: &'static str| {
            let db = &db;
            async move { get_term_meta(db, term.term_id, key).await.unwrap() }
        };
        assert_eq!(term_meta(TITLE).await, Some(json!("Term SEO title")));
        assert_eq!(
            term_meta(DESCRIPTION).await,
            Some(json!("Term description"))
        );
        assert_eq!(term_meta(ROBOTS_FOLLOW).await, Some(json!(true)));
        assert_eq!(term_meta(ROBOTS_INDEX).await, None);
        let (_, html) = admin_get(
            &client,
            &format!("/mc-admin/category/{}/edit", term.term_id),
        )
        .await;
        assert!(html.contains("Term SEO title"), "{html}");
        let (status, front) = admin_get(&client, "/category/meta-cat/").await;
        assert_eq!(status, Status::Ok, "{front}");
        assert_eq!(title_of(head_of(&front)), "Term SEO title");
        assert!(head_of(&front).contains("nofollow"));

        // Titles and metas: the site defaults are options, and the pages use them.
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/seo-titles/1",
                &[
                    ("_token", &csrf),
                    ("_method", "PUT"),
                    ("template", "%%title%% %%sep%% %%sitename%%"),
                    ("separator", if theme == "ignite" { "|" } else { "~" }),
                    ("description", "Default description"),
                    ("og_image", "https://example.test/default.png"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");
            let saved = get_option(&db, "mc_seo_titles").await.unwrap().unwrap();
            assert_eq!(
                saved["separator"],
                if theme == "ignite" { "|" } else { "~" }
            );
            assert_eq!(saved["description"], "Default description");
            let (_, html) = admin_get(&client, "/mc-admin/seo-titles/1/edit").await;
            assert!(html.contains("Default description"), "{theme}");
            assert!(html.contains("https://example.test/default.png"), "{theme}");
        }
        new_post(
            &client,
            "post",
            &[
                ("title", "Other post"),
                ("slug", "other-post"),
                ("status", "publish"),
            ],
        )
        .await;
        let (status, other) = admin_get(&client, "/other-post/").await;
        assert_eq!(status, Status::Ok, "{other}");
        let head = head_of(&other);
        assert_eq!(title_of(head), "Other post ~ Meta Site", "{head}");
        assert!(head.contains("content=\"Default description\""), "{head}");
        assert!(
            head.contains(
                "<meta property=\"og:image\" content=\"https://example.test/default.png\">"
            ),
            "{head}"
        );
    });
}
