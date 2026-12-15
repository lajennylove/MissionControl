//! MC-T34: the Plugins screen (WordPress's `plugins.php`), in both admin themes: the list with
//! each plugin's name, version, author, description and licence, Activate and Deactivate, Delete
//! after confirmation, the install-from-zip form, and who may use them. The plugin is a
//! WebAssembly sample (`mission-control-core/tests/plugins/mail_transport.wat`) that is a mail
//! transport: activating it makes `mc_send_mail` work, deactivating it refuses again.
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is
//! unset (see `admin_support`).

mod admin_support;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use admin_support::{choose_theme, get, post, run_with_plugins, sign_in, token, user};
use mission_control_core::content::get_option;
use mission_control_core::hooks::Hooks;
use mission_control_core::mail::{MailError, MailMessage, mc_send_mail};
use mission_control_core::plugins::ACTIVE_PLUGINS_OPTION;
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::Client;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const IGNITE: &str = "ignite";
const WORDPRESS: &str = "wordpress";

fn sample(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../mission-control-core/tests/plugins/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    wat::parse_file(&path).unwrap_or_else(|e| panic!("compiles {path}: {e}"))
}

/// The zip of the plugin `slug`, in one folder named by its slug, as WordPress plugin zips are.
fn plugin_zip(slug: &str, name: &str, extra: &str) -> Vec<u8> {
    let manifest = format!(
        "slug = \"{slug}\"\nname = \"{name}\"\nversion = \"2.3.1\"\nlicense = \"GPL-2.0-or-later\"\n\
         requires = \"0.1\"\ndescription = \"Sends mail through the Acme API.\"\n\
         author = \"Acme Mail Ltd\"\npermissions = [\"hooks\"]\n{extra}"
    );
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
    writer.write_all(&sample("mail_transport.wat")).unwrap();
    writer.finish().unwrap().into_inner()
}

/// Posts `zip` to the install route as a browser's upload form does.
async fn upload(client: &Client, zip: &[u8], csrf: &str) -> (Status, String) {
    let boundary = "----mc-t34-boundary";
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
    let status = response.status();
    let location = response
        .headers()
        .get_one("Location")
        .unwrap_or_default()
        .to_owned();
    (status, location)
}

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

async fn install(client: &Client, slug: &str, name: &str, extra: &str) {
    let csrf = token(client).await;
    let (status, location) = upload(client, &plugin_zip(slug, name, extra), &csrf).await;
    assert_eq!(status, Status::SeeOther);
    assert_eq!(location, format!("/mc-admin/plugins?installed={slug}"));
}

async fn active(db: &orbit_orm::Database) -> serde_json::Value {
    get_option(db, ACTIVE_PLUGINS_OPTION)
        .await
        .unwrap()
        .unwrap_or(serde_json::json!([]))
}

#[test]
fn install_from_a_zip_lists_the_plugin_with_its_actions_in_both_themes() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugins_install",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            for theme in [IGNITE, WORDPRESS] {
                choose_theme(&client, theme).await;
                let (status, html) = get(&client, "/mc-admin/plugins").await;
                assert_eq!(status, Status::Ok, "{theme}");
                // The install form is on the screen, posting to the install route.
                assert!(
                    html.contains("action=\"/mc-admin/plugins/install\"")
                        && html.contains("enctype=\"multipart/form-data\"")
                        && html.contains("name=\"pluginzip\""),
                    "{theme}: {html}"
                );
                assert!(plain(&html).contains("you may install it by uploading it here"));
            }
            // The sidebar has Plugins.
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(admin_support::sidebar(&html).contains("Plugins"));

            install(
                &client,
                "acme-mail",
                "Acme Mail",
                "settings_url = \"/mc-admin/acme-mail\"\n",
            )
            .await;
            // On disk, inactive.
            assert!(plugins.join("acme-mail/plugin.toml").is_file());
            assert_eq!(active(&db).await, serde_json::json!([]));

            for theme in [IGNITE, WORDPRESS] {
                choose_theme(&client, theme).await;
                let (_, html) = get(&client, "/mc-admin/plugins?installed=acme-mail").await;
                let text = plain(&html);
                for expected in [
                    "Acme Mail",
                    "2.3.1",
                    "Acme Mail Ltd",
                    "Sends mail through the Acme API.",
                    "GPL-2.0-or-later",
                    "Inactive",
                    "Plugin installed successfully",
                ] {
                    assert!(text.contains(expected), "{theme}: {expected} in {text}");
                }
                // Inactive: Activate and Delete, no Deactivate, no Settings link.
                assert!(
                    html.contains("/mc-admin/plugins/acme-mail/actions/activate"),
                    "{theme}"
                );
                assert!(
                    html.contains("/mc-admin/plugins/acme-mail/actions/delete_plugin"),
                    "{theme}"
                );
                assert!(
                    !html.contains("/mc-admin/plugins/acme-mail/actions/deactivate"),
                    "{theme}"
                );
                assert!(!html.contains("href=\"/mc-admin/acme-mail\""), "{theme}");
            }
            // The same slug again is refused, with the lifecycle's message.
            let csrf = token(&client).await;
            let (status, location) =
                upload(&client, &plugin_zip("acme-mail", "Acme Mail", ""), &csrf).await;
            assert_eq!(status, Status::SeeOther);
            assert!(location.contains("install_error="), "{location}");
            let (_, html) = get(&client, &location).await;
            assert!(
                plain(&html).contains("already installed"),
                "{}",
                plain(&html)
            );
            // Not a zip.
            let (_, location) = upload(&client, b"not a zip", &csrf).await;
            assert!(location.contains("install_error="), "{location}");
            // A wrong token installs nothing.
            let (status, _) = upload(&client, &plugin_zip("other", "Other", ""), "wrong").await;
            assert_eq!(status.code, 419);
            assert!(!plugins.join("other").exists());
        },
    );
}

