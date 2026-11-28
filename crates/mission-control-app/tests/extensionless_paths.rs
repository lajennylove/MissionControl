//! The admin's addresses carry no `.php`: the installer is at `/mc-admin/install`, the media
//! endpoints at `/mc-admin/admin-ajax` and `/mc-admin/async-upload`, the profile at
//! `/mc-admin/profile` and the sign-in at `/mc-admin/login`. Every old `.php` address answers `301`
//! to the new one, keeping the query string, for
//! a signed-out visitor too, in setup mode, on an installed site and in both admin themes.
//!
//! The setup-mode and SQLite tests always run. The panel flows (the themes, the profile page, the
//! sign-in redirect) run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use std::path::Path;

use admin_support::{choose_theme, get, location, run, sign_in, user};
use mission_control::legacy::REDIRECTS;
use mission_control::{AppOptions, rocket_with_options};
use mission_control_app::install::run::run_migrations;
use mission_control_app::setup::{INSTALL_PATH, setup_rocket};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::set_option;
use mission_control_testing::scratch_database;
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::Client;
use serde_json::json;

/// Each old address, the address it goes to, and a query string it must keep.
const OLD: &[(&str, &str, &str)] = &[
    ("/mc-admin/install.php", "/mc-admin/install", "step=2"),
    (
        "/mc-admin/admin-ajax.php",
        "/mc-admin/admin-ajax",
        "action=query-attachments&search=a%20b&page=2",
    ),
    (
        "/mc-admin/async-upload.php",
        "/mc-admin/async-upload",
        "post_id=7",
    ),
    ("/mc-admin/profile.php", "/mc-admin/profile", "updated=1"),
    ("/mc-admin/login.php", "/mc-admin/login", "redirect_to=%2Fx"),
];

/// Asserts that every old address answers `301` to its new address, with and without a query
/// string, and that a `POST` keeps its method with a `308`.
async fn assert_redirects(client: &Client) {
    for (old, new, query) in OLD {
        let response = client.get(*old).dispatch().await;
        assert_eq!(response.status(), Status::MovedPermanently, "GET {old}");
        assert_eq!(
            response.headers().get_one("Location"),
            Some(*new),
            "GET {old}"
        );

        let uri = format!("{old}?{query}");
        let response = client.get(uri.clone()).dispatch().await;
        assert_eq!(response.status(), Status::MovedPermanently, "GET {uri}");
        assert_eq!(
            response.headers().get_one("Location"),
            Some(format!("{new}?{query}").as_str()),
            "GET {uri}"
        );
    }
    for (old, new, query) in OLD {
        let response = client
            .post(format!("{old}?{query}"))
            .header(ContentType::Form)
            .body("a=b")
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::PermanentRedirect, "POST {old}");
        assert_eq!(
            response.headers().get_one("Location"),
            Some(format!("{new}?{query}").as_str()),
            "POST {old}"
        );
    }
}

/// The values of the attributes that hold an address (`href`, `action`, `src`, `data-ajax`) in
/// `html` that contain `.php`.
fn php_addresses(html: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut parts = html.split('"');
    let mut before = parts.next().unwrap_or_default();
    while let Some(value) = parts.next() {
        let attribute = ["href=", "action=", "src=", "data-ajax=", "data-admin="];
        if attribute.iter().any(|a| before.ends_with(a)) && value.contains(".php") {
            found.push(value.to_owned());
        }
        before = parts.next().unwrap_or_default();
    }
    found
}

#[test]
fn the_redirect_table_has_every_old_address_once() {
    let mut old: Vec<&str> = REDIRECTS.iter().map(|(old, _)| *old).collect();
    old.sort_unstable();
    old.dedup();
    assert_eq!(old.len(), REDIRECTS.len());
    for (path, new, _) in OLD {
        assert!(REDIRECTS.contains(&(*path, *new)), "{path}");
    }
    assert_eq!(OLD.len(), REDIRECTS.len());
    for (_, new) in REDIRECTS {
        assert!(!new.contains(".php"), "{new}");
    }
}

#[rocket::async_test]
async fn setup_mode_redirects_the_old_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::tracked(setup_rocket(dir.path())).await.unwrap();
    assert_redirects(&client).await;
}

#[rocket::async_test]
async fn setup_mode_sends_the_admin_to_the_extensionless_installer() {
    assert_eq!(INSTALL_PATH, "/mc-admin/install");
    let dir = tempfile::tempdir().unwrap();
    let client = Client::tracked(setup_rocket(dir.path())).await.unwrap();
    for path in ["/mc-admin/", "/mc-admin", "/mc-admin/dashboard", "/"] {
        let response = client.get(path).dispatch().await;
        assert_eq!(response.status(), Status::Found, "GET {path}");
        assert_eq!(
            response.headers().get_one("Location"),
            Some("/mc-admin/install"),
            "GET {path}"
        );
    }
}

