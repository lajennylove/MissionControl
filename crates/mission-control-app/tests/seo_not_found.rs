//! 404 monitoring and automatic redirects (SEOPress PRO feature 7, task MC-T17b): the addresses
//! that answer 404 are logged once each with a counter, a logged address becomes a redirect with
//! one click, an optional automatic redirect catches every 404, and an optional email tells the
//! owner about a new address through the app's mailer.

mod admin_support;
mod seo_support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use admin_support::{choose_theme, get as admin_get, post, run, sidebar, sign_in, token, user};
use mission_control::AppOptions;
use mission_control_core::content::set_option;
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::mail::{MAIL_TRANSPORT, MailMessage, MailTransport};
use mission_control_core::seo::not_found::{self, OPTION};
use mission_control_core::seo::redirects;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use seo_support::{Site, get};
use serde_json::json;

async fn visit(client: &Client, uri: &str) -> (Status, Option<String>) {
    let response = client.get(uri.to_owned()).dispatch().await;
    (
        response.status(),
        response.headers().get_one("Location").map(str::to_owned),
    )
}

#[rocket::async_test]
async fn a_404_is_logged_once_and_counted() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    for _ in 0..3 {
        assert_eq!(get(&client, "/missing/page/").await.0, Status::NotFound);
    }
    assert_eq!(get(&client, "/other?x=1").await.0, Status::NotFound);
    let logged = not_found::all(site.db()).await.unwrap();
    assert_eq!(logged.len(), 2, "{logged:?}");
    let missing = logged.iter().find(|l| l.url == "/missing/page/").unwrap();
    assert_eq!(missing.hits, 3);
    assert!(logged.iter().any(|l| l.url == "/other?x=1"));
    // A page that exists is not logged, and logging can be switched off.
    site.post("post", "Real", "real", 1).await;
    assert_eq!(get(&client, "/real/").await.0, Status::Ok);
    assert_eq!(not_found::all(site.db()).await.unwrap().len(), 2);
    set_option(site.db(), OPTION, &json!({"log": false}))
        .await
        .unwrap();
    get(&client, "/never-logged/").await;
    assert_eq!(not_found::all(site.db()).await.unwrap().len(), 2);
}

#[rocket::async_test]
async fn the_log_keeps_the_newest_addresses() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    set_option(site.db(), OPTION, &json!({"max_logs": 2}))
        .await
        .unwrap();
    for uri in ["/a1/", "/a2/", "/a3/"] {
        get(&client, uri).await;
    }
    let logged = not_found::all(site.db()).await.unwrap();
    assert_eq!(logged.len(), 2);
    assert!(logged.iter().all(|l| l.url != "/a1/"), "{logged:?}");
}

#[rocket::async_test]
async fn a_logged_404_becomes_a_redirect() {
    let site = Site::new().await;
    site.post("post", "Target", "target", 1).await;
    let client = site.client(Vec::new()).await;
    assert_eq!(visit(&client, "/old-name/").await.0, Status::NotFound);
    let entry = not_found::all(site.db()).await.unwrap().remove(0);
    not_found::set_target(site.db(), entry.id, "/target/")
        .await
        .unwrap();
    let made = not_found::make_redirect(site.db(), entry.id)
        .await
        .unwrap()
        .expect("a redirect is made");
    let rule = redirects::find(site.db(), made).await.unwrap().unwrap();
    assert_eq!((rule.source.as_str(), rule.status), ("/old-name/", 301));
    assert_eq!(rule.category, "404");
    // The address leaves the log, and visitors are sent on.
    assert!(not_found::all(site.db()).await.unwrap().is_empty());
    let (status, to) = visit(&client, "/old-name/").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/target/"));
    // Still no 404 to log for it.
    assert!(not_found::all(site.db()).await.unwrap().is_empty());
    // Asking again for a vanished entry says so.
    assert!(
        not_found::make_redirect(site.db(), entry.id)
            .await
            .unwrap()
            .is_err()
    );
}

#[rocket::async_test]
async fn the_automatic_redirect_catches_every_404() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    set_option(
        site.db(),
        OPTION,
        &json!({"auto_redirect": "custom", "auto_target": "/start/", "auto_status": 302}),
    )
    .await
    .unwrap();
    let (status, to) = visit(&client, "/lost/").await;
    assert_eq!(status, Status::Found);
    assert_eq!(to.as_deref(), Some("https://example.test/start/"));
    set_option(site.db(), OPTION, &json!({"auto_redirect": "home"}))
        .await
        .unwrap();
    let (status, to) = visit(&client, "/lost-too/").await;
    assert_eq!(status, Status::MovedPermanently);
    assert_eq!(to.as_deref(), Some("https://example.test/"));
    // They are logged all the same.
    assert_eq!(not_found::all(site.db()).await.unwrap().len(), 2);
}

