//! The Google Analytics tracking code on the front end (SEOPress PRO's feature 16): the gtag.js
//! loader and the `gtag('config')` call for the measurement ID set on SEO > Google, the
//! cross-domain linker, and the 404 event. `mc_head()` prints them, whatever the theme.
//!
//! The tests run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is
//! unset (see `seo_support`).

mod admin_support;
mod seo_support;

use admin_support::{post as admin_post, run as admin_run, sign_in, token, user};
use mission_control_core::content::get_option;
use mission_control_core::seo::analytics::{OPTION, Tracking};
use rocket::http::Status;
use seo_support::{Site, get, head_of};
use serde_json::{Value, json};

const LOADER: &str = "https://www.googletagmanager.com/gtag/js?id=G-TEST123";
const CONFIG: &str = "gtag('config', \"G-TEST123\");";
const LINKER: &str =
    "gtag('set', 'linker', {\"domains\":[\"shop.test\",\"store.test\",\"blog.test\"]});";
const NOT_FOUND_EVENT: &str = "gtag('set', {\"page_not_found\":\"true\"});";

/// Saves the Google record (the option SEO > Google keeps its settings in).
async fn google(site: &Site, record: Value) {
    site.option("mc_seo_google", record).await;
}

/// A post's page with the record saved (`None`: nothing saved), and the head it prints.
async fn head_with(record: Option<Value>) -> String {
    let site = Site::new().await;
    site.post("post", "Rocket day", "rocket-day", 7).await;
    if let Some(record) = record {
        google(&site, record).await;
    }
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    head_of(&body).to_owned()
}

#[rocket::async_test]
async fn no_snippet_is_printed_without_a_measurement_id() {
    // Nothing saved at all.
    let head = head_with(None).await;
    assert!(!head.contains("googletagmanager.com"), "{head}");
    assert!(!head.contains("gtag("), "{head}");

    // The other settings are saved, but no ID: still nothing.
    let head = head_with(Some(json!({
        "measurement_id": "",
        "linker_domains": "shop.test\nstore.test",
        "not_found_tracking": true
    })))
    .await;
    assert!(!head.contains("googletagmanager.com"), "{head}");
    assert!(!head.contains("gtag("), "{head}");

    // A value that is not a Google measurement ID prints nothing: it would be written into the script.
    let head = head_with(Some(json!({"measurement_id": "G-X\");alert(1);//"}))).await;
    assert!(!head.contains("alert(1)"), "{head}");
    assert!(!head.contains("gtag("), "{head}");
}

/// The second theme too: the snippet reaches the head through `mc_head()`, once, with the
/// consent-free defaults SEOPress prints (the dataLayer and gtag functions, then the config).
#[rocket::async_test]
async fn the_snippet_is_printed_in_the_head_through_mc_head_in_both_themes() {
    for theme in ["twentytwentysix", "default"] {
        let site = Site::new().await;
        site.option("stylesheet", json!(theme)).await;
        site.post("post", "Rocket day", "rocket-day", 7).await;
        google(&site, json!({"measurement_id": "G-TEST123"})).await;
        let client = site.client(Vec::new()).await;
        let (status, body) = get(&client, "/rocket-day/").await;
        assert_eq!(status, Status::Ok, "{theme}");
        let head = head_of(&body);
        assert_eq!(head.matches(LOADER).count(), 1, "{theme}: {head}");
        assert!(
            head.contains("window.dataLayer = window.dataLayer || [];"),
            "{theme}: {head}"
        );
        assert!(
            head.contains("function gtag(){dataLayer.push(arguments);}"),
            "{theme}: {head}"
        );
        assert_eq!(head.matches(CONFIG).count(), 1, "{theme}: {head}");
        // The loader comes first, then the config after `gtag('js')`.
        let js = head.find("gtag('js', new Date());").expect("the js call");
        let config = head.find(CONFIG).unwrap();
        assert!(
            head.find(LOADER).unwrap() < js && js < config,
            "{theme}: {head}"
        );
        // No cross-domain linker and no 404 event on a post page by default.
        assert!(!head.contains("'linker'"), "{theme}: {head}");
        assert!(!head.contains("page_not_found"), "{theme}: {head}");
    }
}

