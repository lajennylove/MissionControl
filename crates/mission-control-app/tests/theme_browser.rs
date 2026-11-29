//! The Themes screen as a theme browser (MC-T19): a grid of theme cards, a details panel and a
//! Live Preview, in both admin themes, as WordPress's `themes.php`.
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is
//! unset (see `admin_support`). The shipped themes are the ones listed: Twenty Twenty-Six
//! (with a screenshot, no widget areas) and Default (no screenshot, one widget area).

mod admin_support;

use std::path::{Path, PathBuf};

use admin_support::{choose_theme, get, post, run, sign_in, sign_out, token, user};
use mission_control_core::admin::{
    PREVIEW_PARAM, activate_theme, active_theme_slug, installed_themes, theme_cards,
    theme_screenshot,
};
use mission_control_core::content::get_option;
use orbit_orm::Database;
use rocket::http::Status;
use rocket::local::asynchronous::Client;

const IGNITE: &str = "ignite";
const WORDPRESS: &str = "wordpress";

fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

/// Text of `html` without tags, white space folded.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What Twenty Twenty-Six's layout has and the Default theme's does not, and the reverse.
fn is_twenty_twenty_six(html: &str) -> bool {
    html.contains("wp-site-blocks") && !html.contains("class=\"skip-link\" href=\"#primary\"")
}

fn is_default(html: &str) -> bool {
    html.contains("class=\"skip-link\" href=\"#primary\"") && !html.contains("wp-site-blocks")
}

/// The theme options as stored: `(stylesheet, template)`.
async fn stored(db: &Database) -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    (
        get_option(db, "stylesheet").await.unwrap(),
        get_option(db, "template").await.unwrap(),
    )
}

/// The HTML between `<div class="theme-overlay" id="theme-details-{slug}"` or
/// `<div class="mc-tb-overlay" id="theme-details-{slug}"` and the next details panel (or the
/// end), whichever admin theme drew the page.
fn details<'a>(html: &'a str, slug: &str) -> &'a str {
    let marker = format!("id=\"theme-details-{slug}\"");
    let start = html
        .find(&marker)
        .unwrap_or_else(|| panic!("the details of {slug} in {html}"));
    let rest = &html[start..];
    let end = rest[marker.len()..]
        .find("id=\"theme-details-")
        .map_or(rest.len(), |at| at + marker.len());
    &rest[..end]
}

#[test]
fn the_screenshot_and_the_tags_of_the_shipped_themes() {
    let themes = shipped_themes();
    let (path, media_type) = theme_screenshot(&themes, "twentytwentysix").expect("has one");
    assert!(path.ends_with("screenshot.png"));
    assert_eq!(media_type, "image/png");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "a PNG file");
    assert!(
        bytes.len() > 10_000,
        "a real screenshot, not a placeholder ({} bytes)",
        bytes.len()
    );
    assert!(theme_screenshot(&themes, "default").is_none());
    assert!(theme_screenshot(&themes, "../themes").is_none());
    assert!(theme_screenshot(&themes, "missing").is_none());
    let tags: Vec<_> = installed_themes(&themes)
        .iter()
        .map(|t| (t.slug().to_owned(), t.manifest().tags.clone()))
        .collect();
    assert!(
        tags.iter()
            .all(|(_, tags)| tags.contains(&"blog".to_owned())),
        "{tags:?}"
    );
}

#[test]
fn the_cards_mark_the_active_theme_and_read_the_manifest() {
    run("theme_browser_cards", |_client, db| async move {
        let cards = theme_cards(&db, &shipped_themes()).await.unwrap();
        let slugs: Vec<_> = cards.iter().map(|c| c.slug.as_str()).collect();
        assert_eq!(slugs, ["default", "twentytwentysix"], "sorted by name");
        let default = &cards[0];
        let current = &cards[1];
        assert!(
            current.active && !default.active,
            "nothing is set: the default theme"
        );
        assert!(current.has_screenshot && !default.has_screenshot);
        assert_eq!(default.areas, [("footer".to_owned(), "Footer".to_owned())]);
        assert!(current.areas.is_empty());
        assert_eq!(current.version, "0.1.0");
        assert_eq!(current.author, "RocketBoost");
        assert!(current.tags.contains(&"one-column".to_owned()));
        assert!(current.features.contains(&"Featured images".to_owned()));
    });
}

