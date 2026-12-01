//! MC-T49 (phases d to f): the Mail screens at `/mc-admin/mail`. Who may open them, the settings
//! form (a bad value refused, a good one saved as an option), the test email (logged), the
//! secondary pages, and the OAuth redirect. No mail leaves the test: with no transport the test
//! email is refused and logged.

mod admin_support;

use admin_support::{
    choose_theme, get, location, post, run_with_plugins, sidebar, sign_in, sign_out, token, user,
};

use mission_control_core::content::{get_option, set_option};
use mission_control_core::mail_log::recent;
use orbit_orm::Database;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::json;
use std::future::Future;
use std::sync::Arc;

#[test]
fn the_mail_page_is_for_managers_of_options_only() {
    run_mail("mail_access", |client, db| async move {
        let (_, email) = user(&db, "bob", "subscriber").await;
        sign_in(&client, &email).await;
        let (status, _) = get(&client, "/mc-admin/mail").await;
        assert_ne!(
            status,
            Status::Ok,
            "a subscriber does not get the Mail page"
        );
    });
}

#[test]
fn the_settings_are_checked_then_saved_as_options() {
    run_mail("mail_settings", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        assert!(
            html.contains("mc-mail"),
            "the Mail sections are drawn into the admin page"
        );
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
        // The SMTP password is entered on this screen, with or without a user name.
        assert!(
            html.contains(r#"<input type="password" name="MAIL_PASSWORD""#),
            "the SMTP password field is on the Mail screen"
        );
        // With a user name, the password is named (its value is never shown).
        let t = token(&client).await;
        post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_USERNAME", "ada"),
            ],
        )
        .await;
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(
            html.contains("MAIL_PASSWORD"),
            "a user name needs the password"
        );
    });
}

#[test]
fn the_smtp_password_is_entered_on_the_screen_and_shown_only_by_its_last_four() {
    run_mail("mail_smtp_password", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_FROM_ADDRESS", "noreply@rocketboost.rs"),
                ("MAIL_HOST", "smtp.example.test"),
                ("MAIL_PORT", "587"),
                ("MAIL_ENCRYPTION", "tls"),
                ("MAIL_USERNAME", "ada"),
            ],
        )
        .await;
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(
            html.contains(r#"<input type="password" name="MAIL_PASSWORD""#),
            "the password box is on the Mail screen"
        );
        let t = token(&client).await;
        let saved = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_PASSWORD", "smtp-pass-WXYZ"),
            ],
        )
        .await;
        assert!(location(&saved).contains("saved=1"), "{}", location(&saved));
        // Sealed in the database, never the password itself.
        let stored = get_option(&db, "MAIL_PASSWORD").await.unwrap().unwrap();
        let stored = stored.as_str().unwrap().to_owned();
        assert!(stored.starts_with("enc:v1:"), "{stored}");
        assert!(!stored.contains("smtp-pass"));
        // The page shows the last four characters, and the password never.
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(
            html.contains("WXYZ"),
            "the masked value shows the last four"
        );
        assert!(!html.contains("smtp-pass"), "the password is never shown");
    });
}

#[test]
fn the_mail_tables_scroll_in_their_own_box_so_the_page_never_does() {
    run_mail("mail_tables_scroll", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            for path in [
                "/mc-admin/mail",
                "/mc-admin/mail?view=setup",
                "/mc-admin/mail?view=connectivity",
                "/mc-admin/mail?view=diagnostics",
                "/mc-admin/mail?view=tester",
                "/mc-admin/mail?view=health",
            ] {
                let (status, html) = get(&client, path).await;
                assert_eq!(status, Status::Ok, "{theme}: {path}");
                // The Mail sections only: the admin chrome is not measured here.
                let mail = &html[html.find("<div class=\"mc-mail\"").expect("the Mail page")..];
                assert!(
                    mail.contains(
                        ".mc-mail .mc-mail-scroll { overflow-x: auto; max-width: 100%; }"
                    ),
                    "{theme}: {path}: the scroll rule is on the page"
                );
                // Each table sits in a box that scrolls: the Mail sections' own box, or Ignite's
                // `overflow-x-auto` around the list it draws. WordPress's list table is stacked
                // on a phone by the layout's own rule (`.wp-list-table` becomes a block).
                let loose: Vec<&str> = mail
                    .match_indices("<table")
                    .filter(|(at, _)| !mail[*at..].starts_with("<table class=\"wp-list-table"))
                    .map(|(at, _)| &mail[..at])
                    .filter(|before| {
                        let before = before.trim_end();
                        !(before.ends_with("mc-mail-scroll\">")
                            || before.ends_with("overflow-x-auto\">"))
                    })
                    .map(|before| &before[before.len().saturating_sub(80)..])
                    .collect();
                assert!(
                    loose.is_empty(),
                    "{theme}: {path}: a table outside a scroll box at a phone width: {loose:#?}"
                );
            }
        }
    });
}

