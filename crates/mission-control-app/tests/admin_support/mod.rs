//! What the admin's role, user and dashboard tests share: the app on a scratch
//! database with the installer's migrations, and a browser's requests to it.
//!
//! The admin runs on every database, so a flow runs on the one
//! `MC_TEST_DATABASE_URL` names (a fresh SQLite file when it is unset). Ignite reads its database from `DATABASE_URL`, so [`run`] sets it for the
//! process while it holds [`LOCK`].

#![allow(dead_code)]

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use ignite_panel::{authz, users};
use mission_control::{AppOptions, rocket_with_options};
use mission_control_app::install::run::run_migrations;
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_testing::scratch_database;
use orbit_orm::Database;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::{Client, LocalResponse};

/// Held by every flow: it sets `DATABASE_URL` for the process.
pub static LOCK: Mutex<()> = Mutex::new(());

/// The password of every test user.
pub const PASSWORD: &str = "correct horse battery staple";

fn config(database_url: &str) -> Config {
    config_with_plugins(database_url, std::env::temp_dir().join("mc-unused-plugins"))
}

fn config_with_plugins(database_url: &str, plugins_dir: std::path::PathBuf) -> Config {
    Config {
        database_url: database_url.to_owned(),
        secret_key: "unused: Ignite reads IGNITE_SECRET_KEY".to_owned(),
        debug: false,
        upload_max_bytes: 1024,
        themes_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes"),
        uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
        plugins_dir,
        environment: Environment::Local,
        trusted_proxies: TrustedProxies::None,
    }
}

/// A fixed test value for the site secret (IGNITE_SECRET_KEY), set once before any app starts. The
/// app refuses to start without it, and the mail screens seal secrets with it (MC-T49). It is a
/// test value, not a real secret.
const TEST_SITE_SECRET: &str = "dGVzdC1zaXRlLXNlY3JldC1mb3ItbWFpbC10ZXN0cy00OQ==";

fn ensure_site_secret() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("IGNITE_SECRET_KEY").is_none() {
            // SAFETY: runs once, before the first app of this test binary is built.
            unsafe {
                std::env::set_var("IGNITE_SECRET_KEY", TEST_SITE_SECRET);
            }
        }
    });
}

/// Runs `flow` with the app on a scratch database named after `label`, and a client of it.
pub fn run<F, Fut>(label: &str, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    run_with(label, AppOptions::default(), flow);
}

/// [`run`], with the app built with `options` (its database is the scratch one).
pub fn run_with<F, Fut>(label: &str, options: AppOptions, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    ensure_site_secret();
    run_in(
        label,
        options,
        std::env::temp_dir().join("mc-unused-plugins"),
        flow,
    );
}

/// Restores `IGNITE_SECRET_KEY` to what it was when a [`run_without_site_secret`] flow ends.
struct RestoreSecret(Option<std::ffi::OsString>);

impl Drop for RestoreSecret {
    fn drop(&mut self) {
        // SAFETY: as in `run_in`: every flow of this process holds `LOCK` while this guard lives.
        unsafe {
            match self.0.take() {
                Some(value) => std::env::set_var("IGNITE_SECRET_KEY", value),
                None => std::env::remove_var("IGNITE_SECRET_KEY"),
            }
        }
    }
}

/// [`run`], with no site secret while the app starts, so a key is refused and nothing is stored
/// (the secret the harness sets for every other flow is put back when this one ends).
pub fn run_without_site_secret<F, Fut>(label: &str, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    let _restore = RestoreSecret(std::env::var_os("IGNITE_SECRET_KEY"));
    // SAFETY: as in `run_in`: every flow of this process holds `LOCK` while it runs.
    unsafe { std::env::remove_var("IGNITE_SECRET_KEY") };
    run_in(
        label,
        AppOptions::default(),
        std::env::temp_dir().join("mc-unused-plugins"),
        flow,
    );
}

/// [`run`], with the plugins installed in `plugins_dir`.
pub fn run_with_plugins<F, Fut>(label: &str, plugins_dir: &Path, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    ensure_site_secret();
    run_in(
        label,
        AppOptions::default(),
        plugins_dir.to_path_buf(),
        flow,
    );
}

fn run_in<F, Fut>(label: &str, options: AppOptions, plugins_dir: std::path::PathBuf, flow: F)
where
    F: FnOnce(Client, Arc<Database>) -> Fut,
    Fut: Future<Output = ()>,
{
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let scratch = rocket::tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(scratch_database(label));
    // SAFETY: no other thread reads or writes the environment now. Every flow of this process
    // holds `LOCK`; the runtime above is gone, and the next one starts after this call.
    unsafe { std::env::set_var("DATABASE_URL", scratch.url()) };
    // Cleared when the flow ends or panics, so the next flow of this process starts clean.
    let _teardown = Teardown {
        known: ignite_panel::ignite_core::runtime_resources()
            .iter()
            .map(|resource| resource.slug().to_owned())
            .collect(),
    };
    let url = scratch.url().to_owned();
    rocket::async_test(async move {
        run_migrations(&url).await.expect("migrates");
        let db = Arc::new(Database::connect(&url).await.expect("connects"));
        let client = Client::tracked(rocket_with_options(
            config_with_plugins(&url, plugins_dir),
            AppOptions {
                database: Some(Arc::clone(&db)),
                ..options
            },
        ))
        .await
        .expect("the app ignites");
        flow(client, Arc::clone(&db)).await;
        db.close().await;
    });
    drop(scratch);
}

