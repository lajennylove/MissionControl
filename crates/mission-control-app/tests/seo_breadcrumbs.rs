//! Accessible breadcrumbs (SEOPress PRO feature 11, task MC-T17a): the trail of a post in a
//! category, a page, a custom post type entry, a term and the other pages, printed by Twenty
//! Twenty-Six's `partials/breadcrumbs` as an accessible `<nav>` with BreadcrumbList microdata;
//! the settings per post type and per term; the SEO > Breadcrumbs screen in both admin themes.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sidebar, sign_in, token, user};
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_option, get_term_meta, set_option, set_term_meta,
};
use mission_control_core::seo::breadcrumbs::{HIDDEN_META, OPTION, TITLE_META};
use mission_control_core::types::Definition;
use mission_control_core::types::code::{PostType, Taxonomy as CodeTaxonomy};
use rocket::http::Status;
use seo_support::{Site, get};
use serde_json::json;

fn book_definitions() -> Vec<Definition> {
    vec![
        PostType::new("book")
            .public(true)
            .has_archive(true)
            .labels("Books", "Book")
            .build()
            .unwrap()
            .into(),
        CodeTaxonomy::new("genre")
            .object_type("book")
            .hierarchical(true)
            .public(true)
            .labels("Genres", "Genre")
            .build()
            .unwrap()
            .into(),
    ]
}

/// The breadcrumbs `<nav>` of a page.
fn nav_of(body: &str) -> Option<&str> {
    let from = body.find("<nav class=\"mc-breadcrumbs\"")?;
    let to = body[from..].find("</nav>")? + from + "</nav>".len();
    Some(&body[from..to])
}

/// The items of a trail: `(text, link)`.
fn items(nav: &str) -> Vec<(String, String)> {
    nav.split("<li ")
        .skip(1)
        .map(|li| {
            let link = li
                .split("<a href=\"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .unwrap_or("")
                .to_owned();
            let name = li
                .split("itemprop=\"name\"")
                .nth(1)
                .and_then(|r| r.split_once('>'))
                .and_then(|(_, r)| r.split('<').next())
                .unwrap_or("")
                .to_owned();
            (name, link)
        })
        .collect()
}

async fn trail(client: &rocket::local::asynchronous::Client, uri: &str) -> Vec<(String, String)> {
    let (status, body) = get(client, uri).await;
    assert_eq!(status, Status::Ok, "{uri}");
    nav_of(&body).map(items).unwrap_or_default()
}

fn pair(name: &str, link: &str) -> (String, String) {
    (name.to_owned(), link.to_owned())
}

#[rocket::async_test]
async fn a_post_in_a_category_prints_the_trail_with_the_breadcrumblist_markup() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let local = Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm {
            parent_id: Some(news.term_id),
            ..NewTerm::new("Local")
        },
    )
    .await
    .unwrap();
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    // The deepest category leads the trail.
    post.sync_terms(
        site.db(),
        &Taxonomy::CATEGORY,
        &[news.term_taxonomy_id, local.term_taxonomy_id],
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok);
    let nav = nav_of(&body).expect("the breadcrumbs");
    assert_eq!(
        items(nav),
        [
            pair("Home", "https://example.test/"),
            pair("News", "https://example.test/category/news/"),
            pair("Local", "https://example.test/category/news/local/"),
            pair("Rocket day", ""),
        ],
        "{nav}"
    );
    // Accessible: a named navigation, an ordered list, the current page marked, no separator
    // text for a screen reader to read.
    assert!(nav.contains("aria-label=\"Breadcrumb\""), "{nav}");
    assert!(nav.contains("<ol class=\"mc-breadcrumbs__list\""), "{nav}");
    assert!(
        nav.contains("aria-current=\"page\">Rocket day</span>"),
        "{nav}"
    );
    assert_eq!(nav.matches("aria-current").count(), 1);
    assert!(
        !nav.contains("</a>\u{203a}")
            && nav.contains("--mc-breadcrumb-separator:&#x27;\u{203a}&#x27;"),
        "{nav}"
    );
    // Schema.org BreadcrumbList, with the position of each item.
    assert!(
        nav.contains("itemscope itemtype=\"https://schema.org/BreadcrumbList\""),
        "{nav}"
    );
    assert_eq!(
        nav.matches("itemtype=\"https://schema.org/ListItem\"")
            .count(),
        4
    );
    for position in 1..=4 {
        assert!(
            nav.contains(&format!(
                "<meta itemprop=\"position\" content=\"{position}\">"
            )),
            "{nav}"
        );
    }
    // It comes before the title, inside the page's main element.
    let at = body.find("mc-breadcrumbs\"").unwrap();
    assert!(
        at > body.find("<main").unwrap()
            && at < body.find("<h1 class=\"wp-block-post-title\"").unwrap()
    );
}