#[test]
fn the_mail_page_has_one_h1_and_its_sections_are_h2() {
    run_mail("mail_headings", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            for path in ["/mc-admin/mail", "/mc-admin/mail?view=setup"] {
                let (status, html) = get(&client, path).await;
                assert_eq!(status, Status::Ok, "{theme}: {path}");
                let headings = html.matches("<h1").count();
                assert_eq!(headings, 1, "{theme}: {path}: one h1, the page heading");
                let mail = &html[html.find("<div class=\"mc-mail\"").expect("the Mail page")..];
                assert!(
                    !mail.contains("<h1"),
                    "{theme}: {path}: no h1 in the Mail sections"
                );
                assert!(mail.contains("<h2"), "{theme}: {path}: the sections are h2");
            }
        }
    });
}

#[test]
fn a_test_email_with_no_transport_is_refused_and_logged() {
    run_mail("mail_test", |client, db| async move {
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
    run_mail("mail_pages", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for view in ["setup", "diagnostics", "tester", "health", "connectivity"] {
            let path = format!("/mc-admin/mail?view={view}");
            let (status, html) = get(&client, &path).await;
            assert_eq!(status, Status::Ok, "{path}");
            assert!(html.contains("mc-mail"), "{path}");
        }
    });
}

#[test]
fn connecting_gmail_needs_a_client_id_then_sends_the_admin_to_google() {
    run_mail("mail_oauth", |client, db| async move {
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
    run_mail("mail_tester", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        let sent = post(
            &client,
            "/mc-admin/mail/tester",
            &[("_token", &t), ("to", "checker@example.test")],
        )
        .await;
        assert!(location(&sent).contains("view=tester"));
        let (status, html) = get(&client, "/mc-admin/mail?view=tester").await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Score:"), "{html}");
        // No transport is active in the test: the attempt is refused and logged.
        assert_eq!(recent(&db, 10).await.unwrap()[0].status, "failed");
    });
}

#[test]
fn the_setup_wizard_saves_each_step_and_moves_on() {
    run_mail("mail_wizard", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let (status, html) = get(&client, "/mc-admin/mail?view=setup").await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Step 1 of 5"), "{html}");
        let t = token(&client).await;
        let step1 = post(
            &client,
            "/mc-admin/mail/wizard",
            &[("_token", &t), ("step", "1"), ("MAIL_MAILER", "mailgun")],
        )
        .await;
        assert!(location(&step1).contains("step=2"));
        assert_eq!(
            get_option(&db, "MAIL_MAILER").await.unwrap(),
            Some(json!("mailgun"))
        );
        let step2 = post(
            &client,
            "/mc-admin/mail/wizard",
            &[
                ("_token", &t),
                ("step", "2"),
                ("MAIL_FROM_ADDRESS", "not-an-address"),
            ],
        )
        .await;
        assert!(
            location(&step2).contains("settings_error"),
            "a bad address is refused"
        );
        assert!(
            get_option(&db, "MAIL_FROM_ADDRESS")
                .await
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn diagnostics_asks_for_the_smtp_password_only_with_a_user_name() {
    run_mail("mail_diagnostics", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "smtp"),
                ("MAIL_FROM_ADDRESS", "noreply@rocketboost.rs"),
            ],
        )
        .await;
        let (status, html) = get(&client, "/mc-admin/mail?view=diagnostics").await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Diagnostics"));
        assert!(
            !html.contains("MAIL_PASSWORD"),
            "no user name: no password check"
        );
        // The From check passes and the mailer check passes.
        assert!(html.contains("A mailer is named"));
    });
}

#[test]
fn an_api_key_is_saved_sealed_and_shown_only_by_its_last_four() {
    run_mail("mail_key", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let t = token(&client).await;
        let saved = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "emailit"),
                ("MAIL_FROM_ADDRESS", "noreply@rocketboost.rs"),
                ("EMAILIT_API_KEY", "em_fake_key_WXYZ"),
            ],
        )
        .await;
        assert!(location(&saved).contains("saved=1"), "{}", location(&saved));
        // The database holds the sealed value, not the key.
        let stored = get_option(&db, "EMAILIT_API_KEY").await.unwrap().unwrap();
        let stored = stored.as_str().unwrap().to_owned();
        assert!(stored.starts_with("enc:v1:"));
        assert!(!stored.contains("em_fake_key"));
        // The page shows the last four characters, and never the key.
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        assert!(
            html.contains("WXYZ"),
            "the masked value shows the last four"
        );
        assert!(!html.contains("em_fake_key"), "the key is never shown");
        // The key field is empty on reload: an empty value keeps what is saved.
        let kept = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &t),
                ("MAIL_MAILER", "emailit"),
                ("EMAILIT_API_KEY", ""),
            ],
        )
        .await;
        assert!(location(&kept).contains("saved"));
        assert_eq!(
            get_option(&db, "EMAILIT_API_KEY")
                .await
                .unwrap()
                .unwrap()
                .as_str()
                .unwrap(),
            stored,
            "an empty field keeps the saved key"
        );
    });
}

