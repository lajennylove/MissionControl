//! The installer's fixes after the QA round, each as WordPress answers it:
//!
//! - The site title may be empty: WordPress's `wp-admin/install` checks the username, the
//!   passwords and the email, never the title, and `wp_install` stores it as it is.
//! - A repeated install on an installed site answers WordPress's "Already Installed" page with
//!   a `200` (`install` checks `is_blog_installed()` first, for every step), not the admin's
//!   503 page.
//! - `/favicon.ico` redirects (`302`) to the site's favicon, as WordPress's `do_favicon`
//!   redirects to the site icon, also when a page was given that slug; a site with no icon gets
//!   the Mission Control favicon.
//!
//! Each test runs the wizard on SQLite in its own folder, then starts the installed app from the
//! `.env` it wrote. The test process's `DATABASE_URL`, which Ignite reads, is not
//! the installed database, so the admin is not mounted: the Already Installed page has no Log In
//! link (`install_admin.rs` checks the link with the admin mounted, on every database).

use std::path::Path;

use mission_control::{AppOptions, rocket_with_options};
use mission_control_app::install::wizard::TOKEN_FIELD;
use mission_control_app::restart::RestartHandle;
use mission_control_app::setup::{INSTALL_PATH, Mode, setup_rocket_with_restart};
use mission_control_core::config::Config;
use mission_control_core::content::{
    NewPost, Post, PostStatus, get_option, set_option, set_post_meta,
};
use mission_control_testing::unique_email;
use orbit_orm::{Database, raw};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rocket::http::uri::Host;
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::{Client, LocalResponse};
use serde_json::json;

/// The start-up restore for `config`, with the binary's bundle, on the installed database.
async fn restore_at_start(config: &Config) {
    let db = Database::connect(&config.database_url).await.unwrap();
    mission_control_core::bundle::restore(
        &db,
        &config.themes_dir,
        &config.plugins_dir,
        &mission_control_app::install::bundle::embedded(),
    )
    .await
    .expect("the start-up restore");
    db.close().await;
}

/// The administrator password the tests type.
const ADMIN_PASSWORD: &str = "admin-pw-Install-Fix-5519";

/// WordPress's Already Installed message, with Mission Control's name.
const ALREADY_INSTALLED: &str = "You appear to have already installed Mission Control. To \
                                 reinstall please clear your old database tables first.";

/// Where `/favicon.ico` redirects a site with no site icon: the Mission Control favicon, as
/// WordPress's `do_favicon` falls back to its own logo.
const FAVICON: &str = "/mc-includes/images/favicon-32.png";

fn form(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                utf8_percent_encode(k, NON_ALPHANUMERIC),
                utf8_percent_encode(v, NON_ALPHANUMERIC)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The value of the hidden field `name` in a page.
fn hidden(page: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let start = page
        .find(&marker)
        .unwrap_or_else(|| panic!("the page has a {name} field:\n{page}"))
        + marker.len();
    let end = start + page[start..].find('"').expect("the value ends");
    page[start..end].to_owned()
}

async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

async fn post<'c>(client: &'c Client, uri: &str, fields: &[(&str, &str)]) -> LocalResponse<'c> {
    let mut request = client
        .post(uri.to_owned())
        .header(ContentType::Form)
        .body(form(fields));
    request
        .inner_mut()
        .set_host(Host::parse("example.test").expect("a valid host"));
    request.dispatch().await
}

