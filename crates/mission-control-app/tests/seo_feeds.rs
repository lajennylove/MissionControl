//! Feed link tags and custom RSS options (SEOPress PRO feature 20, task MC-T17b): the Atom and RDF
//! feeds are served like the RSS 2.0 feed (RSS 0.92 is a 301 to it, as in WordPress), with their own content types and the same
//! items; `mc_head` prints the `<link rel="alternate">` tags; the number of items and the text or
//! excerpt in each follow the feed options, which SEO > RSS feeds edits in both admin themes.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sidebar, sign_in, token, user};
use mission_control_core::content::{NewTerm, Taxonomy, Term, set_option};
use mission_control_core::seo::feeds::{self, OPTION};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use seo_support::{Site, get, head_of};
use serde_json::json;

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

/// The text between `open` and `close`, for each occurrence in `xml`.
fn between<'a>(xml: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find(open) {
        let after = &rest[at + open.len()..];
        let Some(end) = after.find(close) else { break };
        out.push(&after[..end]);
        rest = &after[end..];
    }
    out
}

/// The permalinks of the items of each format, in order.
fn rss2_links(xml: &str) -> Vec<String> {
    between(xml, "<item>", "</item>")
        .iter()
        .map(|item| between(item, "<link>", "</link>")[0].to_owned())
        .collect()
}

fn atom_links(xml: &str) -> Vec<String> {
    between(xml, "<entry>", "</entry>")
        .iter()
        .map(|entry| {
            between(
                entry,
                "<link rel=\"alternate\" type=\"text/html\" href=\"",
                "\"",
            )[0]
            .to_owned()
        })
        .collect()
}

