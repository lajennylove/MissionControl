//! The redirect manager (SEOPress PRO feature 6, task MC-T17b): rules that redirect with a 301,
//! 302, 307, or answer 410 and 451, match by regular expression, are tested and imported and
//! exported as CSV on the Redirect tools screen, and are managed on the Redirects screen in
//! both admin themes. The rules run on `mc_template_redirect`, before the page is chosen.

mod admin_support;
mod seo_support;

use admin_support::{
    choose_theme, get as admin_get, location, post, run, sidebar, sign_in, token, user,
};
use mission_control_core::seo::redirects::{self, MatchType, NewRedirect};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use seo_support::Site;

/// The status and `Location` of `uri`, without following the redirect.
async fn visit(client: &Client, uri: &str) -> (Status, Option<String>) {
    let response = client.get(uri.to_owned()).dispatch().await;
    (
        response.status(),
        response.headers().get_one("Location").map(str::to_owned),
    )
}

fn rule(source: &str, target: &str, status: u16) -> NewRedirect {
    NewRedirect {
        status,
        ..NewRedirect::permanent(source, target)
    }
}

#[rocket::async_test]
async fn each_status_sends_the_visitor_with_that_status_and_target() {
    let site = Site::new().await;
    site.post("post", "Hello", "hello", 1).await;
    for new in [
        rule("/old-301/", "/hello/", 301),
        rule("/old-302/", "/hello/", 302),
        rule("/old-307/", "https://elsewhere.test/page", 307),
    ] {
        redirects::insert(site.db(), &new).await.unwrap();
    }
    let client = site.client(Vec::new()).await;
    let (status, to) = visit(&client, "/old-301/").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/hello/"));
    let (status, to) = visit(&client, "/old-302/").await;
    assert_eq!(status, Status::Found);
    assert_eq!(to.as_deref(), Some("https://example.test/hello/"));
    let (status, to) = visit(&client, "/old-307/").await;
    assert_eq!(status, Status::TemporaryRedirect);
    assert_eq!(to.as_deref(), Some("https://elsewhere.test/page"));
    // The slash and the case do not matter, and a page nobody redirects is untouched.
    assert_eq!(visit(&client, "/OLD-301").await.0, Status::MovedPermanently);
    assert_eq!(visit(&client, "/hello/").await.0, Status::Ok);
}

#[rocket::async_test]
async fn gone_and_legal_reasons_answer_an_error_page() {
    let site = Site::new().await;
    redirects::insert(site.db(), &rule("/removed/", "", 410))
        .await
        .unwrap();
    redirects::insert(site.db(), &rule("/blocked/", "", 451))
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let (status, body) = seo_support::get(&client, "/removed/").await;
    assert_eq!(status, Status::Gone);
    // The theme's not-found template is the page.
    assert!(body.contains("<html"), "{body}");
    let (status, _) = seo_support::get(&client, "/blocked/").await;
    assert_eq!(status.code, 451);
}

#[rocket::async_test]
async fn a_regex_rule_fills_its_groups_and_a_disabled_rule_does_nothing() {
    let site = Site::new().await;
    site.post("post", "Moved", "moved", 1).await;
    let regex = NewRedirect {
        match_type: MatchType::Regex,
        ..rule("^/blog/([0-9]{4})/(.+)$", "/$2/", 301)
    };
    redirects::insert(site.db(), &regex).await.unwrap();
    let off = NewRedirect {
        enabled: false,
        ..rule("/off/", "/moved/", 301)
    };
    redirects::insert(site.db(), &off).await.unwrap();
    let client = site.client(Vec::new()).await;
    let (status, to) = visit(&client, "/blog/2019/moved").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/moved/"));
    assert_eq!(visit(&client, "/blog/x/moved").await.0, Status::NotFound);
    assert_eq!(visit(&client, "/off/").await.0, Status::NotFound);
    // Each answered request is counted.
    let rules = redirects::all(site.db()).await.unwrap();
    assert_eq!(rules[0].hits, 1);
    assert!(rules[0].last_hit_at.is_some());
    assert_eq!(rules[1].hits, 0);
}

#[rocket::async_test]
async fn csv_round_trips_and_reports_bad_rows() {
    let site = Site::new().await;
    let csv = "source,target,status,match,category,enabled\n\
               /a/,/b/,301,exact,docs,1\n\
               \"/c,d/\",/e/,302,,,0\n\
               /a/,/other/,301,exact,,1\n\
               /bad/,,301,exact,,1\n\
               /re/(.*),/x/$1,301,regex,,1\n\
               /z/,/y/,999,exact,,1\n";
    let report = redirects::import(site.db(), csv).await.unwrap();
    assert_eq!(report.added, 3, "{}", report.summary());
    assert_eq!(report.skipped, 1);
    assert_eq!(report.errors.len(), 2, "{}", report.summary());
    let all = redirects::all(site.db()).await.unwrap();
    assert_eq!(all[0].category, "docs");
    assert!(!all[1].enabled);
    assert_eq!(all[1].source, "/c,d/");
    let exported = redirects::to_csv(&all);
    let again = redirects::parse_csv(&exported);
    assert_eq!(again.len(), 4);
    assert_eq!(again[2][0], "/c,d/");
}

