//! The robots.txt and .htaccess editor (SEOPress PRO feature 19, task MC-T17b): `/robots.txt`
//! serves the saved text, the default is WordPress's default, and the screen edits both files in
//! both admin themes. The `.htaccess` file is written only on Apache, in a writable folder, and
//! only in the site's own folder.

mod admin_support;
mod seo_support;

use admin_support::{
    choose_theme, get as admin_get, post, run_with, sidebar, sign_in, token, user,
};
use mission_control::AppOptions;
use mission_control_core::admin::SeoServices;
use mission_control_core::admin::seo_more::{robots_read, robots_save};
use mission_control_core::content::set_option;
use mission_control_core::seo::robots::{self, SiteFiles};
use rocket::http::Status;
use seo_support::Site;
use serde_json::json;

const DEFAULT: &str = "User-agent: *\nDisallow: /mc-admin/\nAllow: /mc-admin/admin-ajax\n";

async fn robots_txt(client: &rocket::local::asynchronous::Client) -> (Status, String, String) {
    let response = client.get("/robots.txt").dispatch().await;
    let status = response.status();
    let kind = response
        .content_type()
        .map(|t| t.to_string())
        .unwrap_or_default();
    (
        status,
        kind,
        response.into_string().await.unwrap_or_default(),
    )
}

#[rocket::async_test]
async fn the_default_text_is_wordpresses_default_with_the_sitemap_line() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    let (status, kind, text) = robots_txt(&client).await;
    assert_eq!(status, Status::Ok);
    assert_eq!(kind, "text/plain; charset=utf-8");
    // `do_robots`: User-agent, Disallow the admin, Allow admin-ajax; then `WP_Sitemaps::add_robots`.
    assert_eq!(
        text,
        format!("{DEFAULT}\nSitemap: https://example.test/wp-sitemap.xml\n")
    );
    // No sitemap line for a site that discourages search engines, or has no sitemaps.
    site.option("blog_public", json!("0")).await;
    assert_eq!(robots_txt(&client).await.2, DEFAULT);
    site.option("blog_public", json!("1")).await;
    set_option(
        site.db(),
        mission_control_core::seo::sitemaps::OPTION,
        &json!({"enabled": false}),
    )
    .await
    .unwrap();
    assert_eq!(robots_txt(&client).await.2, DEFAULT);
    // Plain permalinks name the plain index.
    set_option(
        site.db(),
        mission_control_core::seo::sitemaps::OPTION,
        &json!({}),
    )
    .await
    .unwrap();
    site.option("permalink_structure", json!("")).await;
    assert!(
        robots_txt(&client)
            .await
            .2
            .ends_with("\nSitemap: https://example.test/?sitemap=index\n")
    );
}

#[rocket::async_test]
async fn robots_txt_serves_the_saved_text() {
    let site = Site::new().await;
    let client = site.client(Vec::new()).await;
    set_option(
        site.db(),
        robots::OPTION,
        &json!({"robots_txt": "User-agent: BadBot\nDisallow: /\n"}),
    )
    .await
    .unwrap();
    let (status, kind, text) = robots_txt(&client).await;
    assert_eq!(status, Status::Ok);
    assert_eq!(kind, "text/plain; charset=utf-8");
    assert_eq!(text, "User-agent: BadBot\nDisallow: /\n");
    // Blank text is the default again.
    set_option(site.db(), robots::OPTION, &json!({"robots_txt": "  \n"}))
        .await
        .unwrap();
    assert!(robots_txt(&client).await.2.starts_with(DEFAULT));
}

fn files(root: &std::path::Path, server: Option<&str>) -> SiteFiles {
    SiteFiles {
        root: root.to_path_buf(),
        server_software: server.map(str::to_owned),
    }
}