#[rocket::async_test]
async fn cross_domain_adds_the_linker_setting_before_the_config() {
    let site = Site::new().await;
    site.post("post", "Rocket day", "rocket-day", 7).await;
    google(
        &site,
        json!({
            "measurement_id": "G-TEST123",
            "linker_domains": " shop.test, store.test\n  blog.test \n\nshop.test",
        }),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    // The domains are trimmed, de-duplicated and kept in the order they were typed.
    assert!(head.contains(LINKER), "{head}");
    assert!(
        head.find(LINKER).unwrap() < head.find(CONFIG).unwrap(),
        "{head}"
    );
}

#[rocket::async_test]
async fn the_linker_is_not_set_without_cross_domain_domains() {
    let site = Site::new().await;
    site.post("post", "Rocket day", "rocket-day", 7).await;
    google(
        &site,
        json!({"measurement_id": "G-TEST123", "linker_domains": " \n , "}),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/rocket-day/").await;
    let head = head_of(&body);
    assert!(head.contains(CONFIG), "{head}");
    assert!(!head.contains("'linker'"), "{head}");
}

/// The 404 event is set on an error page only, before the config call, and only when its
/// option is on (off by default, as SEOPress's is).
#[rocket::async_test]
async fn the_404_event_fires_only_on_404_pages() {
    let site = Site::new().await;
    site.post("post", "Rocket day", "rocket-day", 7).await;
    google(
        &site,
        json!({"measurement_id": "G-TEST123", "not_found_tracking": true}),
    )
    .await;
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/rocket-day/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(!head_of(&body).contains("page_not_found"), "{body}");

    let (status, body) = get(&client, "/no-such-page/").await;
    assert_eq!(status, Status::NotFound, "{body}");
    let head = head_of(&body);
    assert!(head.contains(LOADER), "{head}");
    assert_eq!(head.matches(NOT_FOUND_EVENT).count(), 1, "{head}");
    assert!(
        head.find(NOT_FOUND_EVENT).unwrap() < head.find(CONFIG).unwrap(),
        "{head}"
    );

    // Option off: the 404 page is tracked, but no event is set. The first site is dropped first.
    drop(client);
    drop(site);
    let site = Site::new().await;
    google(
        &site,
        json!({"measurement_id": "G-TEST123", "not_found_tracking": false}),
    )
    .await;
    let client = site.client(Vec::new()).await;
    let (status, body) = get(&client, "/no-such-page/").await;
    assert_eq!(status, Status::NotFound, "{body}");
    let head = head_of(&body);
    assert!(head.contains(CONFIG), "{head}");
    assert!(!head.contains("page_not_found"), "{head}");
}

/// The screen saves the tracking settings: the measurement ID (refused when it is not a Google
/// measurement ID, the saved value kept), the cross-domain domains, and the 404 option. An empty
/// ID turns the tag off.
#[test]
fn the_google_screen_saves_the_measurement_id_linker_domains_and_404_tracking() {
    admin_run("seo_analytics_screen", |client, db| async move {
        let (_, admin) = user(&db, "analyticsscreen", "administrator").await;
        sign_in(&client, &admin).await;
        let csrf = token(&client).await;
        let saved = admin_post(
            &client,
            "/mc-admin/seo-google/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("measurement_id", "G-TEST123"),
                ("linker_domains", "shop.test\nstore.test"),
                ("not_found_tracking", "1"),
            ],
        )
        .await;
        assert_eq!(saved.status(), Status::SeeOther);
        let record = get_option(&db, OPTION)
            .await
            .unwrap()
            .expect("the record is saved");
        assert_eq!(record["measurement_id"], "G-TEST123");
        assert_eq!(record["linker_domains"], "shop.test\nstore.test");
        assert_eq!(record["not_found_tracking"], true);
        let tracking = Tracking::load(&db).await.unwrap();
        assert_eq!(tracking.measurement_id, "G-TEST123");
        assert_eq!(tracking.linker_domains, vec!["shop.test", "store.test"]);
        assert!(tracking.not_found_tracking);

        // A value that is not a measurement ID is refused, and the saved one stays.
        let csrf = token(&client).await;
        let refused = admin_post(
            &client,
            "/mc-admin/seo-google/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("measurement_id", "UA-1234-1"),
                ("linker_domains", "shop.test"),
            ],
        )
        .await;
        assert_ne!(refused.status(), Status::SeeOther);
        let record = get_option(&db, OPTION)
            .await
            .unwrap()
            .expect("the record is saved");
        assert_eq!(record["measurement_id"], "G-TEST123");

        // An empty ID turns the tag off (and the 404 option off when it is not sent).
        let csrf = token(&client).await;
        let off = admin_post(
            &client,
            "/mc-admin/seo-google/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("measurement_id", ""),
            ],
        )
        .await;
        assert_eq!(off.status(), Status::SeeOther);
        let tracking = Tracking::load(&db).await.unwrap();
        assert_eq!(tracking.measurement_id, "");
        assert_eq!(tracking.snippet(true), "");
    });
}
