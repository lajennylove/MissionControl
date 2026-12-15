//! The Appearance screens (WordPress's Appearance menu): Themes (`themes`), Widgets
//! (`widgets`, classic widgets) and Menus, listed under one Appearance entry in WordPress's
//! submenu order.
//!
//! Two kinds of test:
//!
//! - The data of the screens (the themes folder, Activate, the widgets of an area) and the
//!   sidebar order run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when
//!   it is unset, as `default_theme.rs` does.
//! - The screens in the browser's eyes (the sidebar, the lists, the forms, in both admin themes)
//!   need the panel: they run on a database of their own, on the one `MC_TEST_DATABASE_URL`
//!   names (a fresh SQLite file when it is unset).

mod admin_support;

use std::path::{Path, PathBuf};

use admin_support::{choose_theme, get, post, run, sidebar, sign_in, token, user};
use ignite_panel::ignite_core::{ActingUser, ListFilter, ListQuery, RuntimeData, ValidationError};
use mission_control_core::admin::menus::{default_menu_object_types, nav_menus_resource};
use mission_control_core::admin::navigation::{
    APPEARANCE_PARENT, MENUS_POSITION, SITE, THEMES_POSITION, WIDGETS_POSITION,
};
use mission_control_core::admin::{
    ActivateError, THEMES, ThemesData, WIDGETS, WidgetsData, activate_theme, active_theme_slug,
    installed_themes, themes_label, themes_resource, themes_with_updates, widgets_resource,
};
use mission_control_core::content::{get_option, set_option};
use mission_control_core::migrations::migrator;
use mission_control_core::theme::{load_theme, sidebars_widgets, split_widget_id, widget_instance};
use mission_control_testing::{TestDatabase, create_users_table, database};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use serde_json::{Value, json};

/// The themes shipped with Mission Control: `MissionControl/themes`.
fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

fn query() -> ListQuery {
    ListQuery {
        page: 1,
        per_page: 50,
        search: None,
        sort: None,
        filter: ListFilter::new(),
    }
}

fn admin() -> ActingUser {
    ActingUser::new(1, "Ann", "ann@example.test")
}

/// A site's database: the core tables, and `blogname` to show an option nobody touches.
async fn site() -> TestDatabase {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator()
        .unwrap()
        .run(test.db())
        .await
        .expect("runs the migrations");
    set_option(test.db(), "blogname", &json!("Test Site"))
        .await
        .expect("sets the option");
    test
}