#[rocket::async_test]
async fn a_custom_post_type_entry_prints_its_archive_and_its_terms() {
    let site = Site::new().await;
    let fiction = Term::create(
        site.db(),
        &CodeTaxonomy::new("genre").build().unwrap().to_taxonomy(),
        NewTerm::new("Fiction"),
    )
    .await
    .unwrap();
    let entry = site.post("book", "Dune", "dune", 1).await;
    entry
        .sync_terms(site.db(), &fiction_taxonomy(), &[fiction.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(book_definitions()).await;
    let found = trail(&client, "/book/dune/").await;
    assert_eq!(found.first(), Some(&pair("Home", "https://example.test/")));
    assert_eq!(found[1].0, "Books", "{found:?}");
    assert!(found[1].1.ends_with("/book/"), "{found:?}");
    assert_eq!(found[2].0, "Fiction", "{found:?}");
    assert_eq!(found.last(), Some(&pair("Dune", "")));

    // The post type's settings: no archive in the trail.
    set_option(
        site.db(),
        OPTION,
        &json!({"post_types": [{"post_type": "book", "hide_archive": true}]}),
    )
    .await
    .unwrap();
    let found = trail(&client, "/book/dune/").await;
    let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Home", "Fiction", "Dune"], "{found:?}");
    // No trail at all for the post type.
    set_option(
        site.db(),
        OPTION,
        &json!({"post_types": [{"post_type": "book", "disabled": true}]}),
    )
    .await
    .unwrap();
    assert!(trail(&client, "/book/dune/").await.is_empty());
}

fn fiction_taxonomy() -> Taxonomy {
    CodeTaxonomy::new("genre").build().unwrap().to_taxonomy()
}

#[rocket::async_test]
async fn pages_terms_archives_and_the_other_pages() {
    let site = Site::new().await;
    let parent = site.post("page", "Company", "company", 1).await;
    let child = mission_control_core::content::Post::create(
        site.db(),
        mission_control_core::content::NewPost {
            status: mission_control_core::content::PostStatus::Publish,
            title: "Team".to_owned(),
            slug: "team".to_owned(),
            parent_id: Some(parent.id),
            published_at: Some(seo_support::at(2)),
            ..mission_control_core::content::NewPost::new(site.author, "page")
        },
    )
    .await
    .unwrap();
    let _ = child;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm {
            parent_id: Some(news.term_id),
            ..NewTerm::new("Local")
        },
    )
    .await
    .unwrap();
    site.post("post", "A post", "a-post", 3).await;
    let client = site.client(Vec::new()).await;

    // A page: its parents, linked.
    assert_eq!(
        trail(&client, "/company/team/").await,
        [
            pair("Home", "https://example.test/"),
            pair("Company", "https://example.test/company/"),
            pair("Team", ""),
        ]
    );
    // A term's archive: its ancestors, then the term.
    assert_eq!(
        trail(&client, "/category/news/local/").await,
        [
            pair("Home", "https://example.test/"),
            pair("News", "https://example.test/category/news/"),
            pair("Local", ""),
        ]
    );
    // A search, a month archive, and the not-found page; but not the front page.
    let found = trail(&client, "/?s=rocket").await;
    assert_eq!(found[1].0, "Search results for \u{201c}rocket\u{201d}");
    assert_eq!(trail(&client, "/2026/03/").await[1].0, "March 2026");
    let (status, body) = get(&client, "/nothing-here/").await;
    assert_eq!(status, Status::NotFound);
    assert_eq!(items(nav_of(&body).unwrap())[1].0, "Page not found");
    assert!(trail(&client, "/").await.is_empty());
}

#[rocket::async_test]
async fn the_settings_and_a_terms_own_settings_shape_the_trail() {
    let site = Site::new().await;
    let news = Term::create(site.db(), &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let local = Term::create(
        site.db(),
        &Taxonomy::CATEGORY,
        NewTerm {
            parent_id: Some(news.term_id),
            ..NewTerm::new("Local")
        },
    )
    .await
    .unwrap();
    let post = site.post("post", "Rocket day", "rocket-day", 7).await;
    post.sync_terms(site.db(), &Taxonomy::CATEGORY, &[local.term_taxonomy_id])
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let names = async |uri: &str| -> Vec<String> {
        trail(&client, uri)
            .await
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    };

    // A term's own title replaces its name; a term that is hidden is left out.
    set_term_meta(site.db(), news.term_id, TITLE_META, &json!("Latest"))
        .await
        .unwrap();
    assert_eq!(
        names("/rocket-day/").await,
        ["Home", "Latest", "Local", "Rocket day"]
    );
    set_term_meta(site.db(), news.term_id, HIDDEN_META, &json!(true))
        .await
        .unwrap();
    assert_eq!(names("/rocket-day/").await, ["Home", "Local", "Rocket day"]);

    // The global settings.
    set_option(
        site.db(),
        OPTION,
        &json!({"home_label": "Start", "hide_current": true, "separator": "/"}),
    )
    .await
    .unwrap();
    let (_, body) = get(&client, "/rocket-day/").await;
    let nav = nav_of(&body).unwrap();
    assert_eq!(
        items(nav)
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>(),
        ["Start", "Local"]
    );
    assert!(
        nav.contains("--mc-breadcrumb-separator:&#x27;/&#x27;"),
        "{nav}"
    );
    set_option(site.db(), OPTION, &json!({"link_current": true}))
        .await
        .unwrap();
    // `link_current` keeps the item a link only when it has an address: the current page's
    // text is its name, marked current.
    assert!(trail(&client, "/rocket-day/").await.len() >= 3);
    // Off for the category taxonomy: no trail on its archives.
    set_option(
        site.db(),
        OPTION,
        &json!({"taxonomies": [{"taxonomy": "category", "disabled": true}]}),
    )
    .await
    .unwrap();
    assert!(trail(&client, "/category/news/").await.is_empty());
    // Off for everything.
    set_option(site.db(), OPTION, &json!({"disabled": true}))
        .await
        .unwrap();
    assert!(trail(&client, "/rocket-day/").await.is_empty());
}

/// The settings screen and the term fields, in both admin themes; a save of each.
#[test]
fn the_breadcrumbs_screen_and_the_term_fields_in_the_admin() {
    run("seo_breadcrumbs", |client, db| async move {
        let (_, admin) = user(&db, "seoadmin3", "administrator").await;
        sign_in(&client, &admin).await;
        let term = Term::create(&db, &Taxonomy::CATEGORY, NewTerm::new("Crumbs"))
            .await
            .unwrap();
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-breadcrumbs/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("Breadcrumbs"), "{theme}");
            for name in [
                "separator",
                "home_label",
                "post_types",
                "taxonomies",
                "link_current",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            // The defaults show before a first save.
            assert!(html.contains("value=\"Home\""), "{theme}");
            let bar = sidebar(&html);
            assert!(bar.contains("/mc-admin/seo-breadcrumbs"), "{theme}: link");
            // The term form has the term's own settings.
            let (status, form) = admin_get(
                &client,
                &format!("/mc-admin/category/{}/edit", term.term_id),
            )
            .await;
            assert_eq!(status, Status::Ok, "{theme}");
            assert!(form.contains("name=\"mc_seo_breadcrumb_title\""), "{theme}");
            assert!(
                form.contains("name=\"mc_seo_breadcrumb_hidden\""),
                "{theme}"
            );
        }

        // The post and page editors have the post's own breadcrumb settings, and a save of them
        // reaches the front end's trail.
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            for screen in ["post", "page"] {
                let (status, html) = admin_get(&client, &format!("/mc-admin/{screen}/new")).await;
                assert_eq!(status, Status::Ok, "{theme}");
                for name in [
                    "field_mc_seo_breadcrumb_title",
                    "field_mc_seo_breadcrumb_hidden",
                ] {
                    assert!(
                        html.contains(&format!("data-ignite-field=\"{name}\"")),
                        "{theme} {screen}: {name}"
                    );
                }
            }
        }
        admin_support::new_post(
            &client,
            "page",
            &[
                ("title", "A very long page title"),
                ("slug", "long-page"),
                ("status", "publish"),
                ("field_mc_seo_breadcrumb_title", "Short"),
            ],
        )
        .await;
        admin_support::new_post(
            &client,
            "page",
            &[
                ("title", "No crumbs"),
                ("slug", "no-crumbs"),
                ("status", "publish"),
                ("field_mc_seo_breadcrumb_hidden", "on"),
            ],
        )
        .await;
        let (_, long) = admin_get(&client, "/long-page/").await;
        let found = items(nav_of(&long).expect("the trail"));
        assert_eq!(found.last().map(|(n, _)| n.as_str()), Some("Short"));
        let (_, none) = admin_get(&client, "/no-crumbs/").await;
        assert!(nav_of(&none).is_none());

        // A save of the screen.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-breadcrumbs/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("separator", "|"),
                ("home_label", "Start"),
                ("hide_current", "on"),
                ("post_types[0][_ignite_row]", "1"),
                ("post_types[0][post_type]", "page"),
                ("post_types[0][disabled]", "on"),
                ("taxonomies[0][_ignite_row]", "1"),
                ("taxonomies[0][taxonomy]", "post_tag"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let stored = get_option(&db, OPTION).await.unwrap().unwrap();
        assert_eq!(stored["separator"], "|");
        assert_eq!(stored["home_label"], "Start");
        assert_eq!(stored["hide_current"], true);
        assert_eq!(stored["hide_home"], false);
        assert_eq!(stored["post_types"][0]["post_type"], "page");
        assert_eq!(stored["post_types"][0]["disabled"], true);
        assert_eq!(stored["taxonomies"][0]["taxonomy"], "post_tag");

        // A save of the term's own settings.
        let csrf = token(&client).await;
        let response = post(
            &client,
            &format!("/mc-admin/category/{}", term.term_id),
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("name", "Crumbs"),
                ("slug", "crumbs"),
                ("mc_seo_breadcrumb_title", "The crumbs"),
                ("mc_seo_breadcrumb_hidden", "on"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        assert_eq!(
            get_term_meta(&db, term.term_id, TITLE_META).await.unwrap(),
            Some(json!("The crumbs"))
        );
        assert_eq!(
            get_term_meta(&db, term.term_id, HIDDEN_META).await.unwrap(),
            Some(json!(true))
        );
    });
}