#[test]
fn the_screen_saves_robots_txt_and_writes_htaccess_on_apache() {
    let dir = tempfile::tempdir().unwrap();
    let site_files = files(dir.path(), Some("Apache/2.4.58 (Unix)"));
    run_with(
        "seo_robots_apache",
        AppOptions {
            site_files: Some(site_files),
            ..AppOptions::default()
        },
        |client, db| async move {
            let (_, admin) = user(&db, "seorobots", "administrator").await;
            sign_in(&client, &admin).await;
            set_option(&db, "home", &json!("https://example.test"))
                .await
                .unwrap();
            // Pretty permalinks need rewrite rules, so a missing file is created.
            set_option(&db, "permalink_structure", &json!("/%postname%/"))
                .await
                .unwrap();
            for theme in ["ignite", "wordpress"] {
                choose_theme(&client, theme).await;
                let (status, html) = admin_get(&client, "/mc-admin/seo-robots/1/edit").await;
                assert_eq!(status, Status::Ok, "{theme}: {html}");
                assert!(html.contains("robots.txt and .htaccess"), "{theme}");
                for name in ["robots_txt", "htaccess_status", "htaccess"] {
                    assert!(
                        html.contains(&format!("data-ignite-field=\"{name}\"")),
                        "{theme}: {name}"
                    );
                }
                // The default text is shown until something is saved.
                assert!(html.contains("Disallow: /mc-admin/"), "{theme}");
                assert!(html.contains("are written to"), "{theme}: Apache status");
                assert!(
                    sidebar(&html).contains("/mc-admin/seo-robots"),
                    "{theme}: sidebar"
                );
            }
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/seo-robots/1",
                &[
                    ("_token", &csrf),
                    ("_method", "PUT"),
                    ("robots_txt", "User-agent: *\r\nDisallow: /private/\r\n"),
                    ("htaccess", "Options -Indexes\r\n"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther);
            let saved = robots::Settings::load(&db).await.unwrap();
            assert_eq!(saved.robots_txt, "User-agent: *\nDisallow: /private/\n");
            // The front end serves it.
            let (status, _, text) = robots_txt(&client).await;
            assert_eq!(status, Status::Ok);
            assert_eq!(text, "User-agent: *\nDisallow: /private/\n");
            // The file is in the site's folder.
            let written = std::fs::read_to_string(dir.path().join(".htaccess")).unwrap();
            assert!(
                written.starts_with("# BEGIN WordPress\n# The directives")
                    && written.ends_with("Options -Indexes\n# END WordPress\n"),
                "{written}"
            );
            // The edit form shows both.
            let (_, html) = admin_get(&client, "/mc-admin/seo-robots/1/edit").await;
            assert!(
                html.contains("Disallow: /private/") && html.contains("Options -Indexes"),
                "{html}"
            );
            // Saving the default text again goes back to the default, and a second save of the
            // same rules leaves a backup of the first.
            let default = robots::default_for_site(&db, "/mc-admin").await.unwrap();
            let response = post(
                &client,
                "/mc-admin/seo-robots/1",
                &[
                    ("_token", &csrf),
                    ("_method", "PUT"),
                    ("robots_txt", &default),
                    ("htaccess", "Options +Indexes\n"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther);
            assert!(
                robots::Settings::load(&db)
                    .await
                    .unwrap()
                    .robots_txt
                    .is_empty()
            );
            assert_eq!(robots_txt(&client).await.2, default);
            assert_eq!(
                std::fs::read_to_string(dir.path().join(".htaccess.mc-backup")).unwrap(),
                written
            );
            let second = std::fs::read_to_string(dir.path().join(".htaccess")).unwrap();
            assert!(
                second.ends_with("Options +Indexes\n# END WordPress\n"),
                "{second}"
            );
        },
    );
}

/// The robots record saved and read as the screen does, for a site on another server.
async fn save_and_read(
    site: &Site,
    files: SiteFiles,
    rules: &str,
) -> (
    Result<(), String>,
    serde_json::Map<String, serde_json::Value>,
) {
    let services = SeoServices {
        files,
        admin_path: "/mc-admin".to_owned(),
        site_secret: String::new(),
        db: None,
    };
    let input = json!({"htaccess": rules}).as_object().unwrap().clone();
    let saved = robots_save(site.db(), &services, &input)
        .await
        .unwrap()
        .map_err(|e| e.to_string());
    let mut row = serde_json::Map::new();
    robots_read(site.db(), &services, &mut row).await.unwrap();
    (saved, row)
}

#[rocket::async_test]
async fn off_apache_the_rules_are_shown_and_not_written() {
    let site = Site::new().await;
    let dir = tempfile::tempdir().unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("nginx/1.25.3")),
        "Options -Indexes\n",
    )
    .await;
    assert_eq!(saved, Ok(()));
    assert!(!dir.path().join(".htaccess").exists());
    let status = row["htaccess_status"].as_str().unwrap();
    assert!(
        status.contains("does not run on Apache") && status.contains("shown, not written"),
        "{status}"
    );
    assert_eq!(row["htaccess"], "Options -Indexes\n", "the rules are shown");
    // No server named at all is not Apache either.
    let (_, row) = save_and_read(&site, files(dir.path(), None), "Options -Indexes\n").await;
    assert!(row["htaccess_status"].as_str().unwrap().contains("not set"));
}

#[cfg(unix)]
#[rocket::async_test]
async fn a_folder_that_cannot_be_written_is_said_so() {
    use std::os::unix::fs::PermissionsExt;
    let site = Site::new().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("Apache")),
        "Options -Indexes\n",
    )
    .await;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(saved, Ok(()));
    assert!(!dir.path().join(".htaccess").exists());
    assert!(
        row["htaccess_status"]
            .as_str()
            .unwrap()
            .contains("is not writable")
    );
    assert_eq!(row["htaccess"], "Options -Indexes\n");
    // A folder that does not exist is not written either, and nothing is made outside the site.
    let missing = dir.path().join("elsewhere");
    let (saved, _) = save_and_read(&site, files(&missing, Some("Apache")), "x\n").await;
    assert_eq!(saved, Ok(()));
    assert!(!missing.exists());
}

