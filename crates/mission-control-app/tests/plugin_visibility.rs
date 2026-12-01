//! MC-T49: a plugin's menu entries, pages, POST and OAuth routes and capabilities exist only while
//! the plugin is active (WordPress shows a plugin's menu and pages, and lists its capabilities on
//! the Roles screen, only while it is active). The Plugins screen keeps its Activate and
//! Deactivate actions, so the plugin is always reachable from there.
//!
//! The plugins under test are the bundled Mail plugin (its Mail screen, its routes) and a plugin
//! installed from its zip that registers a custom post type (`typer.wat`: `lcbook`, with the
//! `register-types` permission). They run on the database in `MC_TEST_DATABASE_URL`, or on a
//! fresh SQLite file when it is unset (see `admin_support`).

mod admin_support;

use std::io::Write;

use admin_support::{get, post, run_with_plugins, sidebar, sign_in, token, user};
use ignite_panel::authz;
use orbit_orm::{Database, raw};
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::Client;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// The zip of the plugin `slug`: `typer_public.wat` (a public custom post type `lcbook`) with the
/// permissions it needs, in one folder named by its slug, as WordPress plugin zips are.
fn typer_zip(slug: &str) -> Vec<u8> {
    let manifest = format!(
        "slug = \"{slug}\"\nname = \"Typer\"\nversion = \"1.0.0\"\nlicense = \"GPL-2.0-or-later\"\n\
         requires = \"0.1\"\ndescription = \"Registers the lcbook post type.\"\n\
         author = \"Acme Types Ltd\"\npermissions = [\"hooks\", \"register-types\"]\n"
    );
    let path = format!(
        "{}/../mission-control-core/tests/plugins/typer_public.wat",
        env!("CARGO_MANIFEST_DIR")
    );
    let wasm = wat::parse_file(&path).unwrap_or_else(|e| panic!("compiles {path}: {e}"));
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.add_directory(format!("{slug}/"), options).unwrap();
    writer
        .start_file(format!("{slug}/plugin.toml"), options)
        .unwrap();
    writer.write_all(manifest.as_bytes()).unwrap();
    writer
        .start_file(format!("{slug}/plugin.wasm"), options)
        .unwrap();
    writer.write_all(&wasm).unwrap();
    writer.finish().unwrap().into_inner()
}

/// Posts `zip` to the install route as a browser's upload form does, and returns the location.
async fn install(client: &Client, zip: &[u8]) -> String {
    let csrf = token(client).await;
    let boundary = "----mc-t49-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"_token\"\r\n\r\n{csrf}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"pluginzip\"; \
             filename=\"plugin.zip\"\r\nContent-Type: application/zip\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(zip);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let response = client
        .post("/mc-admin/plugins/install")
        .header(ContentType::new("multipart", "form-data").with_params(("boundary", boundary)))
        .body(body)
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::SeeOther, "installs");
    response
        .headers()
        .get_one("Location")
        .unwrap_or_default()
        .to_owned()
}

/// Activates `slug` with its Activate action, as the Plugins screen's button does.
async fn activate(client: &Client, slug: &str) {
    let csrf = token(client).await;
    let response = post(
        client,
        &format!("/mc-admin/plugins/{slug}/actions/activate"),
        &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther, "activates {slug}");
}

/// Deactivates `slug` with its Deactivate action, as the Plugins screen's button does.
async fn deactivate(client: &Client, slug: &str) {
    let csrf = token(client).await;
    let response = post(
        client,
        &format!("/mc-admin/plugins/{slug}/actions/deactivate"),
        &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther, "deactivates {slug}");
}

/// The id of the role `name`.
async fn role_id(db: &Database, name: &str) -> i64 {
    raw::fetch_scalar(db, "SELECT id FROM roles WHERE name = ?", &[name.into()])
        .await
        .unwrap()
}

/// The Roles form of the role `name`, as the Roles screen shows it.
async fn roles_form(client: &Client, db: &Database, name: &str) -> String {
    let id = role_id(db, name).await;
    let (status, form) = get(client, &format!("/mc-admin/roles/{id}/edit")).await;
    assert_eq!(status, Status::Ok, "the {name} form");
    form
}

/// Whether the Roles form lists `ability` checked (`Some(true)`), unchecked (`Some(false)`), or
/// does not list it at all (`None`).
fn ability_checked(form: &str, ability: &str) -> Option<bool> {
    let needle = format!("name=\"abilities[]\" value=\"{ability}\"");
    let start = form.find(&needle)?;
    let rest = &form[start + needle.len()..];
    let end = rest.find('>')?;
    Some(rest[..end].contains("checked"))
}

/// The menu entry of the custom post type `lcbook` and its screen: not in the menu, and answered
/// as a missing admin screen, with its POST route not found too.
async fn assert_lcbook_hidden(client: &Client, label: &str) {
    let (_, html) = get(client, "/mc-admin/plugins").await;
    assert!(
        !sidebar(&html).contains("/mc-admin/lcbook"),
        "{label}: no lcbook entry in the menu"
    );
    let (status, page) = get(client, "/mc-admin/lcbook").await;
    let (missing, missing_page) = get(client, "/mc-admin/no-such-screen").await;
    assert_eq!(status, Status::NotFound, "{label}: lcbook is not found");
    assert_eq!(status, missing, "{label}");
    assert_eq!(page, missing_page, "{label}: the same not-found page");
    let t = token(client).await;
    let posted = post(
        client,
        "/mc-admin/lcbook",
        &[("_token", &t), ("title", "Hidden")],
    )
    .await;
    assert_eq!(posted.status(), Status::NotFound, "{label}: POST not found");
    drop(posted);
}

