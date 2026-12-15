//! The term redirects MC-T16c left (task MC-T17b): `?genre=fiction` and
//! `?taxonomy=genre&term=fiction` answer a 301 to the term's pretty link, as WordPress's
//! `redirect_canonical` does for `is_tax()` (`wp-includes/canonical.php`, lines 336-392), keeping
//! the other query variables.

mod seo_support;

use mission_control_core::content::{NewTerm, Taxonomy, Term};
use mission_control_core::types::code::{PostType, Taxonomy as CodeTaxonomy};
use mission_control_core::types::{Definition, Rewrite, RewriteRules};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use seo_support::Site;
use serde_json::json;

fn definitions() -> Vec<Definition> {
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

async fn visit(client: &Client, uri: &str) -> (Status, Option<String>) {
    let response = client.get(uri.to_owned()).dispatch().await;
    (
        response.status(),
        response.headers().get_one("Location").map(str::to_owned),
    )
}

async fn site() -> Site {
    let site = Site::new().await;
    let book = site.post("book", "Dune", "dune", 1).await;
    let genre = Taxonomy::new("genre", true, vec!["book".to_owned()]);
    let fiction = Term::create(site.db(), &genre, NewTerm::new("Fiction"))
        .await
        .unwrap();
    let opera = Term::create(
        site.db(),
        &genre,
        NewTerm {
            parent_id: Some(fiction.term_id),
            ..NewTerm::new("Space Opera")
        },
    )
    .await
    .unwrap();
    book.sync_terms(
        site.db(),
        &genre,
        &[fiction.term_taxonomy_id, opera.term_taxonomy_id],
    )
    .await
    .unwrap();
    let mood = Taxonomy::new("mood", false, vec!["book".to_owned()]);
    let calm = Term::create(site.db(), &mood, NewTerm::new("Calm"))
        .await
        .unwrap();
    book.sync_terms(site.db(), &mood, &[calm.term_taxonomy_id])
        .await
        .unwrap();
    site
}

#[rocket::async_test]
async fn a_taxonomy_query_variable_redirects_to_the_pretty_term_url() {
    let site = site().await;
    let client = site.client(definitions()).await;
    let (status, to) = visit(&client, "/?genre=fiction").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/genre/fiction/"));
    // The pretty URL is the page.
    assert_eq!(visit(&client, "/genre/fiction/").await.0, Status::Ok);
}

#[rocket::async_test]
async fn taxonomy_and_term_redirect_the_same_way_and_other_variables_stay() {
    let site = site().await;
    let client = site.client(definitions()).await;
    let (status, to) = visit(&client, "/?taxonomy=genre&term=fiction").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/genre/fiction/"));
    let (status, to) = visit(&client, "/?genre=fiction&utm_source=news").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(
        to.as_deref(),
        Some("https://example.test/genre/fiction/?utm_source=news")
    );
    // A child term goes to its own link (the taxonomy's rewrite is not hierarchical, so its
    // parent is not in the path, as WordPress's `register_taxonomy` default), and a taxonomy with
    // its own base to that base.
    let (_, to) = visit(&client, "/?genre=space-opera").await;
    assert_eq!(
        to.as_deref(),
        Some("https://example.test/genre/space-opera/")
    );
    let (status, to) = visit(&client, "/?mood=calm").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/feeling/calm/"));
    let (status, to) = visit(&client, "/?taxonomy=mood&term=calm").await;
    assert_eq!(
        (status, to.as_deref()),
        (
            Status::MovedPermanently,
            Some("https://example.test/feeling/calm/")
        )
    );
}

#[rocket::async_test]
async fn an_unknown_term_is_not_redirected_and_plain_links_stay_put() {
    let site = site().await;
    let client = site.client(definitions()).await;
    assert_eq!(visit(&client, "/?genre=nothing").await.0, Status::NotFound);
    assert_eq!(
        visit(&client, "/?taxonomy=genre&term=nothing").await.0,
        Status::NotFound
    );
    // With plain permalinks `?genre=fiction` is the term's link, as WordPress's.
    site.option("permalink_structure", json!("")).await;
    let (status, to) = visit(&client, "/?genre=fiction").await;
    assert_eq!(status, Status::Ok, "{to:?}");
}