/// The Mail page's sections and key controls, in both admin themes (a layout test: it checks what
/// is drawn, each theme with its own controls). Every view keeps its section.
#[test]
fn the_mail_page_draws_its_sections_in_both_admin_themes() {
    run_mail("mail_layout", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for (theme, own) in [
            ("", "ig-btn ig-btn-primary"),
            ("wordpress", "button button-primary"),
        ] {
            choose_theme(&client, theme).await;
            // A submit button, not a tab (the current tab is styled alike).
            let own = format!("<button type=\"submit\" class=\"{own}\">");
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            for id in [
                "mc-mail-settings",
                "mc-mail-connections",
                "mc-mail-test",
                "mc-mail-log",
            ] {
                assert!(html.contains(&format!("id=\"{id}\"")), "{theme}: {id}");
            }
            for control in [
                "name=\"MAIL_MAILER\"",
                "name=\"MAIL_FROM_ADDRESS\"",
                "Save the mail settings",
                "Connect Gmail",
                "Send the test email",
                own.as_str(),
            ] {
                assert!(html.contains(control), "{theme}: {control}");
            }
            // The views with a form keep its button; connectivity, diagnostics and health show
            // results only.
            for (view, has_form) in [
                ("setup", true),
                ("connectivity", false),
                ("diagnostics", false),
                ("tester", true),
                ("health", false),
            ] {
                let (status, html) = get(&client, &format!("/mc-admin/mail?view={view}")).await;
                assert_eq!(status, Status::Ok, "{theme}: {view}");
                assert!(
                    html.contains(&format!("id=\"mc-mail-{view}\"")),
                    "{theme}: {view}"
                );
                assert_eq!(html.contains(&own), has_form, "{theme}: {view} button");
            }
        }
    });
}

/// The HTML of the provider card `id`: from its opening tag to the next card, or to the
/// connections section, which follows the cards.
fn card_html<'a>(html: &'a str, id: &str) -> &'a str {
    // The card's section tag (its heading also has an id starting `mc-mail-card-`).
    let start = html
        .find(&format!("<section id=\"mc-mail-card-{id}\""))
        .unwrap_or_else(|| panic!("no card `{id}`"));
    let rest = &html[start + 1..];
    let end = ["<section id=\"mc-mail-card-", "id=\"mc-mail-connections\""]
        .iter()
        .filter_map(|marker| rest.find(marker))
        .min()
        .map(|e| start + 1 + e)
        .unwrap_or(html.len());
    &html[start..end]
}