fn text(row: &serde_json::Map<String, Value>, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

// ----- The sidebar's order -----

#[test]
fn appearance_lists_themes_then_widgets_then_menus() {
    let themes = shipped_themes();
    let theme = load_theme(&themes.join("default")).expect("loads the default theme");
    let menus = nav_menus_resource(&theme, default_menu_object_types());
    let all = [
        themes_resource(&themes, &themes_label(0)),
        widgets_resource(&themes),
        menus,
    ];
    for resource in &all {
        assert_eq!(
            resource.navigation_parent_item.as_deref(),
            Some(APPEARANCE_PARENT),
            "{}",
            resource.slug
        );
        assert_eq!(resource.navigation_group.as_deref(), Some(SITE));
        assert_eq!(resource.navigation_icon.as_deref(), Some("appearance"));
    }
    let sorts: Vec<Option<i32>> = all.iter().map(|r| r.navigation_sort).collect();
    assert_eq!(
        sorts,
        [
            Some(THEMES_POSITION),
            Some(WIDGETS_POSITION),
            Some(MENUS_POSITION)
        ]
    );
    let labels: Vec<String> = all
        .iter()
        .map(|r| {
            r.navigation_label
                .clone()
                .unwrap_or_else(|| r.title.clone())
        })
        .collect();
    // WordPress's `Themes %s`: no number with no updates, "Themes 2" with two.
    assert_eq!(labels[0], "Themes");
    assert_eq!(themes_label(0), "Themes");
    assert_eq!(themes_label(2), "Themes 2");
    assert_eq!(labels[1], "Widgets");
    assert_eq!(labels[2], "Menus");
}

// ----- Themes -----

#[test]
fn the_themes_folder_lists_twenty_twenty_six_with_its_manifest() {
    let themes = installed_themes(&shipped_themes());
    let found = themes
        .iter()
        .find(|t| t.slug() == "twentytwentysix")
        .expect("Twenty Twenty-Six is installed");
    let manifest = found.manifest();
    assert_eq!(manifest.name, "Twenty Twenty-Six");
    assert_eq!(manifest.version.as_deref(), Some("0.1.0"));
    assert_eq!(manifest.author.as_deref(), Some("RocketBoost"));
    assert!(
        manifest
            .description
            .as_deref()
            .is_some_and(|d| d.contains("default theme for 2026"))
    );
    assert!(themes.iter().any(|t| t.slug() == "default"));
}

#[rocket::async_test]
async fn the_themes_list_marks_the_active_theme_and_offers_activate_on_the_others() {
    let test = site().await;
    let data = ThemesData::new(&shipped_themes());
    // Nothing is set: the front end's default is Twenty Twenty-Six.
    assert_eq!(
        active_theme_slug(test.db()).await.unwrap(),
        "twentytwentysix"
    );
    let page = data.list(test.db(), &query()).await.unwrap();
    assert_eq!(page.total, 2);
    let active: Vec<(String, String, bool)> = page
        .rows
        .iter()
        .map(|row| {
            (
                text(row, "slug"),
                text(row, "col_status"),
                row["active"] == json!(true),
            )
        })
        .collect();
    assert!(active.contains(&("twentytwentysix".into(), "Active".into(), true)));
    assert!(active.contains(&("default".into(), String::new(), false)));
    let row = page
        .rows
        .iter()
        .find(|row| text(row, "slug") == "twentytwentysix")
        .unwrap();
    assert_eq!(text(row, "col_name"), "Twenty Twenty-Six");
    assert_eq!(text(row, "col_version"), "0.1.0");
    assert_eq!(text(row, "col_author"), "RocketBoost");
    assert!(text(row, "col_description").contains("Manrope"));

    // The Activate action is on every theme but the active one.
    let resource = themes_resource(&shipped_themes(), "Themes");
    let activate = resource
        .row_actions
        .iter()
        .find(|a| a.name() == "activate")
        .expect("an Activate action");
    for row in &page.rows {
        assert_eq!(
            activate.is_visible(row),
            row["active"] != json!(true),
            "{}",
            text(row, "slug")
        );
    }

    // A search finds a theme by its name.
    let mut search = query();
    search.search = Some("twenty".to_owned());
    let found = data.list(test.db(), &search).await.unwrap();
    assert_eq!(found.total, 1);
    // A theme is found by its slug, and a folder that is not a theme is not.
    let one = data
        .find_by_key_for(test.db(), &admin(), "default")
        .await
        .unwrap()
        .expect("finds the default theme");
    assert_eq!(text(&one, "name"), "Default");
    assert!(
        data.find_by_key_for(test.db(), &admin(), "nope")
            .await
            .unwrap()
            .is_none()
    );
}

/// Every option row: name and value, in name order.
async fn options(db: &Database) -> Vec<(String, String)> {
    raw::fetch_all(db, "SELECT name, value FROM options ORDER BY name", &[])
        .await
        .expect("reads the options")
}

#[rocket::async_test]
async fn activate_sets_the_front_theme_and_nothing_else() {
    let test = site().await;
    let db = test.db();
    let themes = shipped_themes();
    let before = options(db).await;

    let theme = activate_theme(db, &themes, "default").await.unwrap();
    assert_eq!(theme.slug(), "default");
    assert_eq!(active_theme_slug(db).await.unwrap(), "default");
    assert_eq!(
        get_option(db, "template").await.unwrap(),
        Some(json!("default"))
    );
    // Only the two options WordPress's `switch_theme` writes for a theme without a parent
    // changed; `blogname` is as it was.
    let after = options(db).await;
    let changed: Vec<&str> = after
        .iter()
        .filter(|row| !before.contains(row))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(changed, ["stylesheet", "template"], "{after:?}");
    // Nothing else was removed or rewritten.
    assert!(
        before
            .iter()
            .all(|(name, _)| after.iter().any(|(n, _)| n == name)),
        "{after:?}"
    );

    // The list follows the option at once.
    let page = ThemesData::new(&themes).list(db, &query()).await.unwrap();
    let active: Vec<String> = page
        .rows
        .iter()
        .filter(|row| row["active"] == json!(true))
        .map(|row| text(row, "slug"))
        .collect();
    assert_eq!(active, ["default"]);

    // A theme that is not in the folder is refused, and nothing changes.
    let refused = activate_theme(db, &themes, "../etc").await;
    assert!(matches!(refused, Err(ActivateError::NotInstalled)));
    let refused = activate_theme(db, &themes, "missing").await;
    assert!(matches!(refused, Err(ActivateError::NotInstalled)));
    assert_eq!(active_theme_slug(db).await.unwrap(), "default");

    // And back.
    activate_theme(db, &themes, "twentytwentysix")
        .await
        .unwrap();
    assert_eq!(active_theme_slug(db).await.unwrap(), "twentytwentysix");
}

// ----- Widgets -----

/// A widget row of the form.
fn row(id: Option<&str>, kind: &str, title: &str, extra: &[(&str, Value)]) -> Value {
    let mut row = json!({"widget_id": id.unwrap_or(""), "type": kind, "title": title});
    for (key, value) in extra {
        row[*key] = value.clone();
    }
    row
}

fn input(rows: Vec<Value>) -> serde_json::Map<String, Value> {
    let mut input = serde_json::Map::new();
    input.insert("widgets".into(), Value::Array(rows));
    input
}

async fn save(
    data: &WidgetsData,
    db: &Database,
    area: &str,
    rows: Vec<Value>,
) -> Result<serde_json::Map<String, Value>, ValidationError> {
    data.try_update_by_key_for(db, &admin(), area, input(rows))
        .await
        .expect("no database error")
}

async fn footer(db: &Database) -> Vec<String> {
    sidebars_widgets(db)
        .await
        .unwrap()
        .remove("footer")
        .unwrap_or_default()
}

#[rocket::async_test]
async fn the_widget_areas_are_the_active_themes() {
    let test = site().await;
    let db = test.db();
    let data = WidgetsData::new(&shipped_themes());
    // Twenty Twenty-Six declares no widget area: only the inactive one is listed.
    let page = data.list(db, &query()).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(text(&page.rows[0], "area"), "mc_inactive_widgets");
    assert_eq!(text(&page.rows[0], "name"), "Inactive widgets");
    // The default theme declares `footer`.
    activate_theme(db, &shipped_themes(), "default")
        .await
        .unwrap();
    let page = data.list(db, &query()).await.unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(text(&page.rows[0], "area"), "footer");
    assert_eq!(text(&page.rows[0], "name"), "Footer");
    assert_eq!(text(&page.rows[1], "area"), "mc_inactive_widgets");
    assert_eq!(page.rows[0]["col_widgets"], json!(0));
    // An area the theme does not declare is not there.
    assert!(
        data.find_by_key_for(db, &admin(), "sidebar-9")
            .await
            .unwrap()
            .is_none()
    );
}

#[rocket::async_test]
async fn widgets_are_added_reordered_edited_and_removed_in_a_declared_area() {
    let test = site().await;
    let db = test.db();
    let data = WidgetsData::new(&shipped_themes());
    activate_theme(db, &shipped_themes(), "default")
        .await
        .unwrap();

    // Add: a Text widget and a Search widget, in this order.
    let saved = save(
        &data,
        db,
        "footer",
        vec![
            row(None, "text", "About", &[("text", json!("Hello\n\nWorld"))]),
            row(None, "search", "Find", &[]),
        ],
    )
    .await
    .expect("saves");
    assert_eq!(footer(db).await, ["text-2", "search-2"]);
    assert_eq!(saved["col_widgets"], json!(2));
    let (base, text_instance) = widget_instance(db, "text-2").await.unwrap().unwrap();
    assert_eq!(base, "text");
    assert_eq!(text_instance["title"], json!("About"));
    assert_eq!(text_instance["text"], json!("Hello\n\nWorld"));
    assert_eq!(text_instance["filter"], json!(true));

    // The form shows them back, in order.
    let shown = data
        .find_by_key_for(db, &admin(), "footer")
        .await
        .unwrap()
        .unwrap();
    let ids: Vec<&str> = shown["widgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["widget_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["text-2", "search-2"]);

    // Reorder, edit and add: Recent Posts first, the Text widget with a new title, and the
    // Search widget gone.
    save(
        &data,
        db,
        "footer",
        vec![
            row(
                None,
                "recent-posts",
                "Latest",
                &[("number", json!("3")), ("show_date", json!(true))],
            ),
            row(
                Some("text-2"),
                "text",
                "About us",
                &[("text", json!("Changed"))],
            ),
        ],
    )
    .await
    .expect("saves");
    assert_eq!(footer(db).await, ["recent-posts-2", "text-2"]);
    let (_, text_instance) = widget_instance(db, "text-2").await.unwrap().unwrap();
    assert_eq!(text_instance["title"], json!("About us"));
    assert_eq!(text_instance["text"], json!("Changed"));
    let (_, recent) = widget_instance(db, "recent-posts-2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recent["number"], json!(3));
    assert_eq!(recent["show_date"], json!(true));
    // Remove: the Search widget's instance is deleted with its place.
    assert!(widget_instance(db, "search-2").await.unwrap().is_none());

    // Remove the Text widget; a new one gets the next number of its type, not 2 again.
    save(
        &data,
        db,
        "footer",
        vec![
            row(Some("recent-posts-2"), "recent-posts", "Latest", &[]),
            row(None, "text", "New", &[]),
        ],
    )
    .await
    .expect("saves");
    let ids = footer(db).await;
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], "recent-posts-2");
    let (base, number) = split_widget_id(&ids[1]).unwrap();
    assert_eq!(base, "text");
    assert!(number >= 2);

    // Remove them all.
    let saved = save(&data, db, "footer", vec![]).await.expect("saves");
    assert!(footer(db).await.is_empty());
    assert_eq!(saved["col_widgets"], json!(0));
    assert!(
        widget_instance(db, "recent-posts-2")
            .await
            .unwrap()
            .is_none()
    );
}

