//! The PRO licence (SEOPress PRO feature 25, task MC-T25): a licence key is entered on SEO > PRO
//! licence and stored sealed in the database (as the Mail plugin and the PageSpeed key are). The
//! status check goes to the licence endpoint set on the screen; it is a fake server here. A valid,
//! unexpired licence unlocks the gated features (the Insights screens, feature 22); every other
//! feature is not gated.

mod admin_support;
mod seo_support;

use chrono::NaiveDate;
use mission_control_core::content::get_option;
use mission_control_core::seo::licence::{self, LicenceStatus, Settings};
use seo_support::{Site, fake_server};

const KEY: &str = "PRO-test-key-1234";
const SECRET: &str = "test-only-site-secret";
const SITE: &str = "https://example.test";

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).expect("a date")
}

#[rocket::async_test]
async fn a_valid_key_unlocks_until_its_expiry_and_the_request_carries_the_key() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = fake_server(|_| {
        (
            200,
            r#"{"status":"valid","expires_on":"2027-06-30"}"#.to_owned(),
        )
    });
    licence::save_key(db, KEY, SECRET).await.unwrap();
    licence::save_settings(
        db,
        &Settings {
            endpoint: format!("{base}/licence/check"),
            ..Settings::default()
        },
    )
    .await
    .unwrap();

    let today = day(2026, 11, 29);
    let settings = licence::check(db, SECRET, SITE, today).await.unwrap();
    assert_eq!(settings.status, Some(LicenceStatus::Valid));
    assert_eq!(settings.expires_on, Some(day(2027, 6, 30)));
    assert!(licence::unlocked(db, today).await.unwrap());
    assert!(!licence::unlocked(db, day(2027, 7, 1)).await.unwrap());

    let request = seen.lock().unwrap()[0].clone();
    assert!(request.starts_with("GET /licence/check?"), "{request}");
    assert!(request.contains(&format!("key={KEY}")), "{request}");
    assert!(request.contains("site="), "{request}");
}