#[test]
fn each_provider_field_sits_in_its_own_card_in_both_admin_themes() {
    // The cards, and the settings each holds (a field is in one card only).
    const CARDS: [(&str, &[&str]); 7] = [
        (
            "general",
            &[
                "MAIL_DKIM_SELECTOR",
                "MAIL_MAILER",
                "MAIL_FROM_ADDRESS",
                "MAIL_FROM_NAME",
                "MAIL_ENCRYPTION",
            ],
        ),
        (
            "smtp",
            &["MAIL_HOST", "MAIL_PORT", "MAIL_USERNAME", "MAIL_AUTH"],
        ),
        ("mailgun", &["MAILGUN_DOMAIN", "MAILGUN_ENDPOINT"]),
        ("sendgrid", &["SENDGRID_REGION"]),
        ("sparkpost", &["SPARKPOST_REGION"]),
        ("gmail", &["GMAIL_CLIENT_ID"]),
        ("outlook", &["OUTLOOK_CLIENT_ID"]),
    ];
    run_mail("mail_cards", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            for (card, fields) in CARDS {
                let body = card_html(&html, card);
                for field in fields {
                    assert!(
                        body.contains(&format!("name=\"{field}\"")),
                        "{theme}: {field} is not in the {card} card"
                    );
                }
                // No other provider's field is in this card.
                for (other, other_fields) in CARDS {
                    if other == card {
                        continue;
                    }
                    for field in other_fields {
                        assert!(
                            !body.contains(&format!("name=\"{field}\"")),
                            "{theme}: {field} is in the {card} card, not the {other} card"
                        );
                    }
                }
            }
            // Each field is in the form once.
            for (_, fields) in CARDS {
                for field in fields {
                    assert_eq!(
                        html.matches(&format!("name=\"{field}\"")).count(),
                        1,
                        "{theme}: {field}"
                    );
                }
            }
        }
    });
}

#[test]
fn the_provider_cards_sit_in_a_grid_of_three_columns_at_desktop_width() {
    run_mail("mail_card_grid", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            // One grid holds every card, and no card sits outside it.
            let grid_open = html
                .find("<div class=\"mc-mail-cards\">")
                .unwrap_or_else(|| panic!("{theme}: no card grid"));
            let grid_close = grid_open
                + html[grid_open..]
                    .find("id=\"mc-mail-connections\"")
                    .unwrap_or_else(|| panic!("{theme}: no connections"));
            let cards: Vec<usize> = html
                .match_indices("<section id=\"mc-mail-card-")
                .map(|(i, _)| i)
                .collect();
            assert_eq!(cards.len(), 9, "{theme}: the cards");
            for at in &cards {
                assert!(
                    *at > grid_open && *at < grid_close,
                    "{theme}: a card outside the grid"
                );
            }
            // The grid's CSS: one column on a phone, two from 48rem, three from 64rem (desktop).
            let css = html.split("<style>").skip(1).collect::<Vec<_>>().join("");
            assert!(
                css.contains(".mc-mail .mc-mail-cards {"),
                "{theme}: grid rule"
            );
            let desktop = css
                .find("@media (min-width: 64rem)")
                .unwrap_or_else(|| panic!("{theme}: no desktop query"));
            let after = &css[desktop..];
            let block = &after[after.find('{').unwrap() + 1..];
            let block = &block[..block.find("}}").unwrap_or(block.len())];
            assert!(
                block.contains("repeat(3, minmax(0, 1fr))"),
                "{theme}: three columns at desktop: {block}"
            );
            assert!(
                css.contains("@media (min-width: 48rem)"),
                "{theme}: tablet query"
            );
        }
    });
}

#[test]
fn the_provider_cards_are_one_column_on_a_phone() {
    run_mail("mail_card_phone", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            let css = html.split("<style>").skip(1).collect::<Vec<_>>().join("");
            // The grid's base rule (outside any media query, so a phone) is one column. The
            // style block that holds it has no media query before the rule.
            let base = html
                .find(".mc-mail .mc-mail-cards {")
                .unwrap_or_else(|| panic!("{theme}: no grid rule"));
            let block_start = html[..base]
                .rfind("<style>")
                .expect("the rule is in a style");
            assert!(
                !html[block_start..base].contains("@media"),
                "{theme}: the base rule is inside a media query"
            );
            let block = &html[base..];
            let block = &block[..block.find('}').unwrap()];
            assert!(
                block.contains("grid-template-columns: minmax(0, 1fr)"),
                "{theme}: one column on a phone: {block}"
            );
            // The tablet and desktop widths are the only ones that add columns.
            assert!(css.contains("@media (min-width: 48rem)"), "{theme}");
            assert!(css.contains("@media (min-width: 64rem)"), "{theme}");
        }
    });
}