fn rdf_links(xml: &str) -> Vec<String> {
    between(xml, "<item rdf:about=\"", "\"")
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

async fn site_with_posts() -> Site {
    let site = Site::new().await;
    for (i, slug) in ["one", "two", "three"].iter().enumerate() {
        site.post(
            "post",
            &format!("Post {slug} & co"),
            slug,
            1 + u32::try_from(i).unwrap(),
        )
        .await;
    }
    site
}

#[rocket::async_test]
async fn atom_rdf_and_rss_092_have_the_items_of_the_rss2_feed() {
    let site = site_with_posts().await;
    let client = site.client(Vec::new()).await;

    let (status, kind, rss2) = fetch(&client, "/feed/").await;
    assert_eq!(status, Status::Ok);
    assert_eq!(kind, "application/rss+xml; charset=UTF-8");
    let expected = rss2_links(&rss2);
    assert_eq!(expected.len(), 3, "{rss2}");
    assert_eq!(expected[0], "https://example.test/three/", "newest first");

    let (status, kind, atom) = fetch(&client, "/feed/atom/").await;
    assert_eq!(status, Status::Ok, "{atom}");
    assert_eq!(kind, "application/atom+xml; charset=UTF-8");
    assert!(
        atom.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
        "{atom}"
    );
    assert!(atom.contains("<feed\n\txmlns=\"http://www.w3.org/2005/Atom\""));
    assert!(
        atom.contains("<title type=\"text\">Test Site</title>"),
        "{atom}"
    );
    assert!(atom.contains("<subtitle type=\"text\">Just a test</subtitle>"));
    assert!(atom.contains("<id>https://example.test/feed/atom/</id>"));
    assert!(atom.contains(
        "rel=\"self\" type=\"application/atom+xml\" href=\"https://example.test/feed/atom/\""
    ));
    assert_eq!(atom_links(&atom), expected);
    assert!(
        atom.contains("<title type=\"html\"><![CDATA[Post three &amp; co]]></title>")
            || atom.contains("Post three"),
        "{atom}"
    );
    assert!(
        atom.contains("<published>2026-03-03T08:05:09Z</published>"),
        "{atom}"
    );
    assert!(atom.contains("<content type=\"html\" xml:base=\"https://example.test/three/\">"));

    let (status, kind, rdf) = fetch(&client, "/feed/rdf/").await;
    assert_eq!(status, Status::Ok, "{rdf}");
    assert_eq!(kind, "application/rdf+xml; charset=UTF-8");
    assert!(rdf.contains("<rdf:RDF"));
    assert!(
        rdf.contains("<channel rdf:about=\"https://example.test\">"),
        "{rdf}"
    );
    assert_eq!(rdf_links(&rdf), expected);
    assert!(rdf.contains("<rdf:li rdf:resource=\"https://example.test/one/\"/>"));
    assert!(rdf.contains("<dc:date>2026-03-03T08:05:09Z</dc:date>"));

    // WordPress does not serve RSS 0.92: `/feed/rss/` and `?feed=rss` are a 301 to `/feed/`.
    for uri in ["/feed/rss/", "/?feed=rss", "/feed/rss"] {
        let response = client.get(uri).dispatch().await;
        assert_eq!(response.status(), Status::MovedPermanently, "{uri}");
        assert_eq!(
            response.headers().get_one("Location"),
            Some("https://example.test/feed/"),
            "{uri}"
        );
    }
    // Under a post, with another query variable kept; RSS 2.0 (`rss2`) is still served.
    let response = client.get("/one/feed/rss/?x=1").dispatch().await;
    assert_eq!(response.status(), Status::MovedPermanently);
    assert_eq!(
        response.headers().get_one("Location"),
        Some("https://example.test/one/feed/?x=1")
    );
    let response = client.get("/?feed=rss&x=1").dispatch().await;
    assert_eq!(
        response.headers().get_one("Location"),
        Some("https://example.test/feed/?x=1")
    );
    let (status, _, body) = fetch(&client, "/feed/rss2/").await;
    assert_eq!(status, Status::Ok);
    assert!(body.contains("<rss version=\"2.0\""), "{body}");

    // The same by query string.
    for (uri, marker) in [
        ("/?feed=atom", "<feed"),
        ("/?feed=rdf", "<rdf:RDF"),
        ("/feed/feed/", "<rss version=\"2.0\""),
    ] {
        let (status, _, body) = fetch(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}");
        assert!(body.contains(marker), "{uri}: {body}");
    }
    // A feed that does not exist, and the comments feeds WordPress has (RSS 2.0 and Atom).
    assert_eq!(fetch(&client, "/?feed=nothing").await.0, Status::NotFound);
    let (status, kind, comments) = fetch(&client, "/comments/feed/atom/").await;
    assert_eq!(status, Status::Ok, "{comments}");
    assert_eq!(kind, "application/atom+xml; charset=UTF-8");
    assert!(!comments.contains("<entry>"));
    assert!(
        comments.contains("<title type=\"text\">Comments for Test Site</title>"),
        "{comments}"
    );
    assert_eq!(
        fetch(&client, "/comments/feed/rdf/").await.0,
        Status::NotFound
    );
}

#[rocket::async_test]
async fn archives_have_their_feeds_in_every_format() {
    let site = site_with_posts().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let post = mission_control_core::content::Post::of_type("post")
        .where_eq("slug", "two")
        .get(site.db())
        .await
        .unwrap()
        .remove(0);
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, _, atom) = fetch(&client, "/category/news/feed/atom/").await;
    assert_eq!(status, Status::Ok, "{atom}");
    assert_eq!(
        atom_links(&atom),
        vec!["https://example.test/two/".to_owned()],
        "{atom}"
    );
    assert!(
        atom.contains("<category scheme=\"https://example.test\" term=\"News\" />"),
        "{atom}"
    );
    let (_, _, rdf) = fetch(&client, "/category/news/feed/rdf/").await;
    assert_eq!(
        rdf_links(&rdf),
        vec!["https://example.test/two/".to_owned()]
    );
    assert!(
        rdf.contains("<dc:subject><![CDATA[News]]></dc:subject>"),
        "{rdf}"
    );
}

#[rocket::async_test]
async fn the_feed_options_set_the_items_and_their_text() {
    let site = site_with_posts().await;
    let client = site.client(Vec::new()).await;
    site.option("posts_per_rss", json!(2)).await;
    for (uri, tag) in [
        ("/feed/", "<item>"),
        ("/feed/atom/", "<entry>"),
        ("/feed/rdf/", "<item rdf:about"),
    ] {
        let (_, _, body) = fetch(&client, uri).await;
        assert_eq!(body.matches(tag).count(), 2, "{uri}: {body}");
    }
    // Full text by default; the excerpt only when the site asks for it.
    for (uri, text) in [
        ("/feed/", "<content:encoded>"),
        ("/feed/atom/", "<content type=\"html\""),
        ("/feed/rdf/", "<content:encoded>"),
    ] {
        assert!(fetch(&client, uri).await.2.contains(text), "{uri}");
    }
    site.option("rss_use_excerpt", json!(1)).await;
    for (uri, text) in [
        ("/feed/", "content:encoded"),
        ("/feed/atom/", "<content "),
        ("/feed/rdf/", "content:encoded"),
    ] {
        let body = fetch(&client, uri).await.2;
        assert!(!body.contains(text), "{uri}: {body}");
        assert!(
            body.contains("Body of Post"),
            "{uri}: the excerpt stays: {body}"
        );
    }
}