#[test]
fn the_themes_screen_is_a_grid_of_cards_in_both_admin_themes() {
    run("theme_browser_grid", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            let (status, html) = get(&client, "/mc-admin/themes").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            // One card per installed theme, and no table.
            assert_eq!(html.matches("data-slug=\"").count(), 2, "{admin_theme}");
            assert!(!html.contains("<table"), "{admin_theme}");
            let text = plain(&html);
            for expected in [
                "Twenty Twenty-Six",
                "Version 0.1.0",
                "By RocketBoost",
                "Default",
                "Version 1.0.0",
                "Theme Details",
            ] {
                if expected == "Theme Details" && admin_theme == IGNITE {
                    continue;
                }
                assert!(
                    text.contains(expected),
                    "{admin_theme}: {expected} in {text}"
                );
            }
            // The active card is marked, and only that one.
            let marked = if admin_theme == WORDPRESS {
                "theme active\" id=\"theme-twentytwentysix\""
            } else {
                "mc-tb-active\" id=\"theme-twentytwentysix\""
            };
            assert!(html.contains(marked), "{admin_theme}: {html}");
            assert_eq!(
                html.matches(if admin_theme == WORDPRESS {
                    "theme active\""
                } else {
                    "mc-tb-active\""
                })
                .count(),
                1,
                "{admin_theme}"
            );
            assert!(text.contains("Active"), "{admin_theme}");
            // The screenshot is a link to the theme's file; a theme without one has none.
            assert!(
                html.contains("src=\"/mc-admin/themes/twentytwentysix/screenshot?ver=0.1.0\""),
                "{admin_theme}: {html}"
            );
            assert!(
                !html.contains("/mc-admin/themes/default/screenshot"),
                "{admin_theme}"
            );
            assert!(text.contains("No screenshot"), "{admin_theme}");
            // Activate is on the other card, not on the active one; Live Preview is on both.
            assert!(
                html.contains("/mc-admin/themes/default/actions/activate"),
                "{admin_theme}"
            );
            assert!(
                !html.contains("/mc-admin/themes/twentytwentysix/actions/activate"),
                "{admin_theme}"
            );
            for slug in ["default", "twentytwentysix"] {
                assert!(
                    html.contains(&format!("href=\"/mc-admin/themes?preview={slug}\"")),
                    "{admin_theme}: Live Preview of {slug}"
                );
            }
            assert!(text.contains("Live Preview"), "{admin_theme}");
            // The old table's pager and its search box are gone.
            assert!(!text.contains("in total"), "{admin_theme}: {text}");
            assert!(!html.contains("/mc-admin/themes/new"), "{admin_theme}");
        }
        choose_theme(&client, "").await;
    });
}

#[test]
fn the_screenshot_is_served_to_users_who_may_open_the_screen() {
    run("theme_browser_screenshot", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        let (_, subscriber) = user(&db, "sue", "subscriber").await;
        // A visitor is sent to the sign-in page.
        let response = client
            .get("/mc-admin/themes/twentytwentysix/screenshot")
            .dispatch()
            .await;
        assert_ne!(response.status(), Status::Ok);
        drop(response);
        sign_in(&client, &subscriber).await;
        let (status, _) = get(&client, "/mc-admin/themes/twentytwentysix/screenshot").await;
        assert_eq!(status, Status::Forbidden);
        sign_out(&client).await;
        sign_in(&client, &admin).await;
        let response = client
            .get("/mc-admin/themes/twentytwentysix/screenshot?ver=0.1.0")
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::Ok);
        assert_eq!(response.content_type().unwrap().to_string(), "image/png");
        let bytes = response.into_bytes().await.unwrap();
        assert_eq!(&bytes[..4], b"\x89PNG");
        for slug in ["default", "missing", "..%2Fthemes"] {
            let (status, _) = get(&client, &format!("/mc-admin/themes/{slug}/screenshot")).await;
            assert_eq!(status, Status::NotFound, "{slug}");
        }
    });
}

