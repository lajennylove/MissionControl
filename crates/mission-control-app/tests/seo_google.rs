//! Google for SEO (SEOPress PRO features 4 and 16, task MC-T17f): one Google connection, made with
//! the Mail plugin's OAuth pattern (the admin is sent to Google, the code comes back to the
//! callback, the state is checked, and the refresh token is kept sealed). With it, the Search
//! Console clicks and impressions of the pages, and the index status of a page, are read. The
//! Google APIs are fake local endpoints here; the owner connects a real account later.

mod seo_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use mission_control_core::content::get_option;
use mission_control_core::seo::google::{self, Config};
use seo_support::Site;

/// A local server: each request whose path starts with a route's prefix gets its body. Returns
/// the server's base address and each request's path and `Authorization` header.
fn fake_google(routes: Vec<(&'static str, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut request_line = String::new();
            let _ = reader.read_line(&mut request_line);
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_owned();
            let mut auth = String::new();
            let mut length = 0_usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if lower.starts_with("authorization:") {
                    auth = line["authorization:".len()..].trim().to_owned();
                }
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut payload = vec![0_u8; length];
            let _ = reader.read_exact(&mut payload);
            records
                .lock()
                .expect("records")
                .push(format!("{path} {auth}"));
            let (status, body) = routes
                .iter()
                .find(|(prefix, _)| path.starts_with(prefix))
                .map_or(("404 Not Found", "{}"), |(_, body)| ("200 OK", *body));
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://{address}"), seen)
}

const TOKENS: &str = r#"{"access_token":"ya29.access-token","refresh_token":"1//refresh-secret-abc","expires_in":3600}"#;

const SEARCH: &str = r#"{"rows":[{"keys":["https://example.test/rust-toolchains/"],"clicks":12,"impressions":340,"ctr":0.035,"position":4.2},{"keys":["https://example.test/"],"clicks":3,"impressions":50,"ctr":0.06,"position":8.0}]}"#;

const INSPECTION: &str = r#"{"inspectionResult":{"indexStatusResult":{"verdict":"PASS","coverageState":"Submitted and indexed","lastCrawlTime":"2026-11-20T10:00:00Z"}}}"#;

fn config(base: &str, token_url: &str) -> Config {
    Config {
        client_id: "client-id.apps".to_owned(),
        client_secret: "client-secret".to_owned(),
        token_url: token_url.to_owned(),
        api_base: base.to_owned(),
        inspect_base: base.to_owned(),
        analytics_base: base.to_owned(),
        site_secret: "test-only-site-secret".to_owned(),
    }
}

const ANALYTICS: &str = r#"{"rows":[{"dimensionValues":[{"value":"/rust-toolchains/"}],"metricValues":[{"value":"40"},{"value":"25"},{"value":"60"}]},{"dimensionValues":[{"value":"/"}],"metricValues":[{"value":"10"},{"value":"8"},{"value":"12"}]}],"totals":[{"metricValues":[{"value":"50"},{"value":"30"},{"value":"72"}]}]}"#;

#[rocket::async_test]
async fn analytics_totals_and_top_pages_come_from_the_data_api() {
    let site = Site::new().await;
    let db = site.db();
    let redirect = "https://example.test/mc-admin/seo-google/callback";
    let begun = google::begin(db, redirect).await.unwrap();
    let (base, seen) = fake_google(vec![("/token", TOKENS), ("/v1beta/properties/", ANALYTICS)]);
    let cfg = config(&base, &format!("{base}/token"));
    google::finish(db, &cfg, "code-1", &begun.state, redirect)
        .await
        .unwrap();

    let report = google::analytics_report(db, &cfg, "123456789", 28)
        .await
        .unwrap();
    assert_eq!(
        (report.sessions, report.users, report.page_views),
        (50, 30, 72)
    );
    assert_eq!(report.pages.len(), 2);
    assert_eq!(report.pages[0].path, "/rust-toolchains/");
    assert_eq!(report.pages[0].page_views, 60);

    // The property is a number: anything else is refused before a call is made.
    assert!(
        google::analytics_report(db, &cfg, "properties/1", 28)
            .await
            .is_err()
    );

    let records = seen.lock().unwrap().clone();
    assert!(
        records
            .iter()
            .any(|r| r.starts_with("/v1beta/properties/123456789:runReport")
                && r.contains("Bearer ya29.access-token")),
        "{records:?}"
    );
}

#[rocket::async_test]
async fn the_connection_checks_its_state_and_keeps_the_refresh_token_sealed() {
    let site = Site::new().await;
    let db = site.db();
    let redirect = "https://example.test/mc-admin/seo-google/callback";
    let begun = google::begin(db, redirect).await.unwrap();
    assert!(
        begun
            .url
            .starts_with("https://accounts.google.com/o/oauth2/v2/auth?")
    );
    assert!(begun.url.contains("webmasters.readonly") && begun.url.contains("analytics.readonly"));
    assert!(begun.url.contains(&format!("state={}", begun.state)));
    assert!(begun.url.contains("access_type=offline"));

    let (base, _seen) = fake_google(vec![("/token", TOKENS)]);
    let cfg = config(&base, &format!("{base}/token"));
    let refused = google::finish(db, &cfg, "code-1", "another-state", redirect).await;
    assert!(refused.is_err(), "a callback with another state is refused");
    google::finish(db, &cfg, "code-1", &begun.state, redirect)
        .await
        .unwrap();
    assert!(google::connected(db).await.unwrap());
    let stored = get_option(db, google::REFRESH_OPTION)
        .await
        .unwrap()
        .unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(stored.starts_with("enc:v1:") && !stored.contains("refresh-secret"));
    // The state is used once.
    assert!(
        google::finish(db, &cfg, "code-2", &begun.state, redirect)
            .await
            .is_err()
    );
}

#[rocket::async_test]
async fn search_console_pages_and_the_index_status_come_from_the_api() {
    let site = Site::new().await;
    let db = site.db();
    let redirect = "https://example.test/mc-admin/seo-google/callback";
    let begun = google::begin(db, redirect).await.unwrap();
    let (base, seen) = fake_google(vec![
        ("/token", TOKENS),
        ("/webmasters/v3/sites/", SEARCH),
        ("/v1/urlInspection/index:inspect", INSPECTION),
    ]);
    let cfg = config(&base, &format!("{base}/token"));
    google::finish(db, &cfg, "code-1", &begun.state, redirect)
        .await
        .unwrap();

    let rows = google::search_pages(db, &cfg, "https://example.test/", 28)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].page, "https://example.test/rust-toolchains/");
    assert_eq!((rows[0].clicks, rows[0].impressions), (12, 340));
    assert!((rows[0].position - 4.2).abs() < 0.001);

    let verdict = google::index_status(
        db,
        &cfg,
        "https://example.test/",
        "https://example.test/rust-toolchains/",
    )
    .await
    .unwrap();
    assert_eq!(verdict, "Submitted and indexed");

    let records = seen.lock().unwrap().clone();
    assert!(
        records
            .iter()
            .any(|r| r.contains("/webmasters/v3/sites/") && r.contains("Bearer ya29.access-token")),
        "{records:?}"
    );
}

#[rocket::async_test]
async fn the_client_secret_is_entered_in_the_dashboard_and_kept_sealed() {
    let site = Site::new().await;
    let db = site.db();
    let secret = "google-client-secret-9f2k";
    google::save_client_secret(db, secret, "test-only-site-secret")
        .await
        .unwrap();
    let stored = get_option(db, google::CLIENT_SECRET_OPTION)
        .await
        .unwrap()
        .unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(
        stored.starts_with("enc:v1:") && !stored.contains("9f2k"),
        "{stored}"
    );
    let cfg = google::config(db, "test-only-site-secret").await.unwrap();
    assert_eq!(cfg.client_secret, secret);
    // Without the site secret the saved secret does not open, and nothing is read.
    let closed = google::config(db, "another-site-secret").await.unwrap();
    assert!(closed.client_secret.is_empty());
    // Nothing is saved without a site secret.
    assert!(google::save_client_secret(db, secret, "").await.is_err());
}