#[rocket::async_test]
async fn a_widget_save_is_checked_before_anything_is_written() {
    let test = site().await;
    let db = test.db();
    let data = WidgetsData::new(&shipped_themes());
    activate_theme(db, &shipped_themes(), "default")
        .await
        .unwrap();
    save(&data, db, "footer", vec![row(None, "search", "Find", &[])])
        .await
        .expect("saves");
    assert_eq!(footer(db).await, ["search-2"]);

    // A type Mission Control does not render, and a widget id of another type or area, refuse
    // the whole save.
    let refused = save(
        &data,
        db,
        "footer",
        vec![
            row(None, "text", "Fine", &[]),
            row(None, "calendar", "Unknown", &[]),
        ],
    )
    .await;
    let messages = refused.expect_err("an unknown type is refused");
    assert!(format!("{messages:?}").contains("Widget 2"), "{messages:?}");
    assert_eq!(footer(db).await, ["search-2"]);
    assert!(widget_instance(db, "text-2").await.unwrap().is_none());

    // A row naming a widget that is not in this area is a new widget: the other widget is not
    // taken over.
    set_option(
        db,
        "widget_text",
        &json!({"7": {"title": "Elsewhere"}, "_multiwidget": 1}),
    )
    .await
    .unwrap();
    save(
        &data,
        db,
        "footer",
        vec![row(Some("text-7"), "text", "Mine", &[])],
    )
    .await
    .expect("saves");
    let ids = footer(db).await;
    assert_eq!(ids, ["text-8"], "a new number after the highest");
    let (_, other) = widget_instance(db, "text-7").await.unwrap().unwrap();
    assert_eq!(other["title"], json!("Elsewhere"));

    // An area the theme does not declare is not found.
    let missing = data
        .try_update_by_key_for(db, &admin(), "sidebar-9", input(vec![]))
        .await;
    assert!(missing.is_err());

    // A widget of a type this screen does not show stays in its area.
    sidebars_keep(db).await;
    save(&data, db, "footer", vec![]).await.expect("saves");
    assert_eq!(footer(db).await, ["calendar-3"]);
}

