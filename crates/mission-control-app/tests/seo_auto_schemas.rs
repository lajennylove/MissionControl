//! Automatic schemas (SEOPress PRO feature 10, task MC-T17a): rules with and-groups inside an
//! or-list give a schema to every post or term they match and to no other; the rules are edited on
//! the SEO > Automatic schemas screen, in both admin themes, for administrators only.

mod admin_support;
mod seo_support;

use admin_support::{
    choose_theme, get as admin_get, new_post, post, run, sidebar, sign_in, token, user,
};
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_option, set_option, set_post_meta,
};
use mission_control_core::seo::auto::RULES_OPTION;
use mission_control_core::types::code::PostType;
use rocket::http::Status;
use seo_support::{Site, get, head_of, json_ld};
use serde_json::{Value, json};

fn custom(name: &str) -> Value {
    json!({"type": "custom", "data": {"json": format!("{{\"@type\":\"Thing\",\"name\":\"{name}\"}}")}})
}

fn names(html: &str) -> Vec<String> {
    json_ld(head_of(html))
        .iter()
        .map(|s| s["name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[rocket::async_test]
async fn a_rule_with_and_and_or_conditions_gives_its_schema_to_the_matching_posts_only() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let sport = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("Sport"))
        .await
        .unwrap();
    let in_news = site.post("post", "In news", "in-news", 1).await;
    in_news
        .sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    let in_sport = site.post("post", "In sport", "in-sport", 2).await;
    in_sport
        .sync_terms(site.db(), &Taxonomy::CATEGORY, &[sport.term_taxonomy_id])
        .await
        .unwrap();
    site.post("page", "About", "about", 3).await;
    site.post("book", "A book", "a-book", 4).await;
    // (post type is post AND category is news) OR (post type is page); and a second rule that is
    // off, one with an empty group, and one for a post by its id.
    set_option(
        site.db(),
        RULES_OPTION,
        &json!([
            {"title": "News posts and pages",
             "conditions": [
                {"rules": [
                    {"param": "post_type", "operator": "is", "value": "post"},
                    {"param": "term", "operator": "is", "value": "category:news"},
                ]},
                {"rules": [{"param": "post_type", "operator": "is", "value": "page"}]},
             ],
             "schemas": [custom("rule-one")]},
            {"title": "Off", "disabled": true,
             "conditions": [{"rules": [{"param": "post_type", "operator": "is", "value": "post"}]}],
             "schemas": [custom("off")]},
            {"title": "Empty", "conditions": [{"rules": []}], "schemas": [custom("empty")]},
            {"title": "Everything but pages", "conditions": [
                {"rules": [{"param": "post_type", "operator": "is_not", "value": "page"}]}],
             "schemas": [custom("not-pages")]},
        ]),
    )
    .await
    .unwrap();
    let client = site
        .client(vec![
            PostType::new("book").public(true).build().unwrap().into(),
        ])
        .await;

    let get_names = async |uri: &str| {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}");
        names(&body)
    };
    assert_eq!(get_names("/in-news/").await, ["rule-one", "not-pages"]);
    assert_eq!(get_names("/in-sport/").await, ["not-pages"]);
    assert_eq!(get_names("/about/").await, ["rule-one"]);
    assert_eq!(get_names("/book/a-book/").await, ["not-pages"]);
    // A manual schema of the same type replaces the automatic one; a custom block does not.
    set_post_meta(
        site.db(),
        in_sport.id,
        "mc_seo_schemas",
        &json!([custom("manual")]),
    )
    .await
    .unwrap();
    assert_eq!(get_names("/in-sport/").await, ["manual", "not-pages"]);
}