#[test]
fn activate_and_deactivate_change_the_state_and_the_mail_transport() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugins_toggle",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            install(
                &client,
                "acme-mail",
                "Acme Mail",
                "settings_url = \"/mc-admin/acme-mail\"\n",
            )
            .await;
            let hooks = Arc::clone(client.rocket().state::<Arc<Hooks>>().unwrap());
            let message = || MailMessage::text("ann@example.test", "Hi", "Hello");
            // No transport yet: the app's mail is refused, not dropped.
            let error = mc_send_mail(&db, &hooks, message()).await.unwrap_err();
            assert_eq!(error, MailError::NoTransport);
            assert_eq!(
                error.to_string(),
                "No mail transport is active. Activate a mail plugin."
            );

            for theme in [IGNITE, WORDPRESS] {
                choose_theme(&client, theme).await;
                // Activate.
                let csrf = token(&client).await;
                let response = post(
                    &client,
                    "/mc-admin/plugins/acme-mail/actions/activate",
                    &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
                )
                .await;
                assert_eq!(response.status(), Status::SeeOther, "{theme}");
                drop(response);
                assert_eq!(
                    active(&db).await,
                    serde_json::json!(["acme-mail"]),
                    "{theme}"
                );
                let (_, html) = get(&client, "/mc-admin/plugins").await;
                assert!(plain(&html).contains("Active"), "{theme}");
                assert!(
                    html.contains("/mc-admin/plugins/acme-mail/actions/deactivate"),
                    "{theme}"
                );
                assert!(
                    !html.contains("/mc-admin/plugins/acme-mail/actions/activate"),
                    "{theme}"
                );
                // An active plugin is not deleted from the list, and its settings link shows.
                assert!(
                    !html.contains("/mc-admin/plugins/acme-mail/actions/delete_plugin"),
                    "{theme}"
                );
                assert!(
                    html.contains("href=\"/mc-admin/acme-mail\""),
                    "{theme}: {html}"
                );
                // The mail function now has a transport: the plugin's.
                assert_eq!(
                    mc_send_mail(&db, &hooks, message()).await.unwrap(),
                    "wat-mail-1",
                    "{theme}"
                );

                // Delete is refused while it is active, even by a hand-made request.
                let csrf = token(&client).await;
                let response = post(
                    &client,
                    "/mc-admin/plugins/acme-mail/actions/delete_plugin",
                    &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
                )
                .await;
                drop(response);
                assert!(plugins.join("acme-mail").is_dir(), "{theme}");

                // Deactivate.
                let csrf = token(&client).await;
                let response = post(
                    &client,
                    "/mc-admin/plugins/acme-mail/actions/deactivate",
                    &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
                )
                .await;
                assert_eq!(response.status(), Status::SeeOther, "{theme}");
                drop(response);
                assert_eq!(active(&db).await, serde_json::json!([]), "{theme}");
                assert_eq!(
                    mc_send_mail(&db, &hooks, message()).await.unwrap_err(),
                    MailError::NoTransport,
                    "{theme}"
                );
                let (_, html) = get(&client, "/mc-admin/plugins").await;
                assert!(plain(&html).contains("Inactive"), "{theme}");
                assert!(!html.contains("href=\"/mc-admin/acme-mail\""), "{theme}");
            }
        },
    );
}

#[test]
fn delete_asks_first_and_removes_the_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugins_delete",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            install(&client, "acme-mail", "Acme Mail", "").await;
            for theme in [IGNITE, WORDPRESS] {
                choose_theme(&client, theme).await;
                let (_, html) = get(&client, "/mc-admin/plugins").await;
                // The Delete form carries the question the browser asks first.
                assert!(
                    html.contains("Delete this plugin? Its files are removed"),
                    "{theme}: {html}"
                );
            }
            assert!(plugins.join("acme-mail").is_dir());
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/plugins/acme-mail/actions/delete_plugin",
                &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther);
            drop(response);
            assert!(!plugins.join("acme-mail").exists(), "the folder is gone");
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            assert!(!plain(&html).contains("Acme Mail Ltd"));
            assert!(!html.contains("actions/activate"));
        },
    );
}