#[test]
fn the_details_panel_shows_the_description_version_author_and_widget_areas() {
    run("theme_browser_details", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            let (_, html) = get(&client, "/mc-admin/themes").await;
            let default = plain(details(&html, "default"));
            for expected in [
                "Default",
                "Version: 1.0.0",
                "By RocketBoost",
                "a clean, readable blog layout",
                "Tags:",
                "one-column",
                "Widget areas",
                "Footer",
                "footer",
                "Live Preview",
                "Activate",
            ] {
                assert!(
                    default.contains(expected),
                    "{admin_theme}: {expected} in {default}"
                );
            }
            // The details link opens it, and it has a way back and to the next theme.
            assert!(
                html.contains("href=\"#theme-details-default\""),
                "{admin_theme}"
            );
            assert!(
                html.contains("href=\"#theme-details-twentytwentysix\""),
                "{admin_theme}"
            );
            let current = plain(details(&html, "twentytwentysix"));
            for expected in [
                "Active Theme",
                "Version: 0.1.0",
                "default theme for 2026",
                "This theme declares no widget areas.",
                "custom-menu",
            ] {
                assert!(
                    current.contains(expected),
                    "{admin_theme}: {expected} in {current}"
                );
            }
            assert!(
                !current.contains("Activate"),
                "{admin_theme}: the active theme has none"
            );
        }
        choose_theme(&client, "").await;
    });
}

#[test]
fn live_preview_shows_the_front_end_with_the_chosen_theme_and_changes_nothing() {
    run("theme_browser_preview", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let before = stored(&db).await;
        assert_eq!(active_theme_slug(&db).await.unwrap(), "twentytwentysix");
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            // The screen in preview: the framed front end, the name, Activate and Cancel.
            let (status, html) = get(&client, "/mc-admin/themes?preview=default").await;
            assert_eq!(status, Status::Ok, "{admin_theme}");
            assert!(
                html.contains("id=\"mc-theme-preview-frame\" src=\"/?customize_theme=default\""),
                "{admin_theme}: {html}"
            );
            let text = plain(&html);
            assert!(text.contains("You are previewing"), "{admin_theme}");
            assert!(text.contains("Cancel"), "{admin_theme}");
            assert!(
                html.contains("id=\"mc-theme-preview\"")
                    && html.contains("/mc-admin/themes/default/actions/activate"),
                "{admin_theme}"
            );
            // An unknown theme is no preview.
            let (_, html) = get(&client, "/mc-admin/themes?preview=nope").await;
            assert!(!html.contains("mc-theme-preview"), "{admin_theme}");
            // Without the preview, the screen has no frame.
            let (_, html) = get(&client, "/mc-admin/themes").await;
            assert!(!html.contains("mc-theme-preview"), "{admin_theme}");
        }
        // The front end of the frame: the chosen theme for this administrator...
        let (status, framed) = get(&client, &format!("/?{PREVIEW_PARAM}=default")).await;
        assert_eq!(status, Status::Ok);
        assert!(is_default(&framed), "{framed}");
        assert!(framed.contains("searchParams.set('customize_theme','default')"));
        // ...and the site as it is without the argument (no leak into the next request).
        let (_, home) = get(&client, "/").await;
        assert!(is_twenty_twenty_six(&home), "{home}");
        assert!(!home.contains("customize_theme"));
        // A theme that is not installed, or not a slug, is ignored.
        for slug in ["nope", "..%2F..%2Fetc", ""] {
            let (status, html) = get(&client, &format!("/?{PREVIEW_PARAM}={slug}")).await;
            assert_eq!(status, Status::Ok, "{slug}");
            assert!(is_twenty_twenty_six(&html), "{slug}");
        }
        // A preview of the active theme is the active theme.
        let (_, html) = get(&client, &format!("/?{PREVIEW_PARAM}=twentytwentysix")).await;
        assert!(is_twenty_twenty_six(&html));
        // Nothing was stored.
        assert_eq!(stored(&db).await, before);
        assert_eq!(active_theme_slug(&db).await.unwrap(), "twentytwentysix");
        // Still true after the same preview of the other theme as a second request.
        let (_, framed) = get(&client, &format!("/?{PREVIEW_PARAM}=default")).await;
        assert!(is_default(&framed));
        assert_eq!(stored(&db).await, before);
        choose_theme(&client, "").await;
    });
}

