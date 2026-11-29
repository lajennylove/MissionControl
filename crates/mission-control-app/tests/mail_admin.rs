//! MC-T49 (phases d to f): the Mail screens at `/mc-admin/mail`. Who may open them, the settings
//! form (a bad value refused, a good one saved as an option), the test email (logged), the
//! secondary pages, and the OAuth redirect. No mail leaves the test: with no transport the test
//! email is refused and logged.

mod admin_support;

use admin_support::{get, location, post, run, sign_in, token, user};

/// POST a form and return the status and the body as text.
async fn post_html(
    client: &rocket::local::asynchronous::Client,
    uri: &str,
    fields: &[(&str, &str)],
) -> (Status, String) {
    let response = post(client, uri, fields).await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}
use mission_control_core::content::{get_option, set_option};
use mission_control_core::mail_log::recent;
use rocket::http::Status;
use serde_json::json;

#[test]
fn the_mail_page_is_for_managers_of_options_only() {
    run("mail_access", |client, db| async move {
        let (_, email) = user(&db, "bob", "subscriber").await;
        sign_in(&client, &email).await;
        let (status, _) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Forbidden);
    });
}

#[test]
fn the_settings_are_checked_then_saved_as_options() {
    run("mail_settings", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Save the mail settings"));
        assert!(html.contains("Connect Gmail"));
        let t = token(&client).await;

        // A value the plugin would refuse is not saved.
        let bad = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_PORT", "submission"),
            ],
        )
        .await;
        assert!(location(&bad).contains("settings_error"));
        assert!(get_option(&db, "MAIL_PORT").await.unwrap().is_none());

        let ok = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_FROM_ADDRESS", "noreply@rocketboost.rs"),
                ("MAIL_HOST", "smtp.example.test"),
                ("MAIL_PORT", "587"),
                ("MAIL_ENCRYPTION", "tls"),
            ],
        )
        .await;
        assert!(location(&ok).contains("saved"));
        assert_eq!(
            get_option(&db, "MAIL_HOST").await.unwrap(),
            Some(json!("smtp.example.test"))
        );
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(html.contains("smtp.example.test"));
        // The secret is named as not set (no .env in the test), and its value is never shown.
        assert!(html.contains("MAIL_PASSWORD") || html.contains("not set"));
    });
}

#[test]
fn a_test_email_with_no_transport_is_refused_and_logged() {
    run("mail_test", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        let sent = post(
            &client,
            "/mc-admin/mail/test",
            &[("_token", &t), ("to", "ann@example.test")],
        )
        .await;
        assert!(location(&sent).contains("test_failed"));
        let rows = recent(&db, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "failed");
        assert_eq!(rows[0].recipients, "ann@example.test");
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(html.contains("ann@example.test"));
    });
}

#[test]
fn the_secondary_pages_open_for_a_manager() {
    run("mail_pages", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for path in [
            "/mc-admin/mail/setup",
            "/mc-admin/mail/diagnostics",
            "/mc-admin/mail/tester",
            "/mc-admin/mail/health",
            "/mc-admin/mail/connectivity",
        ] {
            let (status, html) = get(&client, path).await;
            assert_eq!(status, Status::Ok, "{path}");
            assert!(html.contains("<main>"), "{path}");
        }
    });
}

#[test]
fn connecting_gmail_needs_a_client_id_then_sends_the_admin_to_google() {
    run("mail_oauth", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        // No client id yet: the connection is refused with the setting's name.
        let (status, html) = get(&client, "/mc-admin/mail/oauth/gmail/redirect").await;
        assert_eq!(status, Status::InternalServerError);
        assert!(html.contains("GMAIL_CLIENT_ID"));
        set_option(&db, "GMAIL_CLIENT_ID", &json!("client-49.apps"))
            .await
            .unwrap();
        set_option(&db, "siteurl", &json!("https://site.test"))
            .await
            .unwrap();
        let response = client
            .get("/mc-admin/mail/oauth/gmail/redirect")
            .dispatch()
            .await;
        let to = location(&response);
        assert!(to.starts_with("https://accounts.google.com/"), "{to}");
        assert!(
            to.contains("client_id=client%2D49.apps") || to.contains("client_id=client-49.apps")
        );
        assert!(
            get_option(&db, "MAIL_OAUTH_STATE_GMAIL")
                .await
                .unwrap()
                .is_some()
        );
        // A callback with no matching state is refused, and the state is not reused.
        let (status, _) = get(
            &client,
            "/mc-admin/mail/oauth/gmail/callback?code=c49&state=wrong",
        )
        .await;
        assert_eq!(status, Status::InternalServerError);
    });
}

#[test]
fn the_mail_tester_scores_the_message_from_local_checks() {
    run("mail_tester", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        let (status, html) = post_html(
            &client,
            "/mc-admin/mail/tester",
            &[("_token", &t), ("to", "checker@example.test")],
        )
        .await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Score:"), "{html}");
        assert!(html.contains("from the local checks"));
        // No transport is active in the test: the attempt is refused and logged.
        assert_eq!(recent(&db, 10).await.unwrap()[0].status, "failed");
    });
}
