//! Task A9, through the admin in both admin themes:
//!
//! - The Discussion screen's "Allow people to submit comments on new posts" and "Allow link
//!   notifications" are the defaults of a new post's Discussion box (`get_default_post_to_edit`),
//!   which the post stores (`wp_posts.comment_status` and `ping_status`) and the REST API reads.
//! - A new Administration Email Address on the General screen is mailed a confirmation link and
//!   stays pending until the link is followed (`update_option_new_admin_email`,
//!   `wp-admin/options.php`); "Cancel request" drops it.
//!
//! The mail transport is a fake filter on the app's hooks, which keeps each message.

mod admin_support;

use std::sync::{Arc, Mutex};

use admin_support::{choose_theme, get, location, new_post, post, run, sign_in, token, user};
use mission_control_core::content::{get_option, post_discussion, set_option};
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::mail::{MAIL_TRANSPORT, MailMessage, MailTransport};
use orbit_orm::Database;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::{Value, json};

type Sent = Arc<Mutex<Vec<MailMessage>>>;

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

async fn option(db: &Database, name: &str) -> Option<Value> {
    get_option(db, name).await.expect("reads the option")
}

/// The `<input>` tag named `name` in `html`.
fn input<'a>(html: &'a str, name: &str) -> &'a str {
    let marker = format!("name=\"{name}\"");
    let mut from = 0;
    while let Some(found) = html[from..].find(&marker) {
        let at = from + found;
        from = at + marker.len();
        let open = html[..at].rfind('<').unwrap();
        let close = at + html[at..].find('>').unwrap();
        let tag = &html[open..=close];
        if tag.starts_with("<input") && !tag.contains("type=\"hidden\"") {
            return tag;
        }
    }
    panic!("no input {name} in {html}")
}

fn ticked(tag: &str) -> bool {
    tag.split(|c: char| c.is_whitespace() || c == '>')
        .any(|part| part == "checked")
}