#[rocket::async_test]
async fn mc_head_prints_the_feed_link_tags() {
    let site = site_with_posts().await;
    let client = site.client(Vec::new()).await;
    for uri in ["/", "/one/"] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::Ok);
        let head = head_of(&body);
        for tag in [
            "<link rel=\"alternate\" type=\"application/rss+xml\" title=\"Test Site &raquo; Feed\" href=\"https://example.test/feed/\" />",
            "<link rel=\"alternate\" type=\"application/rss+xml\" title=\"Test Site &raquo; Comments Feed\" href=\"https://example.test/comments/feed/\" />",
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Test Site &raquo; Atom Feed\" href=\"https://example.test/feed/atom/\" />",
            "<link rel=\"alternate\" type=\"application/rdf+xml\" title=\"Test Site &raquo; RDF Feed\" href=\"https://example.test/feed/rdf/\" />",
        ] {
            assert!(head.contains(tag), "{uri}: {tag} in {head}");
        }
    }
    // Plain permalinks.
    site.option("permalink_structure", json!("")).await;
    let (_, body) = get(&client, "/").await;
    assert!(
        head_of(&body).contains("href=\"https://example.test/?feed=atom\" />"),
        "{}",
        head_of(&body)
    );
    // Off, they are gone.
    set_option(site.db(), OPTION, &json!({"links": false}))
        .await
        .unwrap();
    let (_, body) = get(&client, "/").await;
    assert!(
        !head_of(&body).contains("rel=\"alternate\""),
        "{}",
        head_of(&body)
    );
}

#[test]
fn the_screen_edits_the_feed_options_in_both_themes() {
    run("seo_feeds", |client, db| async move {
        let (_, admin) = user(&db, "seofeeds", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-feeds/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("RSS feeds"), "{theme}");
            for name in ["posts_per_rss", "rss_use_excerpt", "links"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            assert!(
                sidebar(&html).contains("/mc-admin/seo-feeds"),
                "{theme}: sidebar"
            );
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-feeds/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("posts_per_rss", "25"),
                ("rss_use_excerpt", "1"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        // The same options as Settings > Reading, and the tags are off (the box was not ticked).
        let reading = |name: &'static str| {
            let db = &db;
            async move {
                mission_control_core::content::get_option(db, name)
                    .await
                    .unwrap()
                    .unwrap()
            }
        };
        assert_eq!(reading("posts_per_rss").await, json!(25));
        assert_eq!(reading("rss_use_excerpt").await, json!(1));
        assert_eq!(
            reading(OPTION).await,
            json!({"links": false, "before": "", "after": ""})
        );
        let (_, html) = admin_get(&client, "/mc-admin/options-reading/1/edit").await;
        assert!(html.contains("value=\"25\""), "{html}");
        // A number that is not one is refused.
        let response = post(
            &client,
            "/mc-admin/seo-feeds/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("posts_per_rss", "0"),
                ("links", "1"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
        assert_eq!(reading("posts_per_rss").await, json!(25));
    });
}

#[rocket::async_test]
async fn the_text_before_and_after_each_item_is_in_every_format() {
    let site = site_with_posts().await;
    feeds::Settings {
        links: true,
        before: "<p>Read on the site.</p>".to_owned(),
        after: "<p>Thanks for reading.</p>".to_owned(),
    }
    .save(site.db())
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    for (uri, item) in [
        ("/feed/", "<item>"),
        ("/feed/atom/", "<entry>"),
        ("/feed/rdf/", "<item rdf:about="),
    ] {
        let (status, _, xml) = fetch(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}");
        let close = if item == "<entry>" {
            "</entry>"
        } else {
            "</item>"
        };
        let items = between(&xml, item, close);
        assert_eq!(items.len(), 3, "{uri}: {xml}");
        for body in items {
            assert!(body.contains("<p>Read on the site.</p>"), "{uri}: {body}");
            assert!(body.contains("<p>Thanks for reading.</p>"), "{uri}: {body}");
        }
    }
}