#[rocket::async_test]
async fn an_expired_or_invalid_licence_leaves_the_features_locked() {
    let site = Site::new().await;
    let db = site.db();
    licence::save_key(db, KEY, SECRET).await.unwrap();
    let today = day(2026, 11, 29);
    for (body, expected) in [
        (
            r#"{"status":"expired","expires_on":"2026-01-01"}"#,
            LicenceStatus::Expired,
        ),
        (r#"{"status":"invalid"}"#, LicenceStatus::Invalid),
    ] {
        let (base, _) = fake_server(move |_| (200, body.to_owned()));
        licence::save_settings(
            db,
            &Settings {
                endpoint: format!("{base}/check"),
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        let settings = licence::check(db, SECRET, SITE, today).await.unwrap();
        assert_eq!(settings.status, Some(expected), "{body}");
        assert!(!licence::unlocked(db, today).await.unwrap(), "{body}");
    }
}

#[rocket::async_test]
async fn a_valid_status_whose_date_has_passed_is_expired() {
    let site = Site::new().await;
    let db = site.db();
    licence::save_key(db, KEY, SECRET).await.unwrap();
    let (base, _) = fake_server(|_| {
        (
            200,
            r#"{"status":"valid","expires_on":"2026-12-31"}"#.to_owned(),
        )
    });
    licence::save_settings(
        db,
        &Settings {
            endpoint: format!("{base}/check"),
            ..Settings::default()
        },
    )
    .await
    .unwrap();
    licence::check(db, SECRET, SITE, day(2026, 11, 29))
        .await
        .unwrap();
    assert!(
        licence::unlocked(db, day(2026, 12, 30)).await.unwrap(),
        "valid until the date"
    );
    assert!(
        !licence::unlocked(db, day(2027, 1, 2)).await.unwrap(),
        "locked after the date"
    );
}

#[rocket::async_test]
async fn an_unreachable_server_keeps_the_last_status_and_an_unexpected_answer_is_refused() {
    let site = Site::new().await;
    let db = site.db();
    licence::save_key(db, KEY, SECRET).await.unwrap();
    let today = day(2026, 11, 29);
    let (base, _) = fake_server(|_| {
        (
            200,
            r#"{"status":"valid","expires_on":"2027-06-30"}"#.to_owned(),
        )
    });
    licence::save_settings(
        db,
        &Settings {
            endpoint: format!("{base}/check"),
            ..Settings::default()
        },
    )
    .await
    .unwrap();
    licence::check(db, SECRET, SITE, today).await.unwrap();

    // Port 1 refuses connections: the check fails, and the stored status stays valid.
    licence::save_settings(
        db,
        &Settings {
            endpoint: "http://127.0.0.1:1/check".to_owned(),
            ..licence::load_settings(db).await.unwrap()
        },
    )
    .await
    .unwrap();
    assert!(licence::check(db, SECRET, SITE, today).await.is_err());
    assert!(licence::unlocked(db, today).await.unwrap());

    let (odd, _) = fake_server(|_| (200, "<html>not json</html>".to_owned()));
    licence::save_settings(
        db,
        &Settings {
            endpoint: format!("{odd}/check"),
            ..licence::load_settings(db).await.unwrap()
        },
    )
    .await
    .unwrap();
    assert!(licence::check(db, SECRET, SITE, today).await.is_err());
    assert!(licence::unlocked(db, today).await.unwrap());
}

#[rocket::async_test]
async fn a_check_needs_an_endpoint_and_a_saved_key() {
    let site = Site::new().await;
    let db = site.db();
    assert!(
        licence::check(db, SECRET, SITE, day(2026, 11, 29))
            .await
            .is_err()
    );
    licence::save_key(db, KEY, SECRET).await.unwrap();
    let error = licence::check(db, SECRET, SITE, day(2026, 11, 29))
        .await
        .unwrap_err();
    assert!(error.contains("endpoint"), "{error}");
    assert!(
        licence::scheduled_check(db, SECRET, day(2026, 11, 29))
            .await
            .unwrap()
            .is_none()
    );
}

#[rocket::async_test]
async fn the_key_is_sealed_and_a_new_key_locks_until_it_is_checked() {
    let site = Site::new().await;
    let db = site.db();
    licence::save_key(db, KEY, SECRET).await.unwrap();
    let stored = get_option(db, licence::KEY_OPTION).await.unwrap().unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(stored.starts_with("enc:v1:"), "{stored}");
    assert!(!stored.contains(KEY));
    assert_eq!(
        licence::read_key(db, SECRET).await.unwrap(),
        Some(KEY.to_owned())
    );
    assert!(licence::read_key(db, "another-secret").await.is_err());
    assert!(
        licence::save_key(db, KEY, "").await.is_err(),
        "no site secret, no key"
    );

    let (base, _) = fake_server(|_| (200, r#"{"status":"valid"}"#.to_owned()));
    licence::save_settings(
        db,
        &Settings {
            endpoint: format!("{base}/check"),
            ..Settings::default()
        },
    )
    .await
    .unwrap();
    let today = day(2026, 11, 29);
    licence::check(db, SECRET, SITE, today).await.unwrap();
    assert!(licence::unlocked(db, today).await.unwrap());
    licence::save_key(db, "PRO-other-key-5678", SECRET)
        .await
        .unwrap();
    assert!(
        !licence::unlocked(db, today).await.unwrap(),
        "a new key is unchecked"
    );
}

#[test]
fn the_notices_say_what_the_status_is_and_when_it_ends() {
    let today = day(2027, 6, 10);
    let valid = Settings {
        status: Some(LicenceStatus::Valid),
        expires_on: Some(day(2027, 6, 30)),
        checked_at: Some("2027-06-10 08:00:00".to_owned()),
        ..Settings::default()
    };
    let notices = licence::notices(&valid, true, today);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("expires on 2027-06-30") && n.contains("20 days")),
        "{notices:?}"
    );
    let expired = Settings {
        expires_on: Some(day(2027, 6, 1)),
        ..valid.clone()
    };
    assert!(
        licence::notices(&expired, true, today)
            .iter()
            .any(|n| n.contains("expired on 2027-06-01") && n.contains("locked"))
    );
    assert!(
        licence::notices(&Settings::default(), false, today)
            .iter()
            .any(|n| n.contains("No PRO licence key"))
    );
    assert!(
        licence::notices(&Settings::default(), true, today)
            .iter()
            .any(|n| n.contains("not been checked"))
    );
}

#[test]
fn the_server_answers_are_read_and_others_are_refused() {
    assert_eq!(
        licence::parse_response(r#"{"status":"valid","expires_on":"2027-01-01"}"#),
        Ok((LicenceStatus::Valid, Some(day(2027, 1, 1))))
    );
    assert_eq!(
        licence::parse_response(r#"{"status":"expired"}"#),
        Ok((LicenceStatus::Expired, None))
    );
    assert!(licence::parse_response(r#"{"status":"maybe"}"#).is_err());
    assert!(licence::parse_response(r#"{"status":"valid","expires_on":"soon"}"#).is_err());
    assert!(licence::parse_response("").is_err());
}

#[test]
fn the_licence_screen_shows_its_fields_and_refuses_a_key_without_a_site_secret() {
    use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
    use rocket::http::Status;

    run("seo_licence", |client, db| async move {
        let (_, admin) = user(&db, "licencescreen", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-licence/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in ["api_key", "endpoint", "check", "notices"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
        let csrf = token(&client).await;
        // No site secret is set in the tests, so a key is refused and nothing is stored.
        let response = post(
            &client,
            "/mc-admin/seo-licence/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("api_key", "PRO-test-key-1234"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
    });
}
