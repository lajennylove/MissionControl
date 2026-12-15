//! The SEO fields a term's form saves: a term's Open Graph title keeps the text it was typed
//! with, as a post's does, and the front end escapes it once when it prints it (MC-T46).

use mission_control_core::content::{NewTerm, Taxonomy, Term, get_term_meta};
use mission_control_core::migrations::migrator;
use mission_control_core::seo::meta::FB_TITLE;
use mission_control_core::seo::terms;
use mission_control_testing::{create_users_table, database};
use serde_json::{Map, Value, json};

/// SEOPress saves an Open Graph title with `sanitize_text_field`: the tags and their content go,
/// quotes and character references stay, a `%` that is not an octet stays.
#[tokio::test]
async fn a_term_og_title_is_cleaned_as_seopress_cleans_it() {
    let test = database().await;
    let db = test.db();
    create_users_table(db).await;
    migrator().unwrap().run(db).await.unwrap();
    let news = Term::create(db, &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let row: Map<String, Value> = [
        ("field_mc_seo_title".to_owned(), json!("")),
        (
            "field_mc_seo_og_title".to_owned(),
            json!("Term <OG> & \"T\" &amp; 100%  <b>bold</b>"),
        ),
    ]
    .into_iter()
    .collect();
    terms::save(db, news.term_id, &row).await.unwrap();
    let stored = get_term_meta(db, news.term_id, FB_TITLE).await.unwrap();
    assert_eq!(stored, Some(json!("Term & \"T\" &amp; 100% bold")));
}
