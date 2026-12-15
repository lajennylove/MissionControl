//! MC-T37: the new user notices (WordPress's `wp_new_user_notification`). When an administrator
//! creates a user, the site's administrator is told that a user was created, and the new user
//! gets the account email with a password reset link. Both go through `mc_send_mail`, so the
//! active mail transport sends them. A refused save sends nothing.
//!
//! The transport is a fake filter on the app's hooks, which keeps each message it is given.

mod admin_support;

use std::sync::{Arc, Mutex};

use admin_support::{post, run, sign_in, token, user};
use mission_control_core::content::set_option;
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::mail::{MAIL_TRANSPORT, MailMessage, MailTransport};
use orbit_orm::raw;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::json;

type Sent = Arc<Mutex<Vec<MailMessage>>>;

/// The password the administrator types for the new user. No mail may contain it.
const PASSWORD: &str = "a new password 1";

/// A fake mail transport: keeps each message and answers with an id, as a mail plugin does.
fn recording_transport(client: &Client) -> Sent {
    let hooks = Arc::clone(
        client
            .rocket()
            .state::<Arc<Hooks>>()
            .expect("hooks are managed"),
    );
    let sent: Sent = Arc::default();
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

fn fields<'a>(csrf: &'a str, name: &'a str, email: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("_token", csrf),
        ("name", name),
        ("email", email),
        ("first_name", "Eddie"),
        ("last_name", "Editor"),
        ("url", ""),
        ("password", PASSWORD),
        ("role", "editor"),
    ]
}

#[test]
fn creating_a_user_mails_the_administrator_and_the_new_user_a_reset_link() {
    run("new_user_mail", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        set_option(&db, "admin_email", &json!("owner@example.test"))
            .await
            .unwrap();
        set_option(&db, "blogname", &json!("Mail Site"))
            .await
            .unwrap();
        set_option(&db, "home", &json!("https://example.test"))
            .await
            .unwrap();
        let sent = recording_transport(&client);
        let csrf = token(&client).await;

        let response = post(
            &client,
            "/mc-admin/users",
            &fields(&csrf, "eddie", "eddie@example.test"),
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "adds the user");
        drop(response);

        let mails = std::mem::take(&mut *sent.lock().unwrap());
        assert_eq!(mails.len(), 2, "{mails:?}");

        // No mail carries the password the administrator typed, as WordPress's mail never does:
        // not the subject, the text or the HTML of any of them.
        for mail in &mails {
            let body = format!(
                "{} {} {}",
                mail.subject,
                mail.text.clone().unwrap_or_default(),
                mail.html.clone().unwrap_or_default()
            );
            assert!(
                !body.contains(PASSWORD),
                "the password is in a mail: {body}"
            );
        }

        // The administrator is told a user was created (WordPress's admin notice).
        let to_admin = &mails[0];
        assert_eq!(to_admin.to, ["owner@example.test"]);
        assert_eq!(to_admin.subject, "[Mail Site] New User Registration");
        let admin_text = to_admin.text.clone().unwrap_or_default();
        assert!(
            admin_text.contains("eddie") && admin_text.contains("eddie@example.test"),
            "{admin_text}"
        );

        // The new user gets the account email with a link that sets the password.
        let to_user = &mails[1];
        assert_eq!(to_user.to, ["eddie@example.test"]);
        assert_eq!(
            to_user.subject,
            "[Mail Site] Your username and password info"
        );
        let text = to_user.text.clone().unwrap_or_default();
        let prefix = "https://example.test/mc-admin/password/reset/";
        let start = text
            .find(prefix)
            .unwrap_or_else(|| panic!("the reset link is in the mail: {text}"))
            + prefix.len();
        let rest = &text[start..];
        let (reset_token, query) = rest.split_once('?').expect("the link has the email");
        assert!(query.starts_with("email=eddie%40example.test"), "{query}");
        // The link is the one Ignite's reset page checks: its token matches the stored hash.
        let hash: String = raw::fetch_scalar(
            db.as_ref(),
            "SELECT token FROM password_reset_tokens WHERE email = ?",
            &["eddie@example.test".into()],
        )
        .await
        .unwrap();
        assert!(
            ignite_panel::ignite_core::verify_password(&hash, reset_token),
            "the link's token is the stored one"
        );

        // A refused save (the username is taken) sends nothing.
        let response = post(
            &client,
            "/mc-admin/users",
            &fields(&csrf, "eddie", "other@example.test"),
        )
        .await;
        assert_eq!(response.status(), Status::UnprocessableEntity);
        drop(response);
        assert!(sent.lock().unwrap().is_empty());
    });
}