/// The capabilities of `lcbook` are not on the Roles screen for any role.
async fn assert_caps_hidden(client: &Client, db: &Database, label: &str) {
    for role in ["administrator", "editor"] {
        let form = roles_form(client, db, role).await;
        assert_eq!(
            ability_checked(&form, "edit_lcbooks"),
            None,
            "{label}: edit_lcbooks is not on the {role} form"
        );
        assert_eq!(
            ability_checked(&form, "publish_lcbooks"),
            None,
            "{label}: publish_lcbooks is not on the {role} form"
        );
    }
}

#[test]
fn a_plugin_post_type_is_hidden_from_the_menu_and_its_routes_and_capabilities_while_inactive() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugin_vis_inactive",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            user(&db, "ed", "editor").await;
            sign_in(&client, &email).await;
            let location = install(&client, &typer_zip("typer")).await;
            assert_eq!(location, "/mc-admin/plugins?installed=typer");

            // Installed, never activated: the same as inactive.
            assert_lcbook_hidden(&client, "installed").await;
            assert_caps_hidden(&client, &db, "installed").await;
            // The Plugins screen keeps the plugin with its Activate button.
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(
                html.contains("/mc-admin/plugins/typer/actions/activate"),
                "Activate is on the Plugins screen"
            );
        },
    );
}

#[test]
fn a_plugin_post_type_comes_back_with_its_menu_routes_and_capabilities_when_activated() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugin_vis_active",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            user(&db, "ed", "editor").await;
            sign_in(&client, &email).await;
            install(&client, &typer_zip("typer")).await;
            activate(&client, "typer").await;

            // The menu entry, the screen and its POST route.
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(
                sidebar(&html).contains("/mc-admin/lcbook"),
                "lcbook is in the menu once active"
            );
            let (status, _) = get(&client, "/mc-admin/lcbook").await;
            assert_eq!(status, Status::Ok, "the lcbook screen is served");
            let csrf = token(&client).await;
            let saved = post(
                &client,
                "/mc-admin/lcbook",
                &[("_token", &csrf), ("title", "Dune")],
            )
            .await;
            assert_eq!(saved.status(), Status::SeeOther, "a post is saved");
            drop(saved);

            // Its capabilities: granted to Administrator on activation, as a new type's are.
            let form = roles_form(&client, &db, "administrator").await;
            assert_eq!(ability_checked(&form, "edit_lcbooks"), Some(true));
            assert_eq!(ability_checked(&form, "publish_lcbooks"), Some(true));
            let editor = roles_form(&client, &db, "editor").await;
            assert_eq!(ability_checked(&editor, "edit_lcbooks"), Some(false));
        },
    );
}

#[test]
fn deactivation_hides_a_plugin_post_type_again_and_reactivation_restores_its_grants() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugin_vis_toggle",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            user(&db, "ed", "editor").await;
            sign_in(&client, &email).await;
            install(&client, &typer_zip("typer")).await;
            activate(&client, "typer").await;
            // The redirect after the action loads the Plugins screen, as a browser does.
            assert_eq!(get(&client, "/mc-admin/plugins").await.0, Status::Ok);
            // The editor is given the type's capability while the plugin is active.
            authz::grant_permission(&db, "editor", "edit_lcbooks")
                .await
                .expect("the editor is granted edit_lcbooks while active");
            assert_eq!(
                ability_checked(&roles_form(&client, &db, "editor").await, "edit_lcbooks"),
                Some(true)
            );

            deactivate(&client, "typer").await;
            assert_lcbook_hidden(&client, "deactivated").await;
            assert_caps_hidden(&client, &db, "deactivated").await;
            // The Plugins screen still offers Activate, and nothing else of the plugin.
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(html.contains("/mc-admin/plugins/typer/actions/activate"));
            assert!(!html.contains("/mc-admin/plugins/typer/actions/deactivate"));

            activate(&client, "typer").await;
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(
                sidebar(&html).contains("/mc-admin/lcbook"),
                "back in the menu"
            );
            assert_eq!(get(&client, "/mc-admin/lcbook").await.0, Status::Ok);
            // The grants come back with the capabilities.
            let editor = roles_form(&client, &db, "editor").await;
            assert_eq!(ability_checked(&editor, "edit_lcbooks"), Some(true));
            let admin = roles_form(&client, &db, "administrator").await;
            assert_eq!(ability_checked(&admin, "edit_lcbooks"), Some(true));
        },
    );
}

#[test]
fn the_mail_plugin_adds_no_capability_of_its_own_to_the_roles_screen() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    mission_control_app::install::plugins::copy_missing(&plugins).unwrap();
    run_with_plugins("plugin_vis_mail", &plugins, |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        // Inactive: the Mail screen's abilities are the core ones (`manage_options`), which
        // other screens use too, and nothing the plugin alone owns is offered.
        let form = roles_form(&client, &db, "administrator").await;
        assert!(ability_checked(&form, "do_not_allow").is_none());
        assert_eq!(ability_checked(&form, "manage_options"), Some(true));
        let names = authz::permissions(&db).await.unwrap();
        assert!(
            names.iter().all(|name| !name.starts_with("mail.")),
            "no mail ability of its own"
        );
        // Its OAuth routes answer as a missing admin screen while it is inactive.
        let (status, page) = get(&client, "/mc-admin/mail/oauth/gmail/redirect").await;
        let (missing, missing_page) = get(&client, "/mc-admin/no-such-screen").await;
        assert_eq!(status, missing);
        assert_eq!(page, missing_page, "the OAuth route is not found");
    });
}