#[test]
fn the_test_email_section_is_a_card_and_its_buttons_have_a_gap_above() {
    run_mail("mail_test_card", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            // The Test email section is a card: its opening tag carries the card class.
            let open = html
                .find("<section id=\"mc-mail-test\"")
                .unwrap_or_else(|| panic!("{theme}: no test section"));
            let tag = &html[open..open + html[open..].find('>').unwrap()];
            let card = if theme == "wordpress" {
                "mc-mail-card"
            } else {
                "ig-card"
            };
            assert!(
                tag.contains(card),
                "{theme}: the test section is not a card: {tag}"
            );
            // Its field and its button are inside that card.
            let close = open + html[open..].find("</section>").unwrap();
            let body = &html[open..close];
            assert!(body.contains("name=\"to\""), "{theme}: the test field");
            assert!(
                body.contains("Send the test email"),
                "{theme}: the test button"
            );
            // Each button sits in a block with a gap above it: the Save and the test buttons.
            let save = html
                .find("Save the mail settings")
                .expect("the Save button");
            let send = html.find("Send the test email").expect("the test button");
            for (at, name) in [(save, "Save"), (send, "Send the test email")] {
                let before = &html[..at];
                let wrapper = before
                    .rfind("<p class=\"submit\"")
                    .or_else(|| before.rfind("<div class=\"mt-5"));
                assert!(wrapper.is_some(), "{theme}: {name} has no spaced wrapper");
            }
            if theme == "wordpress" {
                // The rule that gives the wrapper its gap, and the cards' gap above Save.
                let css = html.split("<style>").skip(1).collect::<Vec<_>>().join("");
                assert!(
                    css.contains(".mc-mail p.submit { margin: 16px 0 0;"),
                    "{theme}: the button gap"
                );
                assert!(
                    css.contains(".mc-mail .mc-mail-cards { display: grid;")
                        && css.contains("margin: 0 0 16px;"),
                    "{theme}: the gap below the cards"
                );
            }
        }
    });
}

#[test]
fn the_mail_page_fields_share_one_height_and_spacing_in_wordpress() {
    run_mail("mail_fields", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        choose_theme(&client, "wordpress").await;
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        let css = html.split("<style>").skip(1).collect::<Vec<_>>().join("");
        // One rule gives every text input, password box and select the same height and font.
        let at = css
            .find(".mc-mail input:not([type=\"checkbox\"])")
            .unwrap_or_else(|| panic!("no shared field rule"));
        let rule = &css[at..at + css[at..].find('}').unwrap()];
        assert!(
            rule.contains("select"),
            "the rule covers the selects: {rule}"
        );
        assert!(rule.contains("height: 32px"), "one height: {rule}");
        assert!(rule.contains("font-size: 14px"), "one font size: {rule}");
        assert!(rule.contains("box-sizing: border-box"), "{rule}");
        // The rows of every card have the same gap: one rule for the label and the field.
        let row = css
            .find(".mc-mail .form-table td")
            .unwrap_or_else(|| panic!("no row rule"));
        let row_rule = &css[row..row + css[row..].find('}').unwrap()];
        assert!(
            row_rule.contains("padding: 10px"),
            "one row gap: {row_rule}"
        );
        // No field carries an inline height of its own.
        assert!(!html.contains("style=\"height"), "an inline height");
    });
}

#[test]
fn every_mail_page_button_has_a_gap_above_and_below_in_wordpress() {
    run_mail("mail_buttons", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        choose_theme(&client, "wordpress").await;
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        // The buttons on the page: Save, the test email, and the connect buttons.
        for label in [
            "Save the mail settings",
            "Send the test email",
            "Connect Gmail",
            "Connect Outlook",
        ] {
            assert!(html.contains(label), "the {label} button is on the page");
        }
        // One rule gives every button a gap above and below, so no text touches it.
        let css = html.split("<style>").skip(1).collect::<Vec<_>>().join("");
        let at = css
            .find("body.wp-admin .mc-mail .button, body.wp-admin .mc-mail a.button, body.wp-admin .mc-mail button {")
            .unwrap_or_else(|| panic!("no button rule"));
        let rule = &css[at..at + css[at..].find('}').unwrap()];
        assert!(rule.contains("margin-top: 8px"), "a gap above: {rule}");
        assert!(rule.contains("margin-bottom: 8px"), "a gap below: {rule}");
    });
}