#[rocket::async_test]
async fn the_tester_names_the_rule_a_visitor_meets() {
    let site = Site::new().await;
    redirects::insert(site.db(), &rule("/old/", "/new/", 302))
        .await
        .unwrap();
    let found = redirects::test_url(site.db(), "https://example.test/old/?x=1")
        .await
        .unwrap();
    let text = redirects::describe(found.as_ref());
    assert!(text.contains("302") && text.contains("/new/"), "{text}");
    let none = redirects::test_url(site.db(), "/nothing/").await.unwrap();
    assert!(redirects::describe(none.as_ref()).starts_with("No redirect"));
}

#[rocket::async_test]
async fn htaccess_lines_import_and_export_as_apache_writes_them() {
    let site = Site::new().await;
    let htaccess = "RewriteEngine On\n\
                    Redirect 301 /old-page /new-page/\n\
                    RedirectMatch gone ^/removed/?$\n\
                    Redirect seeother /x /y\n\
                    RedirectMatch 302 ^/blog/(.*)$ /news/$1\n";
    let report = redirects::import_htaccess(site.db(), htaccess)
        .await
        .unwrap();
    assert_eq!(report.added, 3, "{}", report.summary());
    assert_eq!(report.ignored, 1, "{}", report.summary());
    assert_eq!(report.errors.len(), 1, "{}", report.summary());
    let all = redirects::all(site.db()).await.unwrap();
    let exported = redirects::to_htaccess(&all);
    assert!(
        exported.contains("RedirectMatch 301 ^/old-page/?$ /new-page/"),
        "{exported}"
    );
    assert!(
        exported.contains("RedirectMatch gone ^/removed/?$"),
        "{exported}"
    );
    assert!(
        exported.contains("RedirectMatch 302 ^/blog/(.*)$ /news/$1"),
        "{exported}"
    );
    let again = redirects::import_htaccess(site.db(), &exported)
        .await
        .unwrap();
    assert_eq!(again.added, 0, "an export imports to the same rules");
    assert_eq!(again.skipped, 3);
}

#[test]
fn the_screens_render_in_both_themes_and_manage_the_rules() {
    run("seo_redirects", |client, db| async move {
        let (_, admin) = user(&db, "seoredir", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-redirects").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("Redirects"), "{theme}");
            assert!(
                sidebar(&html).contains("/mc-admin/seo-redirects")
                    && sidebar(&html).contains("/mc-admin/seo-redirect-tools"),
                "{theme}: the sidebar links"
            );
            let (status, html) = admin_get(&client, "/mc-admin/seo-redirects/new").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in [
                "source",
                "match_type",
                "target",
                "status",
                "category",
                "enabled",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            let (status, html) = admin_get(&client, "/mc-admin/seo-redirect-tools/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in [
                "test_url",
                "import_csv",
                "export_csv",
                "import_htaccess",
                "export_htaccess",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
        // Create a rule on the form.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-redirects",
            &[
                ("_token", &csrf),
                ("source", "/from/"),
                ("match_type", "exact"),
                ("target", "/to/"),
                ("status", "307"),
                ("category", "tests"),
                ("enabled", "1"),
            ],
        )
        .await;
        assert_eq!(
            response.status(),
            Status::SeeOther,
            "{:?}",
            location(&response)
        );
        let rules = redirects::all(&db).await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            (rules[0].status, rules[0].category.as_str()),
            (307, "tests")
        );
        // The list shows it.
        let (_, html) = admin_get(&client, "/mc-admin/seo-redirects").await;
        assert!(html.contains("/from/") && html.contains("/to/"), "{html}");
        // An invalid rule is refused with its message.
        let response = post(
            &client,
            "/mc-admin/seo-redirects",
            &[
                ("_token", &csrf),
                ("source", "/x/"),
                ("match_type", "exact"),
                ("target", "javascript:alert(1)"),
                ("status", "301"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
        assert_eq!(redirects::all(&db).await.unwrap().len(), 1);
        // The tools screen tests an address and imports CSV.
        let response = post(
            &client,
            "/mc-admin/seo-redirect-tools/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("test_url", "https://example.test/from/"),
                ("import_csv", "/imported/,/home/,301\n"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        assert_eq!(redirects::all(&db).await.unwrap().len(), 2);
        let (_, html) = admin_get(&client, "/mc-admin/seo-redirect-tools/1/edit").await;
        assert!(html.contains("307 redirect to /to/"), "{html}");
        assert!(html.contains("1 added"), "{html}");
        // The front end follows the saved rule.
        let (status, to) = visit(&client, "/from/").await;
        assert_eq!(status, Status::TemporaryRedirect);
        assert!(to.unwrap().ends_with("/to/"));
    });
}
