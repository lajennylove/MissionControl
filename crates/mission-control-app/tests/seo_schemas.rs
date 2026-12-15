//! The Schema.org / JSON-LD editor (SEOPress PRO feature 9, task MC-T17a): a post's or term's
//! schemas are printed as JSON-LD in the page head, valid JSON, with the page's own values for
//! what the schema leaves empty; the post and term screens have the editor and its live
//! preview in both admin themes; a save stores the schemas in meta; the preview answers the
//! JSON-LD of the form's schemas.
//!
//! The front tests run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when
//! it is unset; so does the admin flow, on a database of its own (see `admin_support`).

mod admin_support;
mod seo_support;

use admin_support::{
    choose_theme, form as form_of, get as admin_get, new_post, post, run, sign_in, token, user,
};
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_post_meta, get_term_meta, set_option, set_post_meta, set_term_meta,
};
use mission_control_core::seo::{SCHEMAS_META, schema_fields, schema_types};
use mission_control_core::types::{FieldGroupDef, Origin, Registry, get_field};
use rocket::http::Status;
use seo_support::{Site, get, head_of, json_ld};
use serde_json::{Value, json};

#[rocket::async_test]
async fn a_post_with_a_schema_prints_valid_json_ld_in_the_head() {
    let site = Site::new().await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    set_post_meta(
        site.db(),
        post.id,
        SCHEMAS_META,
        &json!([
            {"type": "article", "data": {"article_type": "BlogPosting", "publisher": "Test Co"}},
            {"type": "faq", "data": {"questions": [
                {"question": "Why %%sitetitle%%?", "answer": "Because."}
            ]}},
        ]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let head = head_of(&body);
    let schemas = json_ld(head);
    assert_eq!(schemas.len(), 2, "{head}");

    let article = &schemas[0];
    assert_eq!(article["@context"], "https://schema.org");
    assert_eq!(article["@type"], "BlogPosting");
    // What the schema leaves empty is the post's own.
    assert_eq!(article["headline"], "Rocket day");
    assert_eq!(article["author"]["name"], "seoadmin");
    assert_eq!(article["publisher"]["name"], "Test Co");
    assert_eq!(
        article["mainEntityOfPage"]["@id"],
        "https://example.test/rocket-day/"
    );
    assert!(
        article["datePublished"]
            .as_str()
            .unwrap()
            .starts_with("2026-03-07T08:05:09"),
        "{article}"
    );
    assert_eq!(article["@id"], "https://example.test/rocket-day/#article");

    let faq = &schemas[1];
    assert_eq!(faq["@type"], "FAQPage");
    assert_eq!(faq["mainEntity"][0]["name"], "Why Test Site?");
    assert_eq!(faq["mainEntity"][0]["acceptedAnswer"]["text"], "Because.");
}

/// The second theme: the schema reaches the page through `mc_head()` whatever the theme, since
/// the `default` theme's layout prints `{!! $head !!}` (the theme contract). Nothing in the
/// theme itself prints JSON-LD.
#[rocket::async_test]
async fn the_schema_is_printed_through_mc_head_with_the_default_theme_active() {
    let site = Site::new().await;
    site.option("stylesheet", json!("default")).await;
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    set_post_meta(
        site.db(),
        post.id,
        SCHEMAS_META,
        &json!([{"type": "article", "data": {"article_type": "BlogPosting"}}]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    // The default theme is the one rendering: Twenty Twenty-Six's wrapper and global styles
    // are not there, and its skip link (`id="primary"` target) is.
    assert!(!body.contains("wp-site-blocks"), "{body}");
    assert!(!body.contains("global-styles-inline-css"), "{body}");
    assert!(
        body.contains("<a class=\"skip-link\" href=\"#primary\">"),
        "{body}"
    );
    let head = head_of(&body);
    let schemas = json_ld(head);
    assert_eq!(schemas.len(), 1, "{head}");
    assert_eq!(schemas[0]["@type"], "BlogPosting");
    assert_eq!(schemas[0]["headline"], "Rocket day");
    // It comes after the robots tag and the styles, as `mc_head` orders them.
    assert!(
        head.find("<meta name='robots'").unwrap_or(0) < head.find("application/ld+json").unwrap(),
        "{head}"
    );
}

#[rocket::async_test]
async fn a_post_without_a_schema_prints_none_and_the_other_pages_too() {
    let site = Site::new().await;
    site.post("post", "Plain", "plain", 1).await;
    let client = site.client(Vec::new()).await;
    for uri in ["/plain/", "/"] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}");
        assert!(
            !body.contains("application/ld+json"),
            "{uri}: {}",
            head_of(&body)
        );
    }
}

#[rocket::async_test]
async fn a_schema_text_cannot_close_the_script_and_a_bad_custom_block_prints_nothing() {
    let site = Site::new().await;
    let post = site
        .post("post", "</script><b>Tricky & \"quoted\"", "tricky", 2)
        .await;
    set_post_meta(
        site.db(),
        post.id,
        SCHEMAS_META,
        &json!([
            {"type": "article", "data": {}},
            {"type": "custom", "data": {"json": "{ not json"}},
            {"type": "custom", "data": {"json":
                "{\"@type\": \"Thing\", \"name\": \"%%post_title%%\", \"empty\": \"\", \"zero\": 0}"}},
            {"type": "no_such_type", "data": {}},
        ]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/tricky/").await;
    let head = head_of(&body);
    // Three script tags would be a closed tag: the text is escaped inside the JSON.
    assert_eq!(head.matches("</script>").count(), 2, "{head}");
    let schemas = json_ld(head);
    assert_eq!(schemas.len(), 2);
    assert_eq!(schemas[0]["headline"], "</script><b>Tricky & \"quoted\"");
    let thing = &schemas[1];
    assert_eq!(thing["@type"], "Thing");
    assert_eq!(thing["name"], "</script><b>Tricky & \"quoted\"");
    assert_eq!(thing["zero"], 0);
    assert!(thing.get("empty").is_none());
}

#[rocket::async_test]
async fn every_type_of_the_editor_makes_a_schema() {
    let site = Site::new().await;
    let post = site.post("post", "All of them", "all", 3).await;
    let samples = [
        ("article", json!({})),
        (
            "local_business",
            json!({"name": "Shop", "street": "1 Main St", "locality": "Town",
            "opening_hours": "Mon-Fri 09:00-17:00\nSaturday 10:00-14:00"}),
        ),
        (
            "service",
            json!({"service_type": "Cleaning", "price": "50", "currency": "USD"}),
        ),
        (
            "how_to",
            json!({"steps": [{"name": "One", "text": "Do it"}]}),
        ),
        (
            "faq",
            json!({"questions": [{"question": "Q", "answer": "A"}]}),
        ),
        ("course", json!({"provider": "School"})),
        (
            "recipe",
            json!({"ingredients": "Flour\nWater", "instructions": [{"text": "Mix"}]}),
        ),
        (
            "software_application",
            json!({"app_type": "WebApplication", "price": "0"}),
        ),
        (
            "video",
            json!({"content_url": "https://example.test/v.mp4"}),
        ),
        (
            "event",
            json!({"start_date": "2026-05-01T19:00", "location_name": "Hall"}),
        ),
        (
            "product",
            json!({"sku": "X1", "price": "9.5", "currency": "EUR"}),
        ),
        (
            "job_posting",
            json!({"employment_type": "FULL_TIME", "locality": "Town"}),
        ),
        (
            "review",
            json!({"item_name": "Thing", "rating_value": "4", "best_rating": "5"}),
        ),
        ("profile_page", json!({"job_title": "Pilot"})),
        (
            "custom",
            json!({"json": "{\"@type\": \"Thing\", \"name\": \"x\"}"}),
        ),
    ];
    assert_eq!(samples.len(), schema_types().len());
    let stored: Vec<Value> = samples
        .iter()
        .map(|(kind, data)| json!({"type": kind, "data": data}))
        .collect();
    set_post_meta(site.db(), post.id, SCHEMAS_META, &Value::Array(stored))
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/all/").await;
    let schemas = json_ld(head_of(&body));
    let types: Vec<&str> = schemas
        .iter()
        .map(|s| s["@type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "Article",
            "LocalBusiness",
            "Service",
            "HowTo",
            "FAQPage",
            "Course",
            "Recipe",
            "WebApplication",
            "VideoObject",
            "Event",
            "Product",
            "JobPosting",
            "Review",
            "ProfilePage",
            "Thing",
        ]
    );
    let business = &schemas[1];
    assert_eq!(business["address"]["streetAddress"], "1 Main St");
    assert_eq!(
        business["openingHoursSpecification"][0]["dayOfWeek"],
        json!(["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"])
    );
    assert_eq!(schemas[10]["offers"]["price"], 9.5);
    assert_eq!(schemas[7]["offers"]["price"], 0);
    assert_eq!(schemas[12]["reviewRating"]["ratingValue"], 4);
}

#[rocket::async_test]
async fn a_term_with_a_schema_prints_it_on_its_archive() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let post = site.post("post", "In news", "in-news", 4).await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[news.term_taxonomy_id])
        .await
        .unwrap();
    set_term_meta(
        site.db(),
        news.term_id,
        SCHEMAS_META,
        &json!([{"type": "custom", "data": {"json":
            "{\"@type\": \"CollectionPage\", \"name\": \"%%_category_title%%\", \"url\": \"%%post_url%%\"}"}}]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/category/news/").await;
    assert_eq!(status, Status::Ok, "{body}");
    let schemas = json_ld(head_of(&body));
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0]["@type"], "CollectionPage");
    assert_eq!(schemas[0]["name"], "News");
    assert_eq!(schemas[0]["url"], "https://example.test/category/news/");
    // The post of the category has none.
    let (_, post_page) = get(&client, "/in-news/").await;
    assert!(!post_page.contains("application/ld+json"));
}

/// The admin: the editor on both screens in both themes, the save, and the preview.
#[test]
fn the_schema_editor_and_its_preview_in_the_admin() {
    run("seo_schemas", |client, db| async move {
        let (_, email) = user(&db, "seoeditor", "administrator").await;
        sign_in(&client, &email).await;
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();

        // The editor: one block per type, the field's JSON, and the two scripts.
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/post/new").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains(">SEO</h2>"), "{theme}");
            assert!(
                html.contains("data-ignite-field=\"field_mc_seo_schemas\"")
                    && html.contains("data-ignite-structure=\"flexible_content\""),
                "{theme}"
            );
            for kind in schema_types() {
                assert!(
                    html.contains(&format!(
                        "name=\"_ignite_op\" value=\"add:field_mc_seo_schemas:{}\"",
                        kind.slug
                    )),
                    "{theme}: the {} block",
                    kind.slug
                );
            }
            assert!(html.contains("/js/schema-preview.js?ver="), "{theme}");
            // A page has it too.
            let (status, page) = admin_get(&client, "/mc-admin/page/new").await;
            assert_eq!(status, Status::Ok, "{theme}");
            assert!(
                page.contains("data-ignite-field=\"field_mc_seo_schemas\""),
                "{theme}"
            );
        }

        // A save stores the rows in meta, and the front end prints them.
        let id = new_post(
            &client,
            "post",
            &[
                ("title", "Schema post"),
                ("slug", "schema-post"),
                ("status", "publish"),
                ("field_mc_seo_schemas[0][_ignite_row]", "1"),
                ("field_mc_seo_schemas[0][type]", "faq"),
                (
                    "field_mc_seo_schemas[0][data][questions][0][_ignite_row]",
                    "1",
                ),
                (
                    "field_mc_seo_schemas[0][data][questions][0][question]",
                    "Q1",
                ),
                ("field_mc_seo_schemas[0][data][questions][0][answer]", "A1"),
            ],
        )
        .await;
        // Stored as ACF stores a flexible content field: the layout names, and each row's values.
        assert_eq!(
            get_post_meta(&db, id, SCHEMAS_META).await.unwrap(),
            Some(json!(["faq"]))
        );
        let registry = Registry::default();
        registry
            .register(FieldGroupDef {
                origin: Origin::Code,
                fields: schema_fields(),
                ..FieldGroupDef::new("group_seo_schemas_read", "SEO schemas")
            })
            .unwrap();
        let rows = get_field::<Value>(&db, &registry, id, SCHEMAS_META)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rows[0]["acf_fc_layout"], "faq");
        assert_eq!(rows[0]["questions"][0]["answer"], "A1");
        let (status, front) = admin_get(&client, "/schema-post/").await;
        assert_eq!(status, Status::Ok, "{front}");
        let found = json_ld(head_of(&front));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["@type"], "FAQPage");
        // The edit form shows the stored rows.
        let (_, edit) = admin_get(&client, &format!("/mc-admin/post/{id}/edit")).await;
        assert!(edit.contains("Q1"), "{edit}");

        // The term screen has the field, and a save keeps it.
        let term = Term::create(&db, &Taxonomy::CATEGORY, NewTerm::new("Seo cat"))
            .await
            .unwrap();
        let (status, html) = admin_get(
            &client,
            &format!("/mc-admin/category/{}/edit", term.term_id),
        )
        .await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(
            html.contains("data-ignite-field=\"field_mc_seo_schemas\""),
            "the term form has no schemas field"
        );
        assert!(html.contains("/js/schema-preview.js"), "no preview script");
        let csrf = token(&client).await;
        let response = post(
            &client,
            &format!("/mc-admin/category/{}", term.term_id),
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("name", "Seo cat"),
                ("slug", "seo-cat"),
                ("field_mc_seo_schemas[0][_ignite_row]", "1"),
                ("field_mc_seo_schemas[0][type]", "custom"),
                (
                    "field_mc_seo_schemas[0][data][json]",
                    "{\"@type\":\"Thing\",\"name\":\"Term thing\"}",
                ),
            ],
        )
        .await;
        assert!(
            matches!(response.status(), Status::SeeOther | Status::Ok),
            "{:?}",
            response.status()
        );
        let stored = get_term_meta(&db, term.term_id, SCHEMAS_META)
            .await
            .unwrap()
            .expect("the term's schemas are stored");
        assert_eq!(stored[0]["type"], "custom");

        // The preview: the JSON-LD of the schemas as the form holds them, for the saved post.
        let csrf = token(&client).await;
        let unsaved = form_of(&[
            ("field_mc_seo_schemas[0][_ignite_row]", "1"),
            ("field_mc_seo_schemas[0][type]", "article"),
            (
                "field_mc_seo_schemas[0][data][headline]",
                "Unsaved %%post_title%%",
            ),
        ]);
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-schema-preview",
            &[
                ("_token", &csrf),
                ("post_type", "post"),
                ("post", &id.to_string()),
                ("schemas_form", &unsaved),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let answer: Value = serde_json::from_str(&response.into_string().await.unwrap()).unwrap();
        assert_eq!(answer["schemas"][0]["@type"], "Article");
        assert_eq!(answer["schemas"][0]["headline"], "Unsaved Schema post");
        // A bad token is refused, and nothing is revealed.
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-schema-preview",
            &[
                ("_token", "wrong"),
                ("post_type", "post"),
                ("schemas_form", &unsaved),
            ],
        )
        .await;
        assert_eq!(response.status().code, 419);
        // A term's preview.
        let term_form = form_of(&[
            ("field_mc_seo_schemas[0][_ignite_row]", "1"),
            ("field_mc_seo_schemas[0][type]", "custom"),
            (
                "field_mc_seo_schemas[0][data][json]",
                "{\"@type\":\"Thing\",\"name\":\"Term thing\"}",
            ),
        ]);
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=mc-schema-preview",
            &[
                ("_token", &csrf),
                ("taxonomy", "category"),
                ("term", &term.term_id.to_string()),
                ("schemas_form", &term_form),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let answer: Value = serde_json::from_str(&response.into_string().await.unwrap()).unwrap();
        assert_eq!(answer["schemas"][0]["@type"], "Thing");
    });
}