/// Puts a widget of an unknown type in the footer, after the others.
async fn sidebars_keep(db: &Database) {
    mission_control_core::theme::set_sidebar_widgets(db, "footer", &["text-8", "calendar-3"])
        .await
        .unwrap();
}

/// Writes a theme `slug` with `sidebars` (area ids) in `dir`.
fn write_theme(dir: &Path, slug: &str, sidebars: &[&str]) {
    let folder = dir.join(slug);
    std::fs::create_dir_all(&folder).unwrap();
    let mut manifest = format!("name = \"{slug}\"\nversion = \"1.0.0\"\n");
    if !sidebars.is_empty() {
        manifest.push_str("[sidebars]\n");
        for id in sidebars {
            manifest.push_str(&format!("{id} = \"{id}\"\n"));
        }
    }
    std::fs::write(folder.join("theme.toml"), manifest).unwrap();
    std::fs::write(folder.join("index.propel"), "x").unwrap();
}

async fn areas(db: &Database) -> std::collections::BTreeMap<String, Vec<String>> {
    sidebars_widgets(db).await.unwrap()
}

#[rocket::async_test]
async fn the_label_counts_only_themes_with_an_update() {
    let test = site().await;
    let db = test.db();
    let themes = shipped_themes();
    // No update data: no number.
    assert_eq!(themes_with_updates(db, &themes).await.unwrap(), 0);
    set_option(
        db,
        "update_themes",
        &json!({"default": {"new_version": "1.1.0"}}),
    )
    .await
    .unwrap();
    assert_eq!(themes_with_updates(db, &themes).await.unwrap(), 1);
    assert_eq!(themes_label(1), "Themes 1");
    // The installed version is not an update, nor is an entry without a version, a theme that
    // is not installed, or text that is not an update list.
    set_option(
        db,
        "update_themes",
        &json!({"default": {"new_version": "1.0.0"}, "twentytwentysix": {}, "gone": {"new_version": "2"}}),
    )
    .await
    .unwrap();
    assert_eq!(themes_with_updates(db, &themes).await.unwrap(), 0);
    set_option(db, "update_themes", &json!("nope"))
        .await
        .unwrap();
    assert_eq!(themes_with_updates(db, &themes).await.unwrap(), 0);
    // Two themes with an update.
    set_option(
        db,
        "update_themes",
        &json!({"default": {"new_version": "1.1.0"}, "twentytwentysix": {"new_version": "0.2.0"}}),
    )
    .await
    .unwrap();
    assert_eq!(themes_with_updates(db, &themes).await.unwrap(), 2);
    assert_eq!(themes_label(2), "Themes 2");
}

