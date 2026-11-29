//! Activating a theme applies at once, as WordPress's `switch_theme` does: the front end renders
//! the new theme on the next request, with no restart, and the Menus screen assigns a location
//! under the theme that is active when it is saved. A location stays with the theme it was saved
//! under, across a restart (the startup theme is read from the database again).
//!
//! One flow, one app: Ignite's runtime registry is process-wide, so a second app built in the
//! same test process cannot serve the Menus screen.

mod admin_support;

use std::path::{Path, PathBuf};

use admin_support::{get, post, run, sign_in, token, token_in, user};
use mission_control_core::front::load_active_theme;
use mission_control_core::theme::menu_locations;
use orbit_orm::Database;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::json;

/// The theme of the app's start: no `stylesheet` option is stored, so the default front theme
/// (`DEFAULT_THEME`) is active.
const STARTUP: &str = "twentytwentysix";
/// The other installed theme.
const OTHER: &str = "default";

fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

/// Activates `slug` in the admin, as the Themes screen's Activate does.
async fn activate(client: &Client, slug: &str) {
    let csrf = token(client).await;
    let response = post(
        client,
        &format!("/mc-admin/themes/{slug}/actions/activate"),
        &[("_token", &csrf), ("_back", "/mc-admin/themes")],
    )
    .await;
    let status = response.status();
    let body = response.into_string().await.unwrap_or_default();
    assert_eq!(status, Status::SeeOther, "activating {slug}: {body}");
}

/// The `<head>` of the front page: the active theme's styles and scripts are printed there, so it
/// tells the themes apart.
async fn front_head(client: &Client) -> String {
    let (status, html) = get(client, "/").await;
    assert_eq!(status, Status::Ok, "{html}");
    let start = html
        .find("<head>")
        .unwrap_or_else(|| panic!("a head in: {html}"));
    let end = html[start..].find("</head>").expect("the head closes") + start;
    html[start..end].to_owned()
}

/// Saves a new menu `name` with the primary location checked, on the Menus screen, and returns
/// the term id the location of `slug` now points at.
async fn save_menu_at_primary(client: &Client, db: &Database, name: &str, slug: &str) -> i64 {
    let (_, html) = get(client, "/mc-admin/nav-menus/new").await;
    let csrf = token_in(&html);
    let items = json!([{"title": "Home", "type": "custom", "url": "/"}]).to_string();
    let response = post(
        client,
        "/mc-admin/nav-menus",
        &[
            ("_token", &csrf),
            ("name", name),
            ("loc_primary", "on"),
            ("items", &items),
        ],
    )
    .await;
    let status = response.status();
    drop(response);
    assert_eq!(status, Status::SeeOther, "saving {name}");
    primary_under(db, slug)
        .await
        .unwrap_or_else(|| panic!("{name} is not at the primary location of `{slug}`"))
}

/// The menu term id assigned to `primary` under `slug`, if any.
async fn primary_under(db: &Database, slug: &str) -> Option<i64> {
    menu_locations(db, slug)
        .await
        .expect("reads the menu locations")
        .get("primary")
        .copied()
}

#[test]
fn activating_a_theme_applies_at_once_and_menu_locations_follow_the_active_theme() {
    run("theme_switch", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        assert_eq!(
            load_active_theme(&db, &shipped_themes())
                .await
                .expect("the startup theme loads")
                .slug(),
            STARTUP,
            "the app starts on the default front theme"
        );

        // The front end shows the startup theme.
        let startup_head = front_head(&client).await;

        // Activate the other theme, with no restart: the next request renders it.
        activate(&client, OTHER).await;
        assert_ne!(
            front_head(&client).await,
            startup_head,
            "the front end still shows the startup theme after activating `{OTHER}`"
        );

        // Switching back is at once too.
        activate(&client, STARTUP).await;
        assert_eq!(
            front_head(&client).await,
            startup_head,
            "the front end did not switch back to `{STARTUP}`"
        );

        // Under the startup theme, a menu's location is saved under it.
        let main = save_menu_at_primary(&client, &db, "Main", STARTUP).await;
        assert_eq!(primary_under(&db, OTHER).await, None);

        // Activate the other theme, with no restart. The Menus screen follows the active theme:
        // the new location goes under the theme that is shown now, and the old one keeps its own.
        activate(&client, OTHER).await;
        let footer = save_menu_at_primary(&client, &db, "Footer links", OTHER).await;
        assert_ne!(footer, main);
        assert_eq!(
            primary_under(&db, STARTUP).await,
            Some(main),
            "the startup theme's location changed when another theme was active"
        );

        // A restart reads the active theme from the database again, and the locations are kept.
        let restarted = load_active_theme(&db, &shipped_themes())
            .await
            .expect("the active theme loads after a restart");
        assert_eq!(restarted.slug(), OTHER);
        assert_eq!(primary_under(&db, OTHER).await, Some(footer));
        assert_eq!(primary_under(&db, STARTUP).await, Some(main));
    });
}