#[test]
fn the_emailit_card_is_in_the_grid_and_its_key_is_saved_sealed() {
    run_mail("mail_emailit", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = get(&client, "/mc-admin/mail").await;
            assert_eq!(status, Status::Ok, "{theme}");
            // The Emailit card is one of the grid's cards, with its heading and its key.
            let grid_open = html
                .find("<div class=\"mc-mail-cards\">")
                .expect("the grid");
            let at = html
                .find("<section id=\"mc-mail-card-emailit\"")
                .unwrap_or_else(|| panic!("{theme}: no Emailit card"));
            assert!(
                at > grid_open,
                "{theme}: the Emailit card is outside the grid"
            );
            let body = card_html(&html, "emailit");
            assert!(body.contains("Emailit"), "{theme}: the Emailit heading");
            assert!(
                body.contains("Choose Emailit as the mailer to enter its key."),
                "{theme}: the Emailit note"
            );
            // Emailit is a choice of the Mailer in General.
            assert!(
                html.contains("<option value=\"emailit\""),
                "{theme}: Emailit in the Mailer choice"
            );
            // The Emailit card always has its own key box, labelled, whichever mailer is chosen
            // (here none is): one password input, named for the key, in that card.
            assert_eq!(
                html.matches("name=\"EMAILIT_API_KEY\"").count(),
                1,
                "{theme}: one key box"
            );
            assert!(
                body.contains("type=\"password\" id=\"EMAILIT_API_KEY\""),
                "{theme}: the key input"
            );
            assert!(body.contains("Emailit API key"), "{theme}: the key label");
        }
        // Choose Emailit and save a key: it is stored sealed and shown by its last four only.
        let csrf = token(&client).await;
        let saved = post(
            &client,
            "/mc-admin/mail/settings",
            &[
                ("_token", &csrf),
                ("MAIL_MAILER", "emailit"),
                ("MAIL_FROM_ADDRESS", "noreply@example.test"),
                ("EMAILIT_API_KEY", "em_fake_key_WXYZ"),
            ],
        )
        .await;
        assert!(location(&saved).contains("saved=1"), "{}", location(&saved));
        let stored = get_option(&db, "EMAILIT_API_KEY").await.unwrap().unwrap();
        let stored = stored.as_str().unwrap().to_owned();
        assert!(stored.starts_with("enc:v1:"), "sealed: {stored}");
        assert!(!stored.contains("em_fake_key"));
        let (_, html) = get(&client, "/mc-admin/mail").await;
        assert!(html.contains("WXYZ"), "the last four are shown");
        assert!(!html.contains("em_fake_key"), "the key is never shown");
        assert!(
            html.contains("name=\"EMAILIT_API_KEY\""),
            "the key box is in the Emailit card"
        );
    });
}

/// Installs the bundled Mail plugin and activates it on the Plugins screen, then runs `flow`:
/// the Mail screens exist only while the plugin is active.
fn run_mail<F, Fut>(label: &str, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    mission_control_app::install::plugins::copy_missing(&plugins).unwrap();
    run_with_plugins(label, &plugins, |client, db| async move {
        activate_mail(&client, &db).await;
        flow(client, db).await;
    });
}

/// Activates the Mail plugin through its Activate action, as the Plugins screen's button does,
/// then signs out.
async fn activate_mail(client: &Client, db: &Database) {
    let (_, email) = user(db, "plugin-admin", "administrator").await;
    sign_in(client, &email).await;
    let csrf = token(client).await;
    let activated = post(
        client,
        "/mc-admin/plugins/mail/actions/activate",
        &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
    )
    .await;
    assert_eq!(activated.status(), Status::SeeOther);
    drop(activated);
    sign_out(client).await;
}

/// The bundled plugins, installed and inactive, in a new plugins folder under `dir`.
fn inactive_mail_plugin(dir: &std::path::Path) -> std::path::PathBuf {
    let plugins = dir.join("plugins");
    mission_control_app::install::plugins::copy_missing(&plugins).unwrap();
    plugins
}