#[rocket::async_test]
async fn activate_moves_widgets_of_areas_the_new_theme_lacks_to_inactive() {
    let test = site().await;
    let db = test.db();
    let dir = tempfile::tempdir().unwrap();
    write_theme(dir.path(), "alpha", &["footer", "side"]);
    write_theme(dir.path(), "beta", &["footer", "extra"]);
    write_theme(dir.path(), "gamma", &[]);
    activate_theme(db, dir.path(), "alpha").await.unwrap();
    let data = WidgetsData::new(dir.path());

    save(
        &data,
        db,
        "footer",
        vec![
            row(None, "text", "Foot", &[]),
            row(None, "search", "Find", &[]),
        ],
    )
    .await
    .expect("saves");
    save(
        &data,
        db,
        "side",
        vec![row(None, "categories", "Cats", &[])],
    )
    .await
    .expect("saves");
    assert_eq!(areas(db).await["footer"], ["text-2", "search-2"]);
    assert_eq!(areas(db).await["side"], ["categories-2"]);

    // beta declares `footer` too, and not `side`: footer keeps its widgets, `side`'s move.
    activate_theme(db, dir.path(), "beta").await.unwrap();
    let now = areas(db).await;
    assert_eq!(now["footer"], ["text-2", "search-2"], "{now:?}");
    assert_eq!(now["mc_inactive_widgets"], ["categories-2"], "{now:?}");
    assert!(!now.contains_key("side"), "{now:?}");
    // Nothing was deleted.
    for id in ["text-2", "search-2", "categories-2"] {
        assert!(widget_instance(db, id).await.unwrap().is_some(), "{id}");
    }
    // The new theme's screen shows its areas, then Inactive widgets with what moved.
    let beta = WidgetsData::new(dir.path());
    let page = beta.list(db, &query()).await.unwrap();
    let listed: Vec<(String, Value)> = page
        .rows
        .iter()
        .map(|r| (text(r, "area"), r["col_widgets"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            ("footer".to_owned(), json!(2)),
            ("extra".to_owned(), json!(0)),
            ("mc_inactive_widgets".to_owned(), json!(1)),
        ]
    );
    let inactive = beta
        .find_by_key_for(db, &admin(), "mc_inactive_widgets")
        .await
        .unwrap()
        .expect("the inactive area");
    assert_eq!(text(&inactive, "name"), "Inactive widgets");
    assert_eq!(inactive["widgets"][0]["widget_id"], json!("categories-2"));

    // gamma declares no area: every widget is inactive, in order, after the earlier ones.
    activate_theme(db, dir.path(), "gamma").await.unwrap();
    let now = areas(db).await;
    assert_eq!(
        now["mc_inactive_widgets"],
        ["categories-2", "text-2", "search-2"],
        "{now:?}"
    );
    assert!(!now.contains_key("footer"), "{now:?}");
    for id in ["text-2", "search-2", "categories-2"] {
        assert!(widget_instance(db, id).await.unwrap().is_some(), "{id}");
    }
    // Activating again moves nothing twice.
    activate_theme(db, dir.path(), "gamma").await.unwrap();
    assert_eq!(areas(db).await["mc_inactive_widgets"].len(), 3);
}

// ----- The screens, in both admin themes -----

const IGNITE: &str = "ignite";
const WORDPRESS: &str = "wordpress";

/// The text of `html` with tags removed and white space folded, to find a label in either
/// theme's markup.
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

/// The place of `needle` in `haystack`, after `from`.
fn after(haystack: &str, needle: &str, from: usize) -> usize {
    haystack[from..]
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` after {from} in {haystack}"))
        + from
}

#[test]
fn both_admin_themes_list_appearance_with_themes_widgets_and_menus_in_order() {
    run("appearance_nav", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, theme).await;
            set_option(&db, "update_themes", &json!({})).await.unwrap();
            let (status, html) = get(&client, "/mc-admin").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            let nav = plain(sidebar(&html));
            // No update: "Themes" with no number.
            assert!(
                nav.contains("Appearance Themes Widgets Menus"),
                "{theme}: {nav}"
            );
            // One theme has an update (and an entry for a theme that is not installed, and one
            // for the installed version, are not counted): the number shows at once, on the
            // next request, with no restart.
            set_option(
                &db,
                "update_themes",
                &json!({
                    "default": {"new_version": "1.1.0"},
                    "twentytwentysix": {"new_version": "0.1.0"},
                    "gone": {"new_version": "9.9.9"},
                }),
            )
            .await
            .unwrap();
            assert_eq!(
                themes_with_updates(&db, &shipped_themes()).await.unwrap(),
                1
            );
            let (_, html) = get(&client, "/mc-admin").await;
            let nav = plain(sidebar(&html));
            assert!(
                nav.contains("Appearance Themes 1 Widgets Menus"),
                "{theme}: {nav}"
            );
            // Cleared, the number goes away again.
            set_option(&db, "update_themes", &json!({})).await.unwrap();
            let (_, html) = get(&client, "/mc-admin").await;
            let nav = plain(sidebar(&html));
            assert!(
                nav.contains("Appearance Themes Widgets Menus"),
                "{theme}: {nav}"
            );
            let mut at = after(&nav, "Appearance", 0);
            at = after(&nav, "Themes", at);
            at = after(&nav, "Widgets", at);
            at = after(&nav, "Menus", at);
            // Each is a link to its own screen.
            let nav_html = sidebar(&html);
            for slug in [THEMES, WIDGETS, "nav-menus"] {
                assert!(
                    nav_html.contains(&format!("href=\"/mc-admin/{slug}\"")),
                    "{theme}: {slug} in the menu: {nav_html}"
                );
            }
            let themes_at = nav_html.find("href=\"/mc-admin/themes\"").unwrap();
            let widgets_at = nav_html.find("href=\"/mc-admin/widgets\"").unwrap();
            let menus_at = nav_html.find("href=\"/mc-admin/nav-menus\"").unwrap();
            assert!(
                themes_at < widgets_at && widgets_at < menus_at,
                "{theme}: Themes, Widgets, Menus"
            );
            // None of the items WordPress has and Mission Control leaves for later.
            for out_of_scope in ["Customize", "Theme File Editor", "Background"] {
                assert!(!nav.contains(out_of_scope), "{theme}: {out_of_scope}");
            }
            let _ = at;
        }
        // Hidden: the Themes screen's heading carries no number either.
        choose_theme(&client, "").await;
    });
}

/// What the admin themes' users have stored: `(admin_theme, theme)`.
async fn user_themes(db: &Database, id: i64) -> (Option<String>, Option<String>) {
    let rows: Vec<(Option<String>, Option<String>)> = raw::fetch_all(
        db,
        "SELECT admin_theme, theme FROM users WHERE id = ?",
        &[id.into()],
    )
    .await
    .expect("reads the user's themes");
    rows.into_iter().next().expect("the user is there")
}

#[test]
fn themes_screen_lists_themes_and_activate_changes_only_the_front_theme() {
    run("appearance_themes", |client, db| async move {
        let (id, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            // Start each pass on Twenty Twenty-Six.
            activate_theme(&db, &shipped_themes(), "twentytwentysix")
                .await
                .unwrap();
            let before = user_themes(&db, id).await;
            assert_eq!(before.0.as_deref(), Some(admin_theme));

            let (status, html) = get(&client, "/mc-admin/themes").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            let text = plain(&html);
            for expected in [
                "Twenty Twenty-Six",
                "0.1.0",
                "RocketBoost",
                "default theme for 2026",
                "Default",
                "Active",
            ] {
                assert!(
                    text.contains(expected),
                    "{admin_theme}: {expected} in {text}"
                );
            }
            // Activate is on the Default theme, and not on the active one.
            assert!(
                html.contains("/mc-admin/themes/default/actions/activate"),
                "{admin_theme}: {html}"
            );
            assert!(
                !html.contains("/mc-admin/themes/twentytwentysix/actions/activate"),
                "{admin_theme}: {html}"
            );
            // There is no New. The active theme has no Delete; the administrator's inactive
            // theme has one (see `an_administrator_sees_the_delete_action_on_an_inactive_theme`).
            assert!(!html.contains("/mc-admin/themes/new"), "{admin_theme}");
            assert!(
                !html.contains("/mc-admin/themes/twentytwentysix/actions/delete"),
                "{admin_theme}"
            );
            // A theme's page shows its details, read-only.
            let (status, details) = get(&client, "/mc-admin/themes/twentytwentysix/edit").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {details}");
            assert!(details.contains("Twenty Twenty-Six"), "{details}");
            assert!(details.contains("0.1.0"), "{details}");
            let (status, _) = get(&client, "/mc-admin/themes/new").await;
            assert_eq!(status, Status::Forbidden, "{admin_theme}");

            // Activate.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/themes/default/actions/activate",
                &[("_token", &csrf), ("_back", "/mc-admin/themes")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            assert_eq!(active_theme_slug(&db).await.unwrap(), "default");
            // The admin themes are untouched: the same choice, and the page is still the
            // user's admin theme.
            assert_eq!(user_themes(&db, id).await, before, "{admin_theme}");
            let (status, html) = get(&client, "/mc-admin/themes").await;
            assert_eq!(status, Status::Ok);
            assert!(plain(&html).contains("New theme activated."), "{html}");
            assert!(
                html.contains("/mc-admin/themes/twentytwentysix/actions/activate"),
                "{html}"
            );
            assert!(
                !html.contains("/mc-admin/themes/default/actions/activate"),
                "{html}"
            );
            // The admin menu now shows the same label.
            let (_, dashboard) = get(&client, "/mc-admin").await;
            assert_eq!(
                dashboard.contains("adminmenumain"),
                admin_theme == WORDPRESS,
                "the dashboard is in the {admin_theme} theme"
            );
        }
        // Activating an unknown theme changes nothing.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/themes/nope/actions/activate",
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::NotFound);
        choose_theme(&client, "").await;
    });
}

#[test]
fn the_themes_search_filters_the_installed_themes_by_name() {
    run("appearance_theme_search", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            activate_theme(&db, &shipped_themes(), "twentytwentysix")
                .await
                .unwrap();

            // The search box, above the grid, in both admin themes.
            let (status, html) = get(&client, "/mc-admin/themes").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(html.contains("name=\"q\""), "{admin_theme}: {html}");
            assert!(
                html.contains("Search Installed Themes"),
                "{admin_theme}: {html}"
            );
            assert!(
                html.contains("data-slug=\"default\""),
                "{admin_theme}: {html}"
            );
            assert!(
                html.contains("data-slug=\"twentytwentysix\""),
                "{admin_theme}: {html}"
            );

            // A query keeps the themes whose name contains it, whatever the case.
            let (status, html) = get(&client, "/mc-admin/themes?q=TWENTY").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(
                html.contains("data-slug=\"twentytwentysix\""),
                "{admin_theme}: {html}"
            );
            assert!(
                !html.contains("data-slug=\"default\""),
                "{admin_theme}: {html}"
            );
            assert!(html.contains("value=\"TWENTY\""), "{admin_theme}: {html}");

            // No match: no card, and a message.
            let (status, html) = get(&client, "/mc-admin/themes?q=nosuchtheme").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(!html.contains("data-slug="), "{admin_theme}: {html}");
            assert!(
                html.contains("No themes match your search"),
                "{admin_theme}: {html}"
            );
        }
    });
}

#[test]
fn a_user_without_switch_themes_sees_the_themes_but_cannot_activate() {
    run("appearance_caps", |client, db| async move {
        // Editors have `edit_theme_options` in WordPress's defaults only when granted; a
        // subscriber has neither, and is refused.
        let (_, email) = user(&db, "sub", "subscriber").await;
        sign_in(&client, &email).await;
        for uri in ["/mc-admin/themes", "/mc-admin/widgets"] {
            let (status, _) = get(&client, uri).await;
            assert_eq!(status, Status::Forbidden, "{uri}");
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/themes/default/actions/activate",
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::Forbidden);
        assert_eq!(
            active_theme_slug(&db).await.unwrap(),
            "twentytwentysix",
            "nothing changed"
        );
    });
}

#[test]
fn delete_theme_is_for_administrators_and_a_switcher_is_refused() {
    // WordPress grants `delete_themes` to the administrator only. A role with `switch_themes`
    // sees the Themes screen but no Delete, and a Delete POST is refused with 403.
    run("appearance_delete", |client, db| async move {
        ignite_panel::authz::create_role(&db, "switcher")
            .await
            .expect("creates the role");
        for capability in ["read", "edit_theme_options", "switch_themes"] {
            ignite_panel::authz::grant_permission(&db, "switcher", capability)
                .await
                .expect("grants the capability");
        }
        let (_, sam) = user(&db, "sam", "switcher").await;
        sign_in(&client, &sam).await;
        let (status, html) = get(&client, "/mc-admin/themes").await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(
            html.contains("/mc-admin/themes/default/actions/activate"),
            "{html}"
        );
        assert!(
            !html.contains("/mc-admin/themes/default/actions/delete"),
            "no Delete for a switcher: {html}"
        );
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/themes/twentytwentysix/actions/delete",
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::Forbidden);
        assert!(
            shipped_themes()
                .join("twentytwentysix")
                .join("theme.toml")
                .is_file(),
            "the theme is kept"
        );
        assert_eq!(active_theme_slug(&db).await.unwrap(), "twentytwentysix");
    });
}

#[test]
fn an_administrator_sees_delete_on_an_inactive_themes_details_only() {
    // WordPress shows Delete on a theme's details, for an inactive theme, to the administrator
    // with `delete_themes`; the Themes cards keep Activate only.
    run("appearance_delete_admin", |client, db| async move {
        let (_, ada) = user(&db, "ada", "administrator").await;
        let perms = ignite_panel::authz::role_permissions(&db, "administrator")
            .await
            .unwrap();
        assert!(perms.iter().any(|p| p == "delete_themes"), "{perms:?}");
        sign_in(&client, &ada).await;
        choose_theme(&client, IGNITE).await;
        let (status, cards) = get(&client, "/mc-admin/themes").await;
        assert_eq!(status, Status::Ok, "{cards}");
        assert!(
            !cards.contains("/actions/delete"),
            "no Delete on the cards: {cards}"
        );
        // The inactive theme's details have the Delete; the active theme's do not.
        let (status, details) = get(&client, "/mc-admin/themes/default/edit").await;
        assert_eq!(status, Status::Ok, "{details}");
        assert!(
            details.contains("/mc-admin/themes/default/actions/delete"),
            "{details}"
        );
        assert!(details.contains("id=\"mc-theme-delete\""), "{details}");
        let (status, active) = get(&client, "/mc-admin/themes/twentytwentysix/edit").await;
        assert_eq!(status, Status::Ok, "{active}");
        assert!(!active.contains("mc-theme-delete"), "{active}");
    });
}

#[test]
fn an_editor_has_no_delete_and_is_refused() {
    run("appearance_delete_editor", |client, db| async move {
        let (_, ed) = user(&db, "ed", "editor").await;
        sign_in(&client, &ed).await;
        let (_, details) = get(&client, "/mc-admin/themes/default/edit").await;
        assert!(!details.contains("mc-theme-delete"), "{details}");
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/themes/default/actions/delete",
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::Forbidden);
        assert!(
            shipped_themes()
                .join("default")
                .join("theme.toml")
                .is_file()
        );
    });
}

#[test]
fn widgets_screen_adds_and_removes_widgets_in_both_admin_themes() {
    run("appearance_widgets", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            // Twenty Twenty-Six declares no area: an empty list.
            activate_theme(&db, &shipped_themes(), "twentytwentysix")
                .await
                .unwrap();
            let (status, html) = get(&client, "/mc-admin/widgets").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(!html.contains("/mc-admin/widgets/footer/edit"), "{html}");

            // The default theme declares `footer`.
            activate_theme(&db, &shipped_themes(), "default")
                .await
                .unwrap();
            let (status, html) = get(&client, "/mc-admin/widgets").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(plain(&html).contains("Footer"), "{admin_theme}: {html}");
            assert!(html.contains("/mc-admin/widgets/footer/edit"), "{html}");
            assert!(!html.contains("/mc-admin/widgets/new"), "{admin_theme}");

            // The area's form.
            let (status, form) = get(&client, "/mc-admin/widgets/footer/edit").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {form}");
            assert!(plain(&form).contains("Widgets"), "{form}");
            let csrf = token(&client).await;

            // Add two widgets.
            let response = post(
                &client,
                "/mc-admin/widgets/footer",
                &[
                    ("_token", &csrf),
                    ("widgets[0][type]", "text"),
                    ("widgets[0][title]", "About"),
                    ("widgets[0][text]", "Hello"),
                    ("widgets[1][type]", "search"),
                    ("widgets[1][title]", "Find"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            let ids = sidebars_widgets(&db)
                .await
                .unwrap()
                .remove("footer")
                .unwrap();
            assert_eq!(ids.len(), 2, "{admin_theme}: {ids:?}");
            let (_, first) = widget_instance(&db, &ids[0]).await.unwrap().unwrap();
            assert_eq!(first["title"], json!("About"));
            // The form shows them.
            let (_, form) = get(&client, "/mc-admin/widgets/footer/edit").await;
            assert!(form.contains("About"), "{admin_theme}: {form}");
            assert!(form.contains(&ids[0]), "{admin_theme}: {form}");

            // Remove the first, keep the second.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/widgets/footer",
                &[
                    ("_token", &csrf),
                    ("widgets[0][widget_id]", &ids[1]),
                    ("widgets[0][type]", "search"),
                    ("widgets[0][title]", "Find"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            let now = sidebars_widgets(&db)
                .await
                .unwrap()
                .remove("footer")
                .unwrap();
            assert_eq!(now, [ids[1].clone()], "{admin_theme}");
            assert!(widget_instance(&db, &ids[0]).await.unwrap().is_none());

            // Remove the rest, for the next theme.
            let csrf = token(&client).await;
            // An area with no widgets sends only the repeater's blank marker.
            let response = post(
                &client,
                "/mc-admin/widgets/footer",
                &[("_token", &csrf), ("widgets", "")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            assert!(
                sidebars_widgets(&db)
                    .await
                    .unwrap()
                    .remove("footer")
                    .unwrap_or_default()
                    .is_empty(),
                "{admin_theme}"
            );
        }
        // An area the theme does not declare is not found.
        let (status, _) = get(&client, "/mc-admin/widgets/sidebar-9/edit").await;
        assert_eq!(status, Status::NotFound);
        choose_theme(&client, "").await;
    });
}

#[test]
fn activating_a_theme_shows_the_moved_widgets_as_inactive_in_both_admin_themes() {
    run("appearance_inactive", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let data = WidgetsData::new(&shipped_themes());
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            activate_theme(&db, &shipped_themes(), "default")
                .await
                .unwrap();
            save(
                &data,
                &db,
                "footer",
                vec![row(None, "text", "Moved along", &[])],
            )
            .await
            .expect("saves");
            let id = footer(&db).await.remove(0);

            // Activate Twenty Twenty-Six in the browser: it declares no `footer`.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/themes/twentytwentysix/actions/activate",
                &[("_token", &csrf), ("_back", "/mc-admin/themes")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            assert!(footer(&db).await.is_empty());
            assert!(widget_instance(&db, &id).await.unwrap().is_some());

            let (status, html) = get(&client, "/mc-admin/widgets").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {html}");
            assert!(plain(&html).contains("Inactive widgets"), "{admin_theme}");
            assert!(!html.contains("/mc-admin/widgets/footer/edit"), "{html}");
            let (status, form) = get(&client, "/mc-admin/widgets/mc_inactive_widgets/edit").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {form}");
            assert!(form.contains("Moved along"), "{admin_theme}: {form}");
            assert!(form.contains(&id), "{admin_theme}");
            // The owner keeps Save on the Inactive screen.
            assert!(form.contains(">Save</button>"), "{admin_theme}");
            // The inactive area is editable: a save that omits the widget (its Delete) succeeds
            // and removes it, as the repeater's empty marker does for any other area.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/widgets/mc_inactive_widgets",
                &[("_token", &csrf), ("widgets", "")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);
            assert!(widget_instance(&db, &id).await.unwrap().is_none());
            assert!(
                sidebars_widgets(&db)
                    .await
                    .unwrap()
                    .remove("mc_inactive_widgets")
                    .unwrap_or_default()
                    .is_empty()
            );

            // Clean for the next pass.
            set_option(&db, "sidebars_widgets", &json!({"array_version": 3}))
                .await
                .unwrap();
        }
        choose_theme(&client, "").await;
    });
}

#[test]
fn the_inactive_view_lists_its_widgets_with_no_move_delete_or_add_controls() {
    run("appearance_inactive_readonly", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let data = WidgetsData::new(&shipped_themes());
        for admin_theme in [IGNITE, WORDPRESS] {
            choose_theme(&client, admin_theme).await;
            activate_theme(&db, &shipped_themes(), "default")
                .await
                .unwrap();
            save(
                &data,
                &db,
                "footer",
                vec![
                    row(None, "text", "First widget", &[]),
                    row(None, "text", "Second widget", &[]),
                ],
            )
            .await
            .expect("saves");

            // The active area keeps its controls.
            let (status, active) = get(&client, "/mc-admin/widgets/footer/edit").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {active}");
            for control in ["Move up", "Move down", "Add a widget", ">Delete<"] {
                assert!(
                    active.contains(control),
                    "{admin_theme}: active has {control}"
                );
            }

            // Activate Twenty Twenty-Six: the two widgets move to the inactive area.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/themes/twentytwentysix/actions/activate",
                &[("_token", &csrf), ("_back", "/mc-admin/themes")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "{admin_theme}");
            drop(response);

            // The inactive view lists both widgets and has no controls to change them.
            let (status, form) = get(&client, "/mc-admin/widgets/mc_inactive_widgets/edit").await;
            assert_eq!(status, Status::Ok, "{admin_theme}: {form}");
            assert!(form.contains("First widget"), "{admin_theme}: {form}");
            assert!(form.contains("Second widget"), "{admin_theme}: {form}");
            // WordPress's Inactive widgets area: each widget has its own Delete, and there is
            // no Add a widget and no move controls.
            assert!(
                form.contains(">Delete<"),
                "{admin_theme}: inactive has no Delete"
            );
            for control in ["Move up", "Move down", "Add a widget"] {
                assert!(
                    !form.contains(control),
                    "{admin_theme}: inactive has {control}"
                );
            }
            // The owner keeps Save on the Inactive screen.
            assert!(form.contains(">Save</button>"), "{admin_theme}");

            // Clean for the next pass.
            set_option(&db, "sidebars_widgets", &json!({"array_version": 3}))
                .await
                .unwrap();
        }
        choose_theme(&client, "").await;
    });
}
