//! The admin's addresses: the installer is at `/mc-admin/install`, the media endpoints at
//! `/mc-admin/admin-ajax` and `/mc-admin/async-upload`, the profile at `/mc-admin/profile` and the
//! sign-in at `/mc-admin/login`. Each answers as its own route, in setup mode, on an installed
//! site and in both admin themes.
//!
//! The setup-mode test always runs. The panel flow (the themes, the profile page, the sign-in
//! redirect) runs on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use admin_support::{choose_theme, get, location, run, sign_in, user};
use mission_control_app::setup::{INSTALL_PATH, setup_rocket};
use mission_control_core::content::set_option;
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::json;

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
async fn the_installer_answers_200() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::tracked(setup_rocket(dir.path())).await.unwrap();
    let (status, page) = get(&client, "/mc-admin/install").await;
    assert_eq!(status, Status::Ok);
    assert!(
        page.contains("action=\"/mc-admin/install?step=1\""),
        "{page}"
    );
}

/// One flow, because Ignite keeps its resources for the whole process: a second app in the same
/// process would not own the `post` screens.
#[test]
fn the_panel_uses_the_new_addresses_in_both_themes() {
    run("extensionless_panel", |client, db| async move {
        // Signed out: a screen sends the visitor to the sign-in. Ignite's `AdminUser` guard fails
        // with a 401 and the panel's catcher turns it into this redirect, so the visitor never
        // sees a 401.
        for path in ["/mc-admin/post/new", "/mc-admin/post", "/mc-admin/profile"] {
            let response = client.get(path).dispatch().await;
            assert_eq!(response.status(), Status::SeeOther, "GET {path}");
            assert_eq!(location(&response), "/mc-admin/login", "GET {path}");
        }
        assert_eq!(get(&client, "/mc-admin/login").await.0, Status::Ok);

        // The installer's address on an installed site: WordPress's Already Installed page.
        set_option(&db, "siteurl", &json!("http://x.test"))
            .await
            .unwrap();
        let (status, page) = get(&client, "/mc-admin/install").await;
        assert_eq!(status, Status::Ok);
        assert!(page.contains("<h1>Already Installed</h1>"), "{page}");
        assert_eq!(get(&client, "/mc-admin/install/").await.1, page);

        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        for theme in ["wordpress", ""] {
            choose_theme(&client, theme).await;
            // The addresses are the real routes.
            let (status, body) =
                get(&client, "/mc-admin/admin-ajax?action=query-attachments").await;
            assert_eq!(status, Status::Ok, "{theme}: {body}");
            // Signed in, the sign-in page goes to the dashboard.
            let response = client.get("/mc-admin/login").dispatch().await;
            assert_eq!(response.status(), Status::SeeOther, "{theme}");

            for path in [
                "/mc-admin/profile",
                "/mc-admin/profile/",
                "/mc-admin",
                "/mc-admin/post/new",
            ] {
                let (status, page) = get(&client, path).await;
                assert_eq!(status, Status::Ok, "{theme} {path}");
                assert!(page.contains("/mc-admin"), "{theme} {path}");
            }
        }
    });
}
