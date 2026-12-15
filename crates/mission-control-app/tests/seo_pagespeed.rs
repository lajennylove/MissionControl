//! PageSpeed reports (SEOPress PRO feature 18, task MC-T17c-speed): a page is tested with the
//! PageSpeed Insights API, its performance score and Core Web Vitals lab metrics are kept, and
//! SEO > PageSpeed lists them. The API is a fake endpoint here (a local server answers with a
//! fixed Lighthouse result); the Google key is sealed in the database as the Mail plugin seals
//! its keys, and the screen refuses a key when no site secret is set.

mod admin_support;
mod seo_support;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use admin_support::{
    choose_theme, get as admin_get, post, run_without_site_secret, sign_in, token, user,
};
use mission_control_core::seo::pagespeed;
use rocket::http::Status;
use seo_support::Site;

/// A local server that answers every request with `body` as JSON, and gives its address.
fn fake_endpoint(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    std::thread::spawn(move || {
        for stream in listener.incoming().take(8) {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}/runPagespeed")
}

const RESULT: &str = r#"{"lighthouseResult":{"categories":{"performance":{"score":0.87}},"audits":{"largest-contentful-paint":{"numericValue":2400.5},"cumulative-layout-shift":{"numericValue":0.05},"total-blocking-time":{"numericValue":180}}}}"#;

#[rocket::async_test]
async fn a_report_is_stored_and_listed_with_its_metrics() {
    let site = Site::new().await;
    let endpoint = fake_endpoint(RESULT);
    let stored = pagespeed::run_report(
        site.db(),
        &endpoint,
        None,
        "https://example.test/",
        pagespeed::Strategy::Mobile,
    )
    .await
    .unwrap();
    assert_eq!(stored.performance, 87);
    assert_eq!(stored.lcp_ms, 2401);
    assert_eq!(stored.cls_milli, 50);
    assert_eq!(stored.tbt_ms, 180);
    let listed = pagespeed::list(site.db(), 10).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].url, "https://example.test/");
    assert_eq!(listed[0].strategy, "mobile");
}

#[rocket::async_test]
async fn an_api_error_is_kept_as_the_reason_and_stores_no_scores() {
    let site = Site::new().await;
    let endpoint = fake_endpoint(r#"{"error":{"code":400,"message":"Invalid URL"}}"#);
    let error = pagespeed::run_report(
        site.db(),
        &endpoint,
        None,
        "not a url",
        pagespeed::Strategy::Desktop,
    )
    .await
    .unwrap_err();
    assert!(error.contains("Invalid URL"), "{error}");
    assert!(pagespeed::list(site.db(), 10).await.unwrap().is_empty());
}

// Release builds of Ignite refuse to start without IGNITE_SECRET_KEY, and this test needs the key
// unset. The debug run covers it, so release skips it.
#[cfg_attr(
    not(debug_assertions),
    ignore = "Ignite panics without IGNITE_SECRET_KEY in release builds; the debug run covers this"
)]
#[test]
fn the_screen_runs_a_report_in_both_themes() {
    run_without_site_secret("seo_pagespeed", |client, db| async move {
        let (_, admin) = user(&db, "speedscreen", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-pagespeed/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in ["api_key", "endpoint", "url", "strategy", "run", "report"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
        let csrf = token(&client).await;
        let endpoint = fake_endpoint(RESULT);
        let response = post(
            &client,
            "/mc-admin/seo-pagespeed/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("endpoint", &endpoint),
                ("url", "https://example.test/"),
                ("strategy", "mobile"),
                ("run", "1"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let (_, html) = admin_get(&client, "/mc-admin/seo-pagespeed/1/edit").await;
        assert!(html.contains("87"), "{html}");
        assert!(html.contains("https://example.test/"), "{html}");
        // No site secret is set in the tests, so a key is refused and nothing is stored.
        let response = post(
            &client,
            "/mc-admin/seo-pagespeed/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("api_key", "AIza-test-key-1234"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
    });
}

#[rocket::async_test]
async fn a_key_is_stored_sealed_and_opens_only_with_the_site_secret() {
    let site = Site::new().await;
    let key = "AIza-test-key-1234";
    pagespeed::save_key(site.db(), key, "test-only-site-secret")
        .await
        .unwrap();
    let stored = mission_control_core::content::get_option(site.db(), pagespeed::KEY_OPTION)
        .await
        .unwrap()
        .unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(stored.starts_with("enc:v1:"), "{stored}");
    assert!(!stored.contains(key), "the key is not stored in plain text");
    assert_eq!(
        pagespeed::read_key(site.db(), "test-only-site-secret")
            .await
            .unwrap(),
        Some(key.to_owned())
    );
    assert!(
        pagespeed::read_key(site.db(), "another-secret")
            .await
            .is_err()
    );
    assert!(pagespeed::save_key(site.db(), key, "").await.is_err());
}

/// A result with Chrome UX Report field data: LCP 2100 ms (FAST), CLS 0.07 (NEEDS_IMPROVEMENT),
/// INP 210 ms (FAST).
const FIELD_RESULT: &str = r#"{"loadingExperience":{"metrics":{"LARGEST_CONTENTFUL_PAINT_MS":{"percentile":2100,"category":"FAST"},"CUMULATIVE_LAYOUT_SHIFT_SCORE":{"percentile":7,"category":"NEEDS_IMPROVEMENT"},"INTERACTION_TO_NEXT_PAINT":{"percentile":210,"category":"FAST"}}},"lighthouseResult":{"categories":{"performance":{"score":0.9}},"audits":{"largest-contentful-paint":{"numericValue":2000},"cumulative-layout-shift":{"numericValue":0.01},"total-blocking-time":{"numericValue":50}}}}"#;

#[rocket::async_test]
async fn the_field_data_is_kept_and_a_retest_runs_each_listed_page() {
    let site = Site::new().await;
    let endpoint = fake_endpoint(FIELD_RESULT);
    let stored = pagespeed::run_report(
        site.db(),
        &endpoint,
        None,
        "https://example.test/",
        pagespeed::Strategy::Mobile,
    )
    .await
    .unwrap();
    let field = stored.field.clone().expect("the field data is read");
    assert_eq!(field.lcp_ms, 2100);
    assert_eq!(field.cls_milli, 70);
    assert_eq!(field.inp_ms, 210);
    assert_eq!(
        field.category, "NEEDS_IMPROVEMENT",
        "the worst category of the three"
    );

    pagespeed::save_settings(
        site.db(),
        &pagespeed::Settings {
            endpoint: endpoint.clone(),
            retest: true,
            urls: vec![
                "https://example.test/".to_owned(),
                "https://example.test/two".to_owned(),
            ],
        },
    )
    .await
    .unwrap();
    let ran = pagespeed::retest(site.db(), None).await.unwrap();
    assert_eq!(ran, 2);
    let listed = pagespeed::list(site.db(), 10).await.unwrap();
    assert_eq!(listed.len(), 3, "the first test and the two re-tests");
    assert!(listed.iter().filter(|r| r.url.ends_with("/two")).count() == 1);
}