#[rocket::async_test]
async fn a_rule_can_give_a_schema_to_the_terms_of_a_taxonomy() {
    let site = Site::new().await;
    Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    Term::create(site.db(), &Taxonomy::POST_TAG, NewTerm::new("rockets"))
        .await
        .unwrap();
    site.post("post", "One", "one", 1).await;
    set_option(
        site.db(),
        RULES_OPTION,
        &json!([{"title": "Categories",
            "conditions": [{"rules": [{"param": "taxonomy", "operator": "is", "value": "category"}]}],
            "schemas": [custom("category-archive")]}]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    assert_eq!(
        names(&get(&client, "/category/news/").await.1),
        ["category-archive"]
    );
    assert!(names(&get(&client, "/tag/rockets/").await.1).is_empty());
    // The post has no category of its own besides the default one, which is a category too.
    let _ = get(&client, "/one/").await;
}

/// The screen, in both admin themes; a save; the refusals.
#[test]
fn the_automatic_schemas_screen_in_the_admin() {
    run("seo_auto_schemas", |client, db| async move {
        let (_, admin) = user(&db, "seoadmin2", "administrator").await;
        let (_, editor) = user(&db, "seoeditor2", "editor").await;
        sign_in(&client, &admin).await;
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();

        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            // The list address opens the record's edit form.
            let response = client.get("/mc-admin/seo-schemas").dispatch().await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");
            let (status, html) = admin_get(&client, "/mc-admin/seo-schemas/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("Automatic schemas"), "{theme}");
            assert!(!html.contains("Edit Automatic schemas #1"), "{theme}");
            assert!(
                html.contains("data-ignite-field=\"rules\"")
                    && html.contains("data-ignite-structure=\"repeater\""),
                "{theme}"
            );
            // The SEO entry is in the sidebar with the screen under it.
            let bar = sidebar(&html);
            assert!(bar.contains("SEO"), "{theme}: the SEO entry");
            assert!(
                bar.contains("/mc-admin/seo-schemas"),
                "{theme}: the screen's link"
            );
        }

        // A save stores the rules; the front end uses them.
        new_post(
            &client,
            "page",
            &[
                ("title", "Rule page"),
                ("slug", "rule-page"),
                ("status", "publish"),
            ],
        )
        .await;
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-schemas/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("rules[0][_ignite_row]", "1"),
                ("rules[0][title]", "Pages"),
                ("rules[0][conditions][0][_ignite_row]", "1"),
                ("rules[0][conditions][0][rules][0][_ignite_row]", "1"),
                ("rules[0][conditions][0][rules][0][param]", "post_type"),
                ("rules[0][conditions][0][rules][0][operator]", "is"),
                ("rules[0][conditions][0][rules][0][value]", "page"),
                ("rules[0][schemas][0][_ignite_row]", "1"),
                ("rules[0][schemas][0][type]", "faq"),
                ("rules[0][schemas][0][data][questions][0][_ignite_row]", "1"),
                (
                    "rules[0][schemas][0][data][questions][0][question]",
                    "Auto Q",
                ),
                ("rules[0][schemas][0][data][questions][0][answer]", "Auto A"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let stored = get_option(&db, RULES_OPTION).await.unwrap().unwrap();
        assert_eq!(stored[0]["title"], "Pages");
        assert_eq!(stored[0]["conditions"][0]["rules"][0]["value"], "page");
        assert_eq!(stored[0]["schemas"][0]["type"], "faq");
        let (status, front) = admin_get(&client, "/rule-page/").await;
        assert_eq!(status, Status::Ok);
        let found = json_ld(head_of(&front));
        assert_eq!(found.len(), 1, "{}", head_of(&front));
        assert_eq!(found[0]["mainEntity"][0]["name"], "Auto Q");

        // New is no page; an editor has no `manage_options`, so is refused.
        let (status, _) = admin_get(&client, "/mc-admin/seo-schemas/new").await;
        assert!(
            matches!(status, Status::Forbidden | Status::NotFound),
            "{status}"
        );
        sign_out_and_in(&client, &editor).await;
        let (status, _) = admin_get(&client, "/mc-admin/seo-schemas/1/edit").await;
        assert_eq!(status, Status::Forbidden);
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-schemas/1",
            &[("_token", &csrf), ("_method", "PUT"), ("rules", "[]")],
        )
        .await;
        assert_eq!(response.status(), Status::Forbidden);
        let stored = get_option(&db, RULES_OPTION).await.unwrap().unwrap();
        assert_eq!(stored.as_array().unwrap().len(), 1, "nothing changed");
    });
}

async fn sign_out_and_in(client: &rocket::local::asynchronous::Client, email: &str) {
    admin_support::sign_out(client).await;
    sign_in(client, email).await;
}