#[test]
fn the_delete_form_posts_to_the_plugins_own_route_and_resolves() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugins_delete_route",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            install(&client, "acme-mail", "Acme Mail", "").await;
            choose_theme(&client, IGNITE).await;
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            // The Delete form names the plugin's own action, and no generic `<slug>/<id>/delete`.
            assert!(
                html.contains("action=\"/mc-admin/plugins/acme-mail/actions/delete_plugin\""),
                "the Delete form posts to the plugin's route"
            );
            assert!(
                !html.contains("/mc-admin/plugins/acme-mail/delete"),
                "no generic delete route is posted to"
            );
            // Confirming the form resolves: a redirect back to the list, which then shows 200.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/plugins/acme-mail/actions/delete_plugin",
                &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
            )
            .await;
            assert_ne!(response.status(), Status::NotFound, "the route resolves");
            let back = response
                .headers()
                .get_one("Location")
                .unwrap_or("/mc-admin/plugins")
                .to_owned();
            drop(response);
            let (status, _) = get(&client, &back).await;
            assert_eq!(status, Status::Ok, "{back}");
            assert!(!plugins.join("acme-mail").exists(), "the folder is gone");
        },
    );
}

#[test]
fn the_wordpress_row_actions_sit_inside_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins(
        "plugins_wp_rows",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            install(&client, "acme-mail", "Acme Mail", "").await;
            choose_theme(&client, WORDPRESS).await;
            let (_, html) = get(&client, "/mc-admin/plugins").await;
            // The row actions (Activate, Deactivate, Delete) are in the page's flow, not parked off
            // the left edge until a hover: a position of -9999em put them at x = -129754 in a browser.
            assert!(
                !html.contains("-9999em"),
                "no row action is parked off the page"
            );
            assert!(
            html.contains(
                ".row-actions { color: #a7aaad; font-size: 13px; font-weight: 400; padding: 2px 0 0; position: static; }"
            ),
            "the row actions are in the flow of the row"
        );
            // The script moves them under the plugin's name, where they are shown.
            assert!(html.contains("primary.appendChild(actions);"));
        },
    );
}

#[test]
fn only_users_with_the_capabilities_see_and_use_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    run_with_plugins("plugins_caps", &plugins.clone(), |client, db| async move {
        let (_, admin_email) = user(&db, "ada", "administrator").await;
        let (_, editor_email) = user(&db, "ed", "editor").await;
        sign_in(&client, &admin_email).await;
        install(&client, "acme-mail", "Acme Mail", "").await;
        admin_support::sign_out(&client).await;

        sign_in(&client, &editor_email).await;
        let (status, _) = get(&client, "/mc-admin/plugins").await;
        assert_eq!(status, Status::Forbidden);
        let (_, dashboard) = get(&client, "/mc-admin").await;
        assert!(!admin_support::sidebar(&dashboard).contains("/mc-admin/plugins"));
        let csrf = token(&client).await;
        let (status, location) = upload(&client, &plugin_zip("sneaky", "Sneaky", ""), &csrf).await;
        assert_eq!(status, Status::Forbidden, "{location}");
        assert!(!Path::new(&plugins).join("sneaky").exists());
        let response = post(
            &client,
            "/mc-admin/plugins/acme-mail/actions/activate",
            &[("_token", &csrf), ("_back", "/mc-admin/plugins")],
        )
        .await;
        assert_eq!(response.status(), Status::Forbidden);
        drop(response);
        assert_eq!(active(&db).await, serde_json::json!([]));
    });
}

#[test]
fn the_bundled_mail_plugin_is_listed_inactive_with_an_activate_button() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    // The install copies the bundled plugins in, inactive, as a fresh install does.
    mission_control_app::install::plugins::copy_missing(&plugins).unwrap();
    run_with_plugins(
        "plugins_bundled_mail",
        &plugins.clone(),
        |client, db| async move {
            let (_, email) = user(&db, "ada", "administrator").await;
            sign_in(&client, &email).await;
            for theme in [IGNITE, WORDPRESS] {
                choose_theme(&client, theme).await;
                let (status, html) = get(&client, "/mc-admin/plugins").await;
                assert_eq!(status, Status::Ok, "{theme}");
                assert!(
                    html.contains("/mc-admin/plugins/mail/actions/activate"),
                    "{theme}: the bundled Mail plugin has its Activate action"
                );
                assert!(
                    !html.contains("No records found"),
                    "{theme}: the plugin is listed"
                );
            }
        },
    );
}