/// A fake mail transport: it keeps each message it is given and answers with an id, as a mail
/// plugin does. Returns what it kept.
fn recording_transport(client: &Client) -> Arc<Mutex<Vec<MailMessage>>> {
    let hooks = Arc::clone(
        client
            .rocket()
            .state::<Arc<Hooks>>()
            .expect("hooks are managed"),
    );
    let sent: Arc<Mutex<Vec<MailMessage>>> = Arc::default();
    let seen = Arc::clone(&sent);
    hooks.add_filter(
        MAIL_TRANSPORT,
        10,
        Owner::Core,
        move |mut transport: MailTransport| {
            let mut seen = seen.lock().unwrap();
            seen.push(transport.message.clone());
            transport.id = Some(format!("fake-{}", seen.len()));
            transport
        },
    );
    sent
}

#[rocket::async_test]
async fn a_new_404_is_emailed_through_the_mail_transport_at_most_once_in_a_while() {
    let site = Site::new().await;
    let client = site.client_with(AppOptions::default()).await;
    let sent = recording_transport(&client);
    // Off by default.
    get(&client, "/quiet/").await;
    tokio_sleep().await;
    assert!(sent.lock().unwrap().is_empty());
    set_option(
        site.db(),
        OPTION,
        &json!({"notify": true, "notify_email": "owner@example.test"}),
    )
    .await
    .unwrap();
    get(&client, "/loud/").await;
    for _ in 0..40 {
        if !sent.lock().unwrap().is_empty() {
            break;
        }
        tokio_sleep().await;
    }
    let mails = sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].to, ["owner@example.test"]);
    assert!(mails[0].subject.contains("Test Site") && mails[0].subject.contains("/loud/"));
    let text = mails[0].text.clone().unwrap_or_default();
    assert!(text.contains("https://example.test/loud/"), "{text}");
    // A second new address within the interval is logged, not emailed.
    get(&client, "/louder/").await;
    tokio_sleep().await;
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert_eq!(not_found::all(site.db()).await.unwrap().len(), 3);
}

async fn tokio_sleep() {
    rocket::tokio::time::sleep(Duration::from_millis(100)).await;
}

#[test]
fn the_screens_render_in_both_themes_and_the_action_makes_a_redirect() {
    run("seo_404", |client, db| async move {
        let (_, admin) = user(&db, "seo404", "administrator").await;
        sign_in(&client, &admin).await;
        // A 404 to review.
        assert_eq!(visit(&client, "/gone-away/").await.0, Status::NotFound);
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-404").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(
                html.contains("/gone-away/") && html.contains("404 errors"),
                "{theme}"
            );
            assert!(
                html.contains("actions/redirect"),
                "{theme}: the one-click action"
            );
            assert!(
                sidebar(&html).contains("/mc-admin/seo-404"),
                "{theme}: sidebar"
            );
            let (status, _) = admin_get(&client, "/mc-admin/seo-404/new").await;
            assert_ne!(status, Status::Ok, "{theme}: no New screen");
            let (status, html2) = admin_get(&client, "/mc-admin/seo-redirect-tools/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html2}");
            for name in ["log_404", "auto_404", "notify_404", "notify_404_email"] {
                assert!(
                    html2.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
        }
        // Save the settings.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-redirect-tools/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("log_404", "1"),
                ("max_404", "50"),
                ("auto_404", "off"),
                ("auto_404_status", "301"),
                ("notify_404", "1"),
                ("notify_404_email", "boss@example.test"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let settings = not_found::Settings::load(&db).await.unwrap();
        assert!(settings.notify && settings.log);
        assert_eq!(
            (settings.max_logs, settings.notify_email.as_str()),
            (50, "boss@example.test")
        );
        // A bad email is refused.
        let response = post(
            &client,
            "/mc-admin/seo-redirect-tools/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("log_404", "1"),
                ("notify_404_email", "not-an-email"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
        // Type a target, then press Redirect.
        let entry = not_found::all(&db).await.unwrap().remove(0);
        let response = post(
            &client,
            &format!("/mc-admin/seo-404/{}", entry.id),
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("redirect_to", "/somewhere/"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let response = post(
            &client,
            &format!("/mc-admin/seo-404/{}/actions/redirect", entry.id),
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let rules = redirects::all(&db).await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].target, "/somewhere/");
        assert!(not_found::all(&db).await.unwrap().is_empty());
    });
}
