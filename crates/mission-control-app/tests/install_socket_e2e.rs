//! The installer over a real Unix socket: a full run of the wizard on the throwaway database
//! `mc_socket_test_<process id>` of the local MariaDB at `/tmp/mysql.sock` (user `lajennylove`, no
//! password).
//! The test says why it is skipped, and passes, when that socket is not there.
//!
//! It checks that the configuration, `.env` and the connection use one URL, in sqlx's socket
//! form, and that the admin's `DATABASE_URL` check passes with it (the admin is mounted).
//! It is the only test of this file and sets `DATABASE_URL` for the process, as Ignite reads it.

use std::path::Path;

use mission_control::{AppOptions, rocket_with_options};
use mission_control_app::install::wizard::TOKEN_FIELD;
use mission_control_app::restart::RestartHandle;
use mission_control_app::setup::{INSTALL_PATH, Mode, setup_rocket_with_restart};
use orbit_orm::{Database, raw};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::{Client, LocalResponse};

const SOCKET: &str = "/tmp/mysql.sock";
const USER: &str = "lajennylove";
/// The throwaway database of this run. The MariaDB server is shared with other test runs, so the
/// name carries the process id: a fixed name collides with a run that is still going.
fn database() -> String {
    format!("mc_socket_test_{}", std::process::id())
}

fn expected_url() -> String {
    format!(
        "mysql://lajennylove@localhost/{}?socket=/tmp/mysql.sock",
        database()
    )
}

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

async fn post<'c>(client: &'c Client, uri: &str, fields: &[(&str, &str)]) -> LocalResponse<'c> {
    client
        .post(uri.to_owned())
        .header(ContentType::Form)
        .body(form(fields))
        .dispatch()
        .await
}

async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

fn hidden(page: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let start = page
        .find(&marker)
        .unwrap_or_else(|| panic!("the page has a {name} field:\n{page}"))
        + marker.len();
    let end = start + page[start..].find('"').expect("the value ends");
    page[start..end].to_owned()
}

/// Drops and creates this run's database, so the run starts on an empty database.
async fn fresh_database() {
    let database = database();
    let db = Database::connect(&format!("mysql://{USER}@localhost/mysql?socket={SOCKET}"))
        .await
        .expect("connects to the local server through its socket");
    raw::execute(&db, &format!("DROP DATABASE IF EXISTS {database}"), &[])
        .await
        .expect("drops the throwaway database");
    raw::execute(&db, &format!("CREATE DATABASE {database}"), &[])
        .await
        .expect("creates the throwaway database");
    db.close().await;
}

#[test]
fn a_full_install_over_the_socket_writes_one_url_and_the_admin_mounts() {
    if !Path::new(SOCKET).exists() {
        eprintln!("skipped: no MySQL or MariaDB socket at {SOCKET}");
        return;
    }
    let runtime = || {
        rocket::tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let database = database();
    let expected_url = expected_url();
    runtime().block_on(fresh_database());
    let dir = tempfile::tempdir().unwrap();
    let handle = RestartHandle::new();
    let mut config = runtime().block_on(async {
        let client = Client::tracked(setup_rocket_with_restart(dir.path(), &handle))
            .await
            .expect("setup mode ignites");
        let token = hidden(&get(&client, INSTALL_PATH).await.1, TOKEN_FIELD);
        let response = post(
            &client,
            &format!("{INSTALL_PATH}?step=1"),
            &[
                (TOKEN_FIELD, &token),
                ("driver", "mariadb"),
                ("dbname", &database),
                ("uname", USER),
                ("pwd", ""),
                // Ignored: the socket wins.
                ("dbhost", "192.0.2.1"),
                ("dbport", "9"),
                ("unix_socket", SOCKET),
            ],
        )
        .await;
        let status = response.status();
        let page = response.into_string().await.unwrap_or_default();
        assert_eq!(status, Status::SeeOther, "{page}");
        let (_, site) = get(&client, &format!("{INSTALL_PATH}?step=2")).await;
        assert!(
            site.contains(&format!(
                "MariaDB, the database {database} over the socket /tmp/mysql.sock"
            )),
            "the site step shows the socket: {site}"
        );
        let choice = hidden(&site, "database_choice");
        let response = post(
            &client,
            &format!("{INSTALL_PATH}?step=2"),
            &[
                (TOKEN_FIELD, &token),
                ("database_choice", &choice),
                ("weblog_title", "Over The Socket"),
                ("user_name", "owner"),
                ("admin_password", "admin-pw-Socket-5521"),
                ("admin_password2", "admin-pw-Socket-5521"),
                ("admin_email", "owner@example.com"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let finished = response.into_string().await.unwrap_or_default();
        assert!(
            finished.contains(&format!(
                "MariaDB, the database {database} over the socket /tmp/mysql.sock"
            )),
            "the success page shows the socket: {finished}"
        );
        assert!(handle.requested());
        match Mode::from_lookup(Some(&dir.path().join(".env")), |_| None) {
            Ok(Mode::Normal(config)) => config,
            other => panic!("the new .env starts normal mode, got {other:?}"),
        }
    });

    // The configuration (read back from .env) holds sqlx's socket form, and so does the file.
    assert_eq!(config.database_url, expected_url);
    let env = std::fs::read_to_string(dir.path().join(".env")).unwrap();
    assert!(
        env.contains(&format!("DATABASE_URL='{expected_url}'\n")),
        "{env}"
    );

    config.themes_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
    // SAFETY: this is the only test of the process, and the runtimes above are gone.
    unsafe { std::env::set_var("DATABASE_URL", &config.database_url) };
    runtime().block_on(async {
        // The app connects through the same string, and the admin's DATABASE_URL check passes:
        // the admin's login page is served, not the 503 page.
        let client = Client::tracked(rocket_with_options(config, AppOptions::default()))
            .await
            .expect("the installed app ignites over the socket");
        let (status, page) = get(&client, "/mc-admin/login").await;
        assert_eq!(status, Status::Ok, "the admin is mounted: {page}");
    });
    // SAFETY: as above.
    unsafe { std::env::remove_var("DATABASE_URL") };
}
