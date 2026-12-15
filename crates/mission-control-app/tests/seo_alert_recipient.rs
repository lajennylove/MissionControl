//! SEO alerts, the recipient (decided for Mission Control; see the status doc): SEO > Site audit
//! has an "alert email" field, which sets who is mailed the alerts. An address is saved; an empty
//! field turns the alerts off; anything else is refused and nothing is saved.

mod admin_support;

use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
use mission_control_core::seo::alerts;
use rocket::http::Status;

#[test]
fn the_site_audit_screen_sets_the_alert_recipient() {
    run("seo_alert_recipient", |client, db| async move {
        let (_, admin) = user(&db, "alertrecipient", "administrator").await;
        sign_in(&client, &admin).await;
        choose_theme(&client, "ignite").await;
        let (status, html) = admin_get(&client, "/mc-admin/seo-site-audit/1/edit").await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(html.contains("data-ignite-field=\"alert_email\""), "{html}");

        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-site-audit/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("alert_email", "ops@example.test"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        assert_eq!(
            alerts::recipient(&db).await.unwrap().as_deref(),
            Some("ops@example.test")
        );

        // Not an address: refused, and the saved recipient stays.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-site-audit/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("alert_email", "not an address"),
            ],
        )
        .await;
        assert_ne!(response.status(), Status::SeeOther);
        assert_eq!(
            alerts::recipient(&db).await.unwrap().as_deref(),
            Some("ops@example.test")
        );

        // An empty field turns the alerts off.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-site-audit/1",
            &[("_token", &csrf), ("_method", "PUT"), ("alert_email", "")],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        assert_eq!(alerts::recipient(&db).await.unwrap(), None);
    });
}
