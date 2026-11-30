//! SEO > Google (SEOPress PRO's Search Console and Analytics, features 4 and 16, task
//! MC-T17f-screen): the connection's callback checks the state and keeps the token; the screen
//! shows the connection and runs the Search Console report and the index check. The Google
//! endpoints are local fakes, set in the options the screen reads (for a proxy or a test).

mod admin_support;
mod seo_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
use mission_control_core::content::set_option;
use mission_control_core::seo::google;
use rocket::http::Status;
use serde_json::json;

/// A local server that answers every request with `body`.
fn fake(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut length = 0_usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut payload = vec![0_u8; length];
            let _ = reader.read_exact(&mut payload);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}")
}

#[test]
fn the_callback_connects_and_the_screen_reports_in_both_themes() {
    run("seo_google_screen", |client, db| async move {
        let (_, admin) = user(&db, "googlescreen", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-google/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in [
                "client_id",
                "status",
                "site_url",
                "days",
                "report_now",
                "pages",
                "inspect_url",
                "verdict",
                "ga_property",
                "ga_report_now",
                "ga_summary",
                "ga_pages",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }

        // The callback refuses a state that was not started here, and keeps nothing.
        let (status, _) =
            admin_get(&client, "/mc-admin/seo-google/callback?code=abc&state=nope").await;
        assert_ne!(status, Status::Ok);
        assert!(!google::connected(&db).await.unwrap());

        // A connection started on the screen, then its callback with the state Google returns.
        let token_url = fake(r#"{"access_token":"ya29.a","refresh_token":"1//refresh-screen"}"#);
        set_option(
            &db,
            "mc_google_token_url",
            &json!(format!("{token_url}/token")),
        )
        .await
        .unwrap();
        set_option(&db, google::CLIENT_ID_OPTION, &json!("client-id.apps"))
            .await
            .unwrap();
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-google/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("client_id", "client-id.apps"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        // The client secret is kept sealed with the site secret, and only when one is set.
        let site_secret = std::env::var("IGNITE_SECRET_KEY").unwrap_or_default();
        if !site_secret.is_empty() {
            google::save_client_secret(&db, "client-secret-screen", &site_secret)
                .await
                .unwrap();
        }
        let begun = google::begin(&db, "https://example.test/mc-admin/seo-google/callback")
            .await
            .unwrap();
        let (status, html) = admin_get(
            &client,
            &format!(
                "/mc-admin/seo-google/callback?code=abc&state={}",
                begun.state
            ),
        )
        .await;
        // The token is kept only with a site secret: without IGNITE_SECRET_KEY the callback says
        // so and keeps nothing (the success path is tested in seo_google with a secret).
        let secret_set = std::env::var("IGNITE_SECRET_KEY").is_ok_and(|v| !v.is_empty());
        if secret_set {
            assert_eq!(status, Status::Ok, "{html}");
            assert!(google::connected(&db).await.unwrap());
        } else {
            assert_eq!(status, Status::BadRequest, "{html}");
            assert!(html.contains("IGNITE_SECRET_KEY"), "{html}");
            assert!(!google::connected(&db).await.unwrap());
        }
    });
}