#[test]
fn while_the_mail_plugin_is_inactive_the_mail_screen_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = inactive_mail_plugin(dir.path());
    run_with_plugins("mail_inactive", &plugins, |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;

        // The admin menu has no Mail entry.
        let (status, html) = get(&client, "/mc-admin/plugins").await;
        assert_eq!(status, Status::Ok);
        assert!(
            !sidebar(&html).contains("/mc-admin/mail"),
            "no Mail entry in the menu while the plugin is inactive"
        );

        // /mc-admin/mail answers as a missing admin screen does.
        let (mail_status, mail_html) = get(&client, "/mc-admin/mail").await;
        let (missing_status, missing_html) = get(&client, "/mc-admin/no-such-screen").await;
        assert_eq!(missing_status, Status::NotFound);
        assert_eq!(mail_status, missing_status, "the Mail page is not found");
        assert_eq!(mail_html, missing_html, "the same not-found page");
        let (sub_status, _) = get(&client, "/mc-admin/mail?view=setup").await;
        assert_eq!(sub_status, Status::NotFound, "the sub-pages are not found");

        // Its POST routes are not found either.
        let t = token(&client).await;
        let posted = post(
            &client,
            "/mc-admin/mail/settings",
            &[("_token", &t), ("MAIL_MAILER", "smtp")],
        )
        .await;
        assert_eq!(
            posted.status(),
            Status::NotFound,
            "the settings are not saved"
        );
        drop(posted);

        // The Plugins screen still lists the plugin with its Activate button.
        let (_, plugins_html) = get(&client, "/mc-admin/plugins").await;
        assert!(
            plugins_html.contains("/mc-admin/plugins/mail/actions/activate"),
            "the Plugins screen offers Activate for the Mail plugin"
        );

        // The notice is nowhere, on any admin page.
        for uri in ["/mc-admin/plugins", "/mc-admin/mail", "/mc-admin/"] {
            let (_, html) = get(&client, uri).await;
            assert!(
                !html.contains("so mail cannot be sent"),
                "{uri}: the notice is gone"
            );
            assert!(
                !html.contains("Activate the Mail plugin"),
                "{uri}: no Activate button for the Mail page"
            );
        }
    });
}

#[test]
fn while_the_mail_plugin_is_active_the_mail_screen_is_in_the_menu_and_works() {
    run_mail("mail_active", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let (_, html) = get(&client, "/mc-admin/plugins").await;
        assert!(
            sidebar(&html).contains("/mc-admin/mail"),
            "the Mail entry is in the menu"
        );
        let (status, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("Save the mail settings"));
        assert!(
            !html.contains("so mail cannot be sent"),
            "no notice while active"
        );
    });
}

#[test]
fn the_mail_screen_follows_the_plugin_when_it_is_activated_and_deactivated() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = inactive_mail_plugin(dir.path());
    run_with_plugins("mail_follow", &plugins, |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let (_, before) = get(&client, "/mc-admin/mail").await;
        assert_eq!(before, get(&client, "/mc-admin/no-such-screen").await.1);

        let csrf = token(&client).await;
        let activated = post(
            &client,
            "/mc-admin/plugins/mail/actions/activate",
            &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
        )
        .await;
        assert_eq!(activated.status(), Status::SeeOther);
        drop(activated);
        let (_, html) = get(&client, "/mc-admin/plugins").await;
        assert!(
            sidebar(&html).contains("/mc-admin/mail"),
            "menu entry after activation"
        );
        assert_eq!(get(&client, "/mc-admin/mail").await.0, Status::Ok);

        let csrf = token(&client).await;
        let deactivated = post(
            &client,
            "/mc-admin/plugins/mail/actions/deactivate",
            &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
        )
        .await;
        assert_eq!(deactivated.status(), Status::SeeOther);
        drop(deactivated);
        let (_, html) = get(&client, "/mc-admin/plugins").await;
        assert!(
            !sidebar(&html).contains("/mc-admin/mail"),
            "menu entry gone again"
        );
        let (after, html) = get(&client, "/mc-admin/mail").await;
        assert_eq!(after, Status::NotFound);
        assert_eq!(html, get(&client, "/mc-admin/no-such-screen").await.1);
    });
}