#[rocket::async_test]
async fn the_installer_answers_200_and_links_no_php() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::tracked(setup_rocket(dir.path())).await.unwrap();
    let (status, page) = get(&client, "/mc-admin/install").await;
    assert_eq!(status, Status::Ok);
    assert!(
        page.contains("action=\"/mc-admin/install?step=1\""),
        "{page}"
    );
    assert_eq!(php_addresses(&page), Vec::<String>::new(), "{page}");
}

#[rocket::async_test]
async fn an_installed_site_redirects_the_old_addresses_without_the_admin() {
    // On SQLite the admin is not mounted: the redirects are not the admin's.
    let scratch = scratch_database("extensionless_sqlite").await;
    run_migrations(scratch.url()).await.expect("migrates");
    let config = Config {
        database_url: scratch.url().to_owned(),
        secret_key: "unused: Ignite reads IGNITE_SECRET_KEY".to_owned(),
        debug: false,
        upload_max_bytes: 1024,
        themes_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes"),
        uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
        plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
        environment: Environment::Local,
        trusted_proxies: TrustedProxies::None,
    };
    let client = Client::tracked(rocket_with_options(config, AppOptions::default()))
        .await
        .unwrap();
    assert_redirects(&client).await;
}

#[test]
fn the_editor_scripts_call_no_php_address() {
    let scripts = [
        include_str!("../../../assets/editor/editor.js"),
        include_str!("../../../assets/editor/media.js"),
        include_str!("../../../assets/editor/featured.js"),
        include_str!("../../../assets/editor/upload.js"),
        include_str!("../../../assets/editor/grid.js"),
        include_str!("../../../assets/editor/post-tools.js"),
    ];
    for script in scripts {
        for old in ["admin-ajax.php", "async-upload.php"] {
            let calls: Vec<&str> = script.lines().filter(|l| l.contains(old)).collect();
            // Only prose may name WordPress's file, never a code line that builds an address.
            assert!(
                calls
                    .iter()
                    .all(|l| l.trim_start().starts_with(['*', '/']) && !l.contains("fetch(")),
                "{calls:?}"
            );
        }
    }
}

/// One flow, because Ignite keeps its resources for the whole process: a second app in the same
/// process would not own the `post` screens.
#[test]
fn the_panel_uses_the_new_addresses_in_both_themes() {
    run("extensionless_panel", |client, db| async move {
        // Signed out: a redirect is not behind the sign-in, and a screen sends the visitor to the
        // sign-in. Ignite's `AdminUser` guard fails with a 401 and the panel's catcher turns it
        // into this redirect, so the visitor never sees a 401.
        assert_redirects(&client).await;
        for path in ["/mc-admin/post/new", "/mc-admin/post", "/mc-admin/profile"] {
            let response = client.get(path).dispatch().await;
            assert_eq!(response.status(), Status::SeeOther, "GET {path}");
            assert_eq!(location(&response), "/mc-admin/login", "GET {path}");
        }
        let (_, login) = get(&client, "/mc-admin/login").await;
        assert_eq!(php_addresses(&login), Vec::<String>::new(), "{login}");

        // The installer's address on an installed site: WordPress's Already Installed page.
        set_option(&db, "siteurl", &json!("http://x.test"))
            .await
            .unwrap();
        let (status, page) = get(&client, "/mc-admin/install").await;
        assert_eq!(status, Status::Ok);
        assert!(page.contains("<h1>Already Installed</h1>"), "{page}");
        assert_eq!(php_addresses(&page), Vec::<String>::new(), "{page}");
        assert_eq!(get(&client, "/mc-admin/install/").await.1, page);

        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["wordpress", ""] {
            choose_theme(&client, theme).await;
            assert_redirects(&client).await;

            // The new addresses are the real routes.
            let (status, body) =
                get(&client, "/mc-admin/admin-ajax?action=query-attachments").await;
            assert_eq!(status, Status::Ok, "{theme}: {body}");
            // Signed in, the sign-in page goes to the dashboard.
            let response = client.get("/mc-admin/login").dispatch().await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");

            // No link, form action or asset address of a page has `.php`.
            for path in [
                "/mc-admin/profile",
                "/mc-admin/profile/",
                "/mc-admin",
                "/mc-admin/post/new",
            ] {
                let (status, page) = get(&client, path).await;
                assert_eq!(status, Status::Ok, "{theme} {path}");
                assert_eq!(php_addresses(&page), Vec::<String>::new(), "{theme} {path}");
            }
        }
    });
}