/// A site with pretty permalinks, whose rewrite rules are written to `.htaccess`.
async fn pretty_site() -> Site {
    let site = Site::new().await;
    site.option("permalink_structure", json!("/%postname%/"))
        .await;
    site
}

#[rocket::async_test]
async fn the_block_is_written_between_the_markers_and_other_lines_are_kept() {
    let site = pretty_site().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".htaccess");
    std::fs::write(&file, "# mine\nOptions -Indexes\n").unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("Apache/2.4")),
        "RewriteEngine On\n",
    )
    .await;
    assert_eq!(saved, Ok(()));
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.starts_with("# mine\nOptions -Indexes\n# BEGIN WordPress\n"),
        "{written}"
    );
    assert!(
        written.ends_with("RewriteEngine On\n# END WordPress\n"),
        "{written}"
    );
    assert!(
        row["htaccess_status"]
            .as_str()
            .unwrap()
            .contains("# BEGIN WordPress")
    );
    // A second save replaces the block, and the lines around it stay.
    std::fs::write(&file, format!("top\n{written}bottom\n")).unwrap();
    let (saved, _) = save_and_read(
        &site,
        files(dir.path(), Some("Apache/2.4")),
        "RewriteEngine Off\n",
    )
    .await;
    assert_eq!(saved, Ok(()));
    let again = std::fs::read_to_string(&file).unwrap();
    assert!(again.starts_with("top\n# mine\nOptions -Indexes\n# BEGIN WordPress\n"));
    assert!(
        again.ends_with("RewriteEngine Off\n# END WordPress\nbottom\n"),
        "{again}"
    );
    assert!(!again.contains("RewriteEngine On"));
}

#[cfg(unix)]
#[rocket::async_test]
async fn a_file_that_cannot_be_written_gets_the_message_and_is_not_touched() {
    use std::os::unix::fs::PermissionsExt;
    let site = pretty_site().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".htaccess");
    std::fs::write(&file, "Options -Indexes\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("Apache")),
        "RewriteEngine On\n",
    )
    .await;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(saved, Ok(()));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "Options -Indexes\n"
    );
    assert!(!dir.path().join(".htaccess.mc-backup").exists());
    let status = row["htaccess_status"].as_str().unwrap();
    assert!(
        status.contains("is not writable") && status.contains("shown, not written"),
        "{status}"
    );
    assert_eq!(row["htaccess"], "RewriteEngine On\n", "the rules are shown");
}

#[rocket::async_test]
async fn a_non_apache_server_gets_the_message_and_no_file() {
    let site = pretty_site().await;
    let dir = tempfile::tempdir().unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("nginx/1.25.3")),
        "RewriteEngine On\n",
    )
    .await;
    assert_eq!(saved, Ok(()));
    assert!(!dir.path().join(".htaccess").exists());
    let status = row["htaccess_status"].as_str().unwrap();
    assert!(
        status.contains("does not run on Apache") && status.contains("`nginx/1.25.3`"),
        "{status}"
    );
}

#[rocket::async_test]
async fn markers_that_are_not_whole_write_nothing_and_plain_permalinks_create_no_file() {
    let site = pretty_site().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".htaccess");
    let broken = "Options -Indexes\n# BEGIN WordPress\nold\n";
    std::fs::write(&file, broken).unwrap();
    let (saved, row) = save_and_read(
        &site,
        files(dir.path(), Some("Apache")),
        "RewriteEngine On\n",
    )
    .await;
    assert_eq!(saved, Ok(()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
    assert!(row["htaccess_status"].as_str().unwrap().contains("markers"));
    // Plain permalinks need no rewrite rules: a missing file is not created.
    // One site per test: a shared database is locked by the site that holds it.
    site.option("permalink_structure", json!("")).await;
    let empty = tempfile::tempdir().unwrap();
    let (_, row) = save_and_read(
        &site,
        files(empty.path(), Some("Apache")),
        "RewriteEngine On\n",
    )
    .await;
    assert!(!empty.path().join(".htaccess").exists());
    assert!(
        row["htaccess_status"]
            .as_str()
            .unwrap()
            .contains("plain permalinks")
    );
}