/// Runs the wizard on SQLite in `dir` with the site title `title`, and returns the finished
/// page and the configuration of the `.env` it wrote.
async fn install(dir: &Path, title: &str) -> (String, Config) {
    let handle = RestartHandle::new();
    let client = Client::tracked(setup_rocket_with_restart(dir, &handle))
        .await
        .expect("setup mode ignites");
    let token = hidden(&get(&client, INSTALL_PATH).await.1, TOKEN_FIELD);
    let response = post(
        &client,
        &format!("{INSTALL_PATH}?step=1"),
        &[(TOKEN_FIELD, &token), ("driver", "sqlite")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let choice = hidden(
        &get(&client, &format!("{INSTALL_PATH}?step=2")).await.1,
        "database_choice",
    );
    let response = post(
        &client,
        &format!("{INSTALL_PATH}?step=2"),
        &[
            (TOKEN_FIELD, &token),
            ("database_choice", &choice),
            ("weblog_title", title),
            ("user_name", "admin"),
            ("admin_password", ADMIN_PASSWORD),
            ("admin_password2", ADMIN_PASSWORD),
            ("admin_email", "owner@example.com"),
        ],
    )
    .await;
    let status = response.status();
    let page = response.into_string().await.unwrap_or_default();
    assert_eq!(status, Status::Ok, "{page}");
    assert!(handle.requested(), "the finish asks for the restart");
    let mut config = match Mode::from_lookup(Some(&dir.join(".env")), |_| None) {
        Ok(Mode::Normal(config)) => config,
        other => panic!("the new .env starts normal mode, got {other:?}"),
    };
    // The install folder is the working directory, so the themes are its `themes/` folder, as
    // the installer leaves them (not the repository's).
    config.themes_dir = dir.join("themes");
    config.plugins_dir = dir.join("plugins");
    config.uploads_dir = dir.join("uploads");
    (page, config)
}

/// The installed app for `config`.
async fn installed_app(config: Config) -> Client {
    Client::tracked(rocket_with_options(config, AppOptions::default()))
        .await
        .expect("the installed app ignites")
}

#[rocket::async_test]
async fn an_empty_site_title_installs_as_wordpress_does() {
    let dir = tempfile::tempdir().unwrap();
    let (page, config) = install(dir.path(), "   ").await;
    assert!(page.contains("Success!"), "{page}");
    let db = Database::connect(&config.database_url).await.unwrap();
    assert_eq!(
        get_option(&db, "blogname").await.unwrap(),
        Some(json!("")),
        "WordPress stores the trimmed, empty title"
    );
    db.close().await;
}

#[rocket::async_test]
async fn a_repeated_install_answers_already_installed() {
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Fixed Site").await;
    let client = installed_app(config).await;

    for uri in [INSTALL_PATH.to_owned(), format!("{INSTALL_PATH}?step=2")] {
        let (status, page) = get(&client, &uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {page}");
        assert!(page.contains("<h1>Already Installed</h1>"), "{page}");
        assert!(page.contains(ALREADY_INSTALLED), "{page}");
        assert!(page.contains("href=\"http://example.test\""), "{page}");
        assert!(!page.contains("The admin is not available"), "{page}");
        // The admin is not mounted (`DATABASE_URL` is not this database): no login to link to.
        assert!(!page.contains("Log In"), "{page}");
        assert!(!page.contains("<form"), "{page}");
    }
    // A form sent to any step gets the same page, and changes nothing.
    for step in ["1", "2"] {
        let response = post(
            &client,
            &format!("{INSTALL_PATH}?step={step}"),
            &[("weblog_title", "Other"), ("driver", "sqlite")],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let page = response.into_string().await.unwrap_or_default();
        assert!(page.contains(ALREADY_INSTALLED), "{page}");
    }
    // The rest of the admin path still answers the admin's 503 page.
    let (status, page) = get(&client, "/mc-admin").await;
    assert_eq!(status, Status::ServiceUnavailable, "{page}");
}

#[rocket::async_test]
async fn the_favicon_redirects_ahead_of_a_page_with_its_slug() {
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Favicon Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    raw::execute(
        &db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["Ann".into(), unique_email("ann").into(), "hash".into()],
    )
    .await
    .expect("inserts the author");
    let author: i64 = raw::fetch_scalar(&db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the author id");
    let page = Post::create(
        &db,
        NewPost {
            status: PostStatus::Publish,
            title: "favicon.ico".to_owned(),
            slug: "favicon.ico".to_owned(),
            content: "A page named after the favicon.".to_owned(),
            ..NewPost::new(author, "page")
        },
    )
    .await
    .expect("creates the page");
    // As WordPress's `sanitize_title`, the dot becomes a hyphen: no post has the favicon's path.
    assert_eq!(page.slug, "favicon-ico");
    db.close().await;

    let client = installed_app(config).await;
    // WordPress answers `/favicon.ico` with a redirect, not the file (`do_favicon`).
    let response = client.get("/favicon.ico").dispatch().await;
    assert_eq!(response.status(), Status::Found);
    assert_eq!(response.headers().get_one("Location"), Some(FAVICON));
    // The redirect's target is the favicon itself.
    let response = client.get(FAVICON).dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(response.content_type(), Some(ContentType::PNG));
    // The page is still reachable at its own address.
    let (status, body) = get(&client, &format!("/?page_id={}", page.id)).await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(body.contains("A page named after the favicon."), "{body}");
}

#[rocket::async_test]
async fn the_favicon_redirects_to_the_site_icon() {
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Icon Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    raw::execute(
        &db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["Ann".into(), unique_email("ann").into(), "hash".into()],
    )
    .await
    .expect("inserts the author");
    let author: i64 = raw::fetch_scalar(&db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the author id");
    let icon = Post::create(
        &db,
        NewPost {
            status: PostStatus::Inherit,
            title: "icon".to_owned(),
            mime_type: "image/png".to_owned(),
            ..NewPost::new(author, "attachment")
        },
    )
    .await
    .expect("creates the attachment");
    set_post_meta(
        &db,
        icon.id,
        "_wp_attached_file",
        &json!("2026/11/icon.png"),
    )
    .await
    .expect("stores the file");
    // As WordPress's `get_site_icon_url( 32 )`: the smallest size that covers 32 by 32.
    set_post_meta(
        &db,
        icon.id,
        "_wp_attachment_metadata",
        &json!({
            "width": 512, "height": 512, "file": "2026/11/icon.png", "filesize": 1000,
            "sizes": {
                "thumbnail": {"file": "icon-150x150.png", "width": 150, "height": 150,
                              "mime-type": "image/png", "filesize": 100},
                "tiny": {"file": "icon-16x16.png", "width": 16, "height": 16,
                         "mime-type": "image/png", "filesize": 10},
            },
        }),
    )
    .await
    .expect("stores the metadata");
    set_option(&db, "site_icon", &json!(icon.id))
        .await
        .expect("sets the site icon");
    db.close().await;

    let client = installed_app(config).await;
    let response = client.get("/favicon.ico").dispatch().await;
    assert_eq!(response.status(), Status::Found);
    assert_eq!(
        response.headers().get_one("Location"),
        Some("/mc-content/uploads/2026/11/icon-150x150.png")
    );
}

#[rocket::async_test]
async fn a_fresh_install_leaves_its_default_themes_and_serves_the_front_end() {
    // A fresh install folder has no `themes/` folder: the installer copies the bundled themes
    // into it, so the front end (the default theme, `twentytwentysix`) loads on the first start.
    let dir = tempfile::tempdir().unwrap();
    assert!(!dir.path().join("themes").exists());
    let (page, config) = install(dir.path(), "Fresh Site").await;
    assert!(page.contains("Success!"), "{page}");
    for slug in ["twentytwentysix", "default"] {
        assert!(
            dir.path()
                .join("themes")
                .join(slug)
                .join("theme.toml")
                .is_file(),
            "the installer copied the {slug} theme"
        );
    }
    let client = installed_app(config).await;
    let (status, body) = get(&client, "/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(body.contains("<html"), "{body}");
}

#[rocket::async_test]
async fn a_theme_without_a_manifest_stops_start_up_with_an_error() {
    // The start-up error is returned, not a panic: Rocket fails to ignite and the binary
    // reports it.
    let dir = tempfile::tempdir().unwrap();
    let (_, mut config) = install(dir.path(), "Broken Theme Site").await;
    let themes = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(themes.path().join("twentytwentysix")).unwrap();
    config.themes_dir = themes.path().to_path_buf();
    // Displaying Rocket's error marks it handled; an unhandled one panics when dropped.
    let error = match Client::tracked(rocket_with_options(config, AppOptions::default())).await {
        Ok(_) => panic!("a theme with no theme.toml must stop the app at start"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("fairing"), "{error}");
}

#[rocket::async_test]
async fn an_install_without_its_themes_folder_gets_them_at_start_up() {
    // An install made before the installer shipped its themes has no `themes/` folder. The
    // start-up repair copies the bundled themes in, and the front end then serves.
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Old Site").await;
    std::fs::remove_dir_all(dir.path().join("themes")).unwrap();
    restore_at_start(&config).await;
    for slug in ["twentytwentysix", "default"] {
        assert!(
            dir.path()
                .join("themes")
                .join(slug)
                .join("theme.toml")
                .is_file(),
            "the start-up repair restored the {slug} theme"
        );
    }
    let client = installed_app(config).await;
    let (status, body) = get(&client, "/").await;
    assert_eq!(status, Status::Ok, "{body}");
}

#[rocket::async_test]
async fn a_theme_folder_that_exists_is_never_touched_at_start_up() {
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Owner Site").await;
    let themes = dir.path().join("themes");
    std::fs::write(
        themes.join("twentytwentysix").join("owner-marker.txt"),
        "keep me",
    )
    .unwrap();
    std::fs::write(
        themes.join("twentytwentysix").join("theme.toml"),
        "name = \"Owner\"\n",
    )
    .unwrap();
    // A bundled theme that is missing is restored; the existing one is left as it is.
    std::fs::remove_dir_all(themes.join("default")).unwrap();
    restore_at_start(&config).await;
    assert_eq!(
        std::fs::read_to_string(themes.join("twentytwentysix").join("owner-marker.txt")).unwrap(),
        "keep me"
    );
    assert_eq!(
        std::fs::read_to_string(themes.join("twentytwentysix").join("theme.toml")).unwrap(),
        "name = \"Owner\"\n"
    );
    assert!(themes.join("default").join("theme.toml").is_file());
}

#[rocket::async_test]
async fn a_missing_active_theme_falls_back_to_the_default_and_is_saved_as_it() {
    // The saved theme's folder is gone. As WordPress's validate_current_theme does, the front
    // end serves the bundled default (no panic), and the saved theme is switched to it.
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Fallback Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    set_option(&db, "stylesheet", &json!("missing-theme"))
        .await
        .unwrap();
    db.close().await;

    let client = installed_app(config.clone()).await;
    let (status, body) = get(&client, "/").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(body.contains("<html"), "{body}");

    let db = Database::connect(&config.database_url).await.unwrap();
    assert_eq!(
        get_option(&db, "stylesheet").await.unwrap(),
        Some(json!("twentytwentysix")),
        "the saved theme is the default now"
    );
    db.close().await;
}

#[rocket::async_test]
async fn a_fresh_install_activates_no_bundled_plugin() {
    // Bundled plugins are copied in inactive, as WordPress ships them: no plugin is active on
    // a fresh install (the `active_plugins` option is unset or empty).
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Plugin Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    let active = get_option(&db, mission_control_core::plugins::ACTIVE_PLUGINS_OPTION)
        .await
        .unwrap();
    db.close().await;
    assert!(
        active.is_none() || active == Some(json!([])),
        "no plugin is active after the install: {active:?}"
    );
}

/// A bundled theme and a bundled plugin the tests use as the bundle, so that a restore is
/// checked on folders the binary does not ship.
const FAKE_THEME: &[(&str, &[u8])] = &[("fake-theme/theme.toml", b"name = \"Fake\"\n")];
const FAKE_PLUGIN: &[(&str, &[u8])] = &[
    ("fake-plugin/plugin.toml", b"name = \"Fake plugin\"\n"),
    ("fake-plugin/src/lib.rs", b"// fake\n"),
];

fn fake_bundle() -> mission_control_core::bundle::Bundle {
    mission_control_core::bundle::Bundle {
        themes: FAKE_THEME,
        plugins: FAKE_PLUGIN,
    }
}

#[rocket::async_test]
async fn a_bundled_item_the_owner_deleted_is_not_restored_at_start_up() {
    use mission_control_core::bundle;
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Deleted Items").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    // The fake items are taken, then the owner deletes them.
    let taken = bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert_eq!(taken, vec!["theme:fake-theme", "plugin:fake-plugin"]);
    std::fs::remove_dir_all(config.themes_dir.join("fake-theme")).unwrap();
    std::fs::remove_dir_all(config.plugins_dir.join("fake-plugin")).unwrap();
    bundle::record_deleted(&db, "theme", "fake-theme")
        .await
        .unwrap();
    bundle::record_deleted(&db, "plugin", "fake-plugin")
        .await
        .unwrap();

    let again = bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert!(!config.themes_dir.join("fake-theme").exists());
    assert!(!config.plugins_dir.join("fake-plugin").exists());
    db.close().await;
}

#[rocket::async_test]
async fn a_missing_bundled_item_that_was_never_deleted_is_restored() {
    use mission_control_core::bundle;
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Missing Items").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    // The folder goes (by hand, say), but the owner never deleted the item.
    std::fs::remove_dir_all(config.themes_dir.join("fake-theme")).unwrap();
    let restored = bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert_eq!(restored, vec!["theme:fake-theme"]);
    assert!(
        config
            .themes_dir
            .join("fake-theme")
            .join("theme.toml")
            .is_file()
    );
    db.close().await;
}

#[rocket::async_test]
async fn a_new_bundled_item_after_install_is_restored_and_recorded() {
    use mission_control_core::bundle;
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Upgraded Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    // The fake items were not in the bundle when the install was made: they are new.
    let state = bundle::state(&db).await.unwrap();
    assert!(!state.installed.contains("theme:fake-theme"));
    let restored = bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert_eq!(restored.len(), 2);
    let state = bundle::state(&db).await.unwrap();
    assert!(state.installed.contains("theme:fake-theme"));
    assert!(state.installed.contains("plugin:fake-plugin"));
    db.close().await;
}

#[rocket::async_test]
async fn an_existing_bundled_folder_is_never_overwritten() {
    use mission_control_core::bundle;
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Owner Folders").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    let theme = config.themes_dir.join("fake-theme");
    std::fs::write(theme.join("theme.toml"), "name = \"Owner\"\n").unwrap();
    std::fs::write(theme.join("owner-marker.txt"), "keep me").unwrap();
    let restored = bundle::restore(&db, &config.themes_dir, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert!(restored.is_empty(), "{restored:?}");
    assert_eq!(
        std::fs::read_to_string(theme.join("theme.toml")).unwrap(),
        "name = \"Owner\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(theme.join("owner-marker.txt")).unwrap(),
        "keep me"
    );
    db.close().await;
}

#[rocket::async_test]
async fn an_empty_bundle_restores_nothing_and_the_app_restores_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Empty Bundle").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    let none = mission_control_core::bundle::restore(
        &db,
        &config.themes_dir,
        &config.plugins_dir,
        &mission_control_core::bundle::Bundle::default(),
    )
    .await
    .unwrap();
    assert!(none.is_empty());
    db.close().await;

    // The app restores its bundle when it starts: the fake theme is missing, so it is restored.
    let options = mission_control::AppOptions {
        bundled: Some(fake_bundle()),
        ..mission_control::AppOptions::default()
    };
    let client = Client::tracked(rocket_with_options(config.clone(), options))
        .await
        .expect("the app starts");
    drop(client);
    assert!(
        config
            .themes_dir
            .join("fake-theme")
            .join("theme.toml")
            .is_file()
    );
}

#[rocket::async_test]
async fn a_theme_is_deleted_only_when_inactive_and_the_default_is_never_deleted() {
    use mission_control_core::admin::{DeleteThemeError, delete_theme, themes_resource};
    use mission_control_core::bundle;
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Theme Delete").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    let themes = config.themes_dir.clone();
    // An administrator holds `delete_themes`.
    let admin = ignite_panel::ignite_core::ActingUser::new(1, "Ann", "ann@example.test")
        .with_ability("delete_themes");
    // The fake theme is installed (and recorded), so there is a non-default theme to delete.
    bundle::restore(&db, &themes, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();

    // The active theme is refused, and its folder stays.
    set_option(&db, "stylesheet", &json!("fake-theme"))
        .await
        .unwrap();
    assert!(matches!(
        delete_theme(&db, &themes, "fake-theme", &admin).await,
        Err(DeleteThemeError::Active)
    ));
    assert!(themes.join("fake-theme").join("theme.toml").is_file());

    // The default theme is refused, whether or not it is active.
    assert!(matches!(
        delete_theme(&db, &themes, "twentytwentysix", &admin).await,
        Err(DeleteThemeError::Default)
    ));
    assert!(matches!(
        delete_theme(&db, &themes, "missing-theme", &admin).await,
        Err(DeleteThemeError::NotInstalled)
    ));

    // Inactive: the owner's delete removes it and records it, so the start-up restore skips it.
    set_option(&db, "stylesheet", &json!("twentytwentysix"))
        .await
        .unwrap();
    delete_theme(&db, &themes, "fake-theme", &admin)
        .await
        .unwrap();
    assert!(!themes.join("fake-theme").exists());
    assert!(
        bundle::state(&db)
            .await
            .unwrap()
            .deleted
            .contains("theme:fake-theme")
    );
    let restored = bundle::restore(&db, &themes, &config.plugins_dir, &fake_bundle())
        .await
        .unwrap();
    assert!(restored.is_empty(), "{restored:?}");
    assert!(!themes.join("fake-theme").exists());

    // The Themes screen's Delete asks the owner first: the action requires a confirmation.
    let resource = themes_resource(&themes, "Themes");
    let delete = resource
        .row_actions
        .iter()
        .find(|action| action.name() == "delete")
        .expect("the Themes screen has a Delete action");
    assert!(
        delete.confirmation().is_some(),
        "the Delete action asks for a confirmation"
    );
    db.close().await;
}

#[rocket::async_test]
async fn a_user_with_switch_themes_but_not_delete_themes_cannot_delete_a_theme() {
    // WordPress grants `delete_themes` to the administrator only: a switcher is refused, and
    // the theme's folder is kept.
    use mission_control_core::admin::{DeleteThemeError, delete_theme};
    let dir = tempfile::tempdir().unwrap();
    let (_, config) = install(dir.path(), "Switcher Site").await;
    let db = Database::connect(&config.database_url).await.unwrap();
    let themes = config.themes_dir.clone();
    bundle_restore_fake(&db, &config).await;
    let switcher = ignite_panel::ignite_core::ActingUser::new(2, "Sam", "sam@example.test")
        .with_ability("switch_themes")
        .with_ability("edit_theme_options");
    assert!(matches!(
        delete_theme(&db, &themes, "fake-theme", &switcher).await,
        Err(DeleteThemeError::NotAllowed)
    ));
    assert!(
        themes.join("fake-theme").join("theme.toml").is_file(),
        "the theme is kept"
    );
    assert!(
        !mission_control_core::bundle::state(&db)
            .await
            .unwrap()
            .deleted
            .contains("theme:fake-theme")
    );
    db.close().await;
}

/// Installs the fake theme (and records it) for `config`.
async fn bundle_restore_fake(db: &Database, config: &Config) {
    mission_control_core::bundle::restore(
        db,
        &config.themes_dir,
        &config.plugins_dir,
        &fake_bundle(),
    )
    .await
    .unwrap();
}