#[test]
fn discussion_defaults_tick_a_new_posts_boxes_in_both_themes() {
    run("settings_effects_discussion", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["wordpress", "ignite"] {
            choose_theme(&client, theme).await;

            // WordPress installs both defaults as `open`.
            set_option(&db, "default_comment_status", &json!("open"))
                .await
                .unwrap();
            set_option(&db, "default_ping_status", &json!("open"))
                .await
                .unwrap();
            let (status, html) = get(&client, "/mc-admin/post/new").await;
            assert_eq!(status, Status::Ok);
            assert!(html.contains("Allow comments"), "{theme}: {html}");
            assert!(ticked(input(&html, "comment_status")), "{theme}");
            assert!(ticked(input(&html, "ping_status")), "{theme}");
            // A page's boxes: comments always start closed, and pages have no trackbacks.
            let (_, page) = get(&client, "/mc-admin/page/new").await;
            assert!(!ticked(input(&page, "comment_status")), "{theme}");
            assert!(!page.contains("name=\"ping_status\""), "{theme}");

            // The Discussion screen turns them off: the boxes start unticked.
            let csrf = token(&client).await;
            let (_, discussion) = get(&client, "/mc-admin/options-discussion/1/edit").await;
            assert!(discussion.contains("Allow people to submit comments on new posts"));
            let response = post(
                &client,
                "/mc-admin/options-discussion/1",
                &[
                    ("_token", &csrf),
                    ("default_pingback_flag", "on"),
                    ("require_name_email", "on"),
                    ("close_comments_days_old", "14"),
                    ("thread_comments_depth", "5"),
                    ("comments_per_page", "50"),
                    ("default_comments_page", "newest"),
                    ("comment_order", "asc"),
                    ("comment_max_links", "2"),
                    ("avatar_rating", "G"),
                    ("avatar_default", "mystery"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");
            drop(response);
            assert_eq!(
                option(&db, "default_comment_status").await,
                Some(json!("closed"))
            );
            let (_, html) = get(&client, "/mc-admin/post/new").await;
            assert!(!ticked(input(&html, "comment_status")), "{theme}");
            assert!(!ticked(input(&html, "ping_status")), "{theme}");

            // A post saved as the box was left is closed; one ticked is open, and its edit form
            // shows it.
            let closed = new_post(&client, "post", &[("title", "Closed")]).await;
            let read = post_discussion(&db, closed).await.unwrap().unwrap();
            assert_eq!(read.comment_status, "closed");
            let open = new_post(
                &client,
                "post",
                &[("title", "Open"), ("comment_status", "on")],
            )
            .await;
            let read = post_discussion(&db, open).await.unwrap().unwrap();
            assert_eq!(
                (read.comment_status.as_str(), read.ping_status.as_str()),
                ("open", "closed")
            );
            let (_, edit) = get(&client, &format!("/mc-admin/post/{open}/edit")).await;
            assert!(ticked(input(&edit, "comment_status")), "{theme}");
            assert!(!ticked(input(&edit, "ping_status")), "{theme}");
        }
    });
}

#[test]
fn a_new_admin_email_is_confirmed_from_the_link_mailed_to_it_in_both_themes() {
    run("settings_effects_admin_email", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        for (name, value) in [
            ("blogname", "Mail Site"),
            ("home", "https://example.test"),
            ("siteurl", "https://example.test"),
        ] {
            set_option(&db, name, &json!(value)).await.unwrap();
        }
        let sent = recording_transport(&client);
        let general = "/mc-admin/options-general/1/edit";
        for (theme, old, new) in [
            ("wordpress", "owner@example.test", "new@example.test"),
            ("ignite", "new@example.test", "third@example.test"),
        ] {
            choose_theme(&client, theme).await;
            set_option(&db, "admin_email", &json!(old)).await.unwrap();
            let (_, html) = get(&client, general).await;
            assert!(
                html.contains("If you change this, an email will be sent to your new address"),
                "{theme}: {html}"
            );
            assert!(!html.contains("pending change"), "{theme}");

            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/options-general/1",
                &[
                    ("_token", &csrf),
                    ("blogname", "Mail Site"),
                    ("siteurl", "https://example.test"),
                    ("home", "https://example.test"),
                    ("admin_email", new),
                    ("timezone_string", "UTC+0"),
                    ("date_format", "F j, Y"),
                    ("date_format_custom", "F j, Y"),
                    ("time_format", "g:i a"),
                    ("time_format_custom", "g:i a"),
                    ("start_of_week", "1"),
                    ("default_role", "subscriber"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");
            drop(response);

            // Not active yet: the old address stays, and the screen says what waits.
            assert_eq!(
                option(&db, "admin_email").await,
                Some(json!(old)),
                "{theme}"
            );
            assert_eq!(option(&db, "new_admin_email").await, Some(json!(new)));
            let (_, html) = get(&client, general).await;
            assert!(
                input(&html, "admin_email").contains(&format!("value=\"{old}\"")),
                "{theme}"
            );
            assert!(
                html.contains(&format!(
                    "There is a pending change of the administration email to <code>{new}</code>."
                )),
                "{theme}: {html}"
            );
            assert!(
                html.contains("The administration email address has not been updated yet."),
                "{theme}"
            );
            assert!(html.contains("Cancel request</a>"), "{theme}");

            // The mail to the new address carries the link.
            let mails = std::mem::take(&mut *sent.lock().unwrap());
            assert_eq!(mails.len(), 1, "{theme}: {mails:?}");
            assert_eq!(mails[0].to, [new]);
            assert_eq!(mails[0].subject, "[Mail Site] New Admin Email Address");
            let text = mails[0].text.clone().unwrap();
            let prefix = "https://example.test/mc-admin/options?adminhash=";
            let start = text.find(prefix).expect("the link is in the mail") + prefix.len();
            let hash: String = text[start..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .collect();

            // A wrong hash changes nothing.
            let response = client
                .get("/mc-admin/options?adminhash=00000000000000000000000000000000")
                .dispatch()
                .await;
            assert_eq!(response.status(), Status::SeeOther);
            assert_eq!(location(&response), format!("{general}?updated=false"));
            drop(response);
            assert_eq!(option(&db, "admin_email").await, Some(json!(old)));

            // The link: the new address is the admin email, and the old one is told.
            let response = client
                .get(format!("/mc-admin/options?adminhash={hash}"))
                .dispatch()
                .await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");
            let to = location(&response);
            assert_eq!(
                to,
                format!("{general}?updated=true&admin_email_updated=true")
            );
            drop(response);
            assert_eq!(
                option(&db, "admin_email").await,
                Some(json!(new)),
                "{theme}"
            );
            assert_eq!(option(&db, "new_admin_email").await, None);
            let (_, html) = get(&client, &to).await;
            assert!(
                html.contains("Administration email updated."),
                "{theme}: {html}"
            );
            assert!(!html.contains("pending change"), "{theme}");
            let mails = std::mem::take(&mut *sent.lock().unwrap());
            assert_eq!(mails.len(), 1, "{mails:?}");
            assert_eq!(mails[0].to, [old]);
            assert_eq!(mails[0].subject, "[Mail Site] Admin Email Changed");
        }

        // Cancel request: the session's token is the nonce; without it nothing is dropped.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/options-general/1",
            &[
                ("_token", &csrf),
                ("blogname", "Mail Site"),
                ("siteurl", "https://example.test"),
                ("home", "https://example.test"),
                ("admin_email", "fourth@example.test"),
                ("timezone_string", "UTC+0"),
                ("date_format", "F j, Y"),
                ("date_format_custom", "F j, Y"),
                ("time_format", "g:i a"),
                ("time_format_custom", "g:i a"),
                ("start_of_week", "1"),
                ("default_role", "subscriber"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        drop(response);
        let response = client
            .get("/mc-admin/options?dismiss=new_admin_email&_wpnonce=wrong")
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::Forbidden);
        drop(response);
        assert!(option(&db, "new_admin_email").await.is_some());
        let response = client
            .get(format!(
                "/mc-admin/options?dismiss=new_admin_email&_wpnonce={csrf}"
            ))
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::SeeOther);
        drop(response);
        assert_eq!(option(&db, "new_admin_email").await, None);
        assert_eq!(option(&db, "adminhash").await, None);
        assert_eq!(
            option(&db, "admin_email").await,
            Some(json!("third@example.test"))
        );

        // An editor may not confirm or cancel (`manage_options`).
        let (_, editor) = user(&db, "eddie", "editor").await;
        admin_support::sign_out(&client).await;
        sign_in(&client, &editor).await;
        let response = client
            .get("/mc-admin/options?adminhash=00000000000000000000000000000000")
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::Forbidden);
    });
}