/// Requests `uri` and says whether it was the site as it is (Twenty Twenty-Six).
async fn shows_the_active_theme(client: &Client, uri: &str) -> bool {
    let (status, html) = get(client, uri).await;
    status == Status::Ok && is_twenty_twenty_six(&html) && !html.contains("customize_theme")
}

#[test]
fn a_visitor_and_users_without_switch_themes_get_no_preview() {
    run("theme_browser_no_preview", |client, db| async move {
        let uri = format!("/?{PREVIEW_PARAM}=default");
        let (_, editor) = user(&db, "edna", "editor").await;
        let (_, subscriber) = user(&db, "sue", "subscriber").await;
        // A visitor.
        assert!(shows_the_active_theme(&client, &uri).await, "a visitor");
        // An editor and a subscriber (neither has `switch_themes`).
        for (name, email) in [("editor", editor), ("subscriber", subscriber)] {
            sign_in(&client, &email).await;
            assert!(shows_the_active_theme(&client, &uri).await, "{name}");
            // The screen's own parameter does nothing for them either: the page is refused.
            let (status, html) = get(&client, "/mc-admin/themes?preview=default").await;
            assert_eq!(status, Status::Forbidden, "{name}");
            assert!(!html.contains("mc-theme-preview"), "{name}");
            sign_out(&client).await;
        }
        assert!(
            shows_the_active_theme(&client, &uri).await,
            "signed out again"
        );
        assert_eq!(active_theme_slug(&db).await.unwrap(), "twentytwentysix");
        assert_eq!(get_option(&db, "stylesheet").await.unwrap(), None);
    });
}

#[test]
fn activate_still_changes_the_active_theme() {
    run("theme_browser_activate", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            // Start on Twenty Twenty-Six.
            activate_theme(&db, &shipped_themes(), "twentytwentysix")
                .await
                .unwrap();
            // The form on the card posts to the action: the same fields.
            let (_, html) = get(&client, "/mc-admin/themes").await;
            assert!(
                html.contains("action=\"/mc-admin/themes/default/actions/activate\""),
                "{admin_theme}"
            );
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/themes/default/actions/activate",
                &[("_token", &csrf), ("_back", "/mc-admin/themes")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            assert_eq!(
                active_theme_slug(&db).await.unwrap(),
                "default",
                "{admin_theme}"
            );
            // The grid follows: Default is active, with no Activate; Twenty Twenty-Six has it.
            let (_, html) = get(&client, "/mc-admin/themes").await;
            assert!(
                !html.contains("/mc-admin/themes/default/actions/activate"),
                "{admin_theme}"
            );
            assert!(
                html.contains("/mc-admin/themes/twentytwentysix/actions/activate"),
                "{admin_theme}"
            );
            assert!(
                plain(&html).contains("New theme activated."),
                "{admin_theme}"
            );
        }
        choose_theme(&client, "").await;
    });
}