/// When the flow ends or panics, clears what it left in the process: `DATABASE_URL`, and the
/// Ignite resources and policies it registered (the post types and taxonomies it created, whose
/// slugs the next flow would find taken). `known` holds the resources registered before the flow.
struct Teardown {
    known: Vec<String>,
}

impl Drop for Teardown {
    fn drop(&mut self) {
        // SAFETY: as in `run_in`: every flow of this process holds `LOCK` while this guard lives.
        unsafe { std::env::remove_var("DATABASE_URL") };
        for resource in ignite_panel::ignite_core::runtime_resources() {
            let slug = resource.slug();
            if !self.known.iter().any(|known| known == slug) {
                let _ = ignite_panel::ignite_core::unregister_runtime(slug);
                ignite_panel::ignite_core::unregister_policy(slug);
            }
        }
    }
}

pub fn form(fields: &[(&str, &str)]) -> String {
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

pub fn token_in(html: &str) -> String {
    let start = html
        .find("name=\"_token\" value=\"")
        .unwrap_or_else(|| panic!("a form token in: {html}"))
        + "name=\"_token\" value=\"".len();
    let end = html[start..].find('"').unwrap() + start;
    html[start..end].to_owned()
}

pub fn location(response: &LocalResponse<'_>) -> String {
    response
        .headers()
        .get_one("Location")
        .unwrap_or_default()
        .to_owned()
}

pub async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

pub async fn post<'c>(client: &'c Client, uri: &str, fields: &[(&str, &str)]) -> LocalResponse<'c> {
    client
        .post(uri.to_owned())
        .header(ContentType::Form)
        .body(form(fields))
        .dispatch()
        .await
}

/// A form token: the sign-in page's, or the dashboard's when signed in.
pub async fn token(client: &Client) -> String {
    let (mut status, mut html) = get(client, "/mc-admin/login").await;
    if status == Status::SeeOther {
        (status, html) = get(client, "/mc-admin").await;
    }
    assert_eq!(status, Status::Ok, "{html}");
    token_in(&html)
}

/// Signs in with `email` and `password`; the sign-in's status (303 when it worked).
pub async fn try_sign_in(client: &Client, email: &str, password: &str) -> Status {
    let csrf = token(client).await;
    post(
        client,
        "/mc-admin/login",
        &[("_token", &csrf), ("email", email), ("password", password)],
    )
    .await
    .status()
}

pub async fn sign_in(client: &Client, email: &str) {
    assert_eq!(
        try_sign_in(client, email, PASSWORD).await,
        Status::SeeOther,
        "signs {email} in"
    );
}

pub async fn sign_out(client: &Client) {
    let csrf = token_in(&get(client, "/mc-admin").await.1);
    let response = post(client, "/mc-admin/logout", &[("_token", &csrf)]).await;
    assert_eq!(response.status(), Status::SeeOther);
}

/// A user named `name` with the role `role`: `(id, email)`.
pub async fn user(db: &Database, name: &str, role: &str) -> (i64, String) {
    let email = format!("{name}@example.test");
    let created = users::create_user(db, name, &email, PASSWORD)
        .await
        .expect("creates the user");
    authz::assign_role(db, &email, role)
        .await
        .expect("gives the role");
    (created.id, email)
}

/// Chooses the admin theme `theme` on the profile page ("" for the site's default).
pub async fn choose_theme(client: &Client, theme: &str) {
    let csrf = token(client).await;
    let response = post(
        client,
        "/mc-admin/profile/admin-theme",
        &[("_token", &csrf), ("admin_theme", theme)],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther, "chooses {theme}");
}

/// Saves the New screen of `post_type` with `fields`; returns the new post's id.
pub async fn new_post(client: &Client, post_type: &str, fields: &[(&str, &str)]) -> i64 {
    let csrf = token(client).await;
    let mut all = vec![("_token", csrf.as_str())];
    all.extend_from_slice(fields);
    let response = post(client, &format!("/mc-admin/{post_type}"), &all).await;
    assert_eq!(response.status(), Status::SeeOther, "creates");
    location(&response)
        .strip_prefix(&format!("/mc-admin/{post_type}/"))
        .and_then(|rest| rest.strip_suffix("/edit"))
        .and_then(|id| id.parse().ok())
        .expect("redirects to the edit form")
}

/// The sidebar of a signed-in page: the `<nav>` or menu markup before the page's content.
pub fn sidebar(html: &str) -> &str {
    let end = html.find("<main").unwrap_or(html.len());
    &html[..end]
}
