//! The installer's database step and the Unix socket of MySQL and MariaDB: the field shows for
//! those two only, the path is checked when the form is submitted, and a refused path keeps the
//! wizard on step 1. No test here reads or sets the process environment (the end-to-end test of
//! the socket is `install_socket_e2e.rs`).

use mission_control_app::install::wizard::TOKEN_FIELD;
use mission_control_app::restart::RestartHandle;
use mission_control_app::setup::{INSTALL_PATH, setup_rocket_with_restart};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::{Client, LocalResponse};

/// The refusal for a path that is not absolute or has a space.
const NOT_ABSOLUTE: &str = "The Unix socket must be an absolute path with no spaces, such as \
                            /tmp/mysql.sock.";

async fn wizard() -> (tempfile::TempDir, Client) {
    let dir = tempfile::tempdir().expect("creates a folder");
    let handle = RestartHandle::new();
    let client = Client::tracked(setup_rocket_with_restart(dir.path(), &handle))
        .await
        .expect("setup mode ignites");
    (dir, client)
}

async fn body(response: LocalResponse<'_>) -> String {
    response.into_string().await.unwrap_or_default()
}

fn token(page: &str) -> String {
    let marker = format!("name=\"{TOKEN_FIELD}\" value=\"");
    let start = page.find(&marker).expect("the page has a token") + marker.len();
    let end = start + page[start..].find('"').expect("the value ends");
    page[start..end].to_owned()
}

async fn first_token(client: &Client) -> String {
    token(&body(client.get(INSTALL_PATH).dispatch().await).await)
}

async fn post_database<'c>(
    client: &'c Client,
    token: &str,
    fields: &[(&str, &str)],
) -> LocalResponse<'c> {
    let mut all = vec![(TOKEN_FIELD, token)];
    all.extend_from_slice(fields);
    let form = all
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                utf8_percent_encode(k, NON_ALPHANUMERIC),
                utf8_percent_encode(v, NON_ALPHANUMERIC)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    client
        .post(format!("{INSTALL_PATH}?step=1"))
        .header(ContentType::Form)
        .body(form)
        .dispatch()
        .await
}

/// Whether the page's Unix socket row is shown (present without `hidden`).
fn socket_row_shown(page: &str) -> bool {
    assert!(
        page.contains("for=\"unix_socket\">Unix socket</label>"),
        "{page}"
    );
    assert!(page.contains("name=\"unix_socket\""), "{page}");
    page.contains("<tr id=\"unix-socket-row\">")
}

#[rocket::async_test]
async fn the_socket_field_shows_for_mysql_and_mariadb_only() {
    let (_dir, client) = wizard().await;
    // The first page has SQLite chosen: the row is there for the script, but hidden.
    let page = body(client.get(INSTALL_PATH).dispatch().await).await;
    assert!(!socket_row_shown(&page), "{page}");
    assert!(page.contains("<tr id=\"unix-socket-row\" hidden>"));

    let token = token(&page);
    // A refused post (no database name) shows the step again with the chosen type.
    for (driver, shown) in [("mysql", true), ("mariadb", true), ("postgres", false)] {
        let response = post_database(&client, &token, &[("driver", driver)]).await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{driver}");
        let page = body(response).await;
        assert_eq!(socket_row_shown(&page), shown, "{driver}: {page}");
    }
}

#[rocket::async_test]
async fn a_socket_sent_with_postgres_is_dropped_and_not_checked() {
    let (_dir, client) = wizard().await;
    let token = first_token(&client).await;
    let response = post_database(
        &client,
        &token,
        &[("driver", "postgres"), ("unix_socket", "relative/path")],
    )
    .await;
    let page = body(response).await;
    // The only complaint is the missing database name, not the socket.
    assert!(page.contains("Enter the name of the database"), "{page}");
    assert!(!page.contains(NOT_ABSOLUTE), "{page}");
}

#[rocket::async_test]
async fn a_relative_path_or_one_with_a_space_is_refused() {
    let (dir, client) = wizard().await;
    let token = first_token(&client).await;
    for path in [
        "tmp/mysql.sock",
        "./mysql.sock",
        "mysql.sock",
        "/tmp/my sql.sock",
    ] {
        for driver in ["mysql", "mariadb"] {
            let response = post_database(
                &client,
                &token,
                &[
                    ("driver", driver),
                    ("dbname", "site"),
                    ("uname", "me"),
                    ("pwd", "secret-pw-8841"),
                    ("unix_socket", path),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::UnprocessableEntity, "{path}");
            let page = body(response).await;
            assert!(page.contains(NOT_ABSOLUTE), "{path}: {page}");
            assert!(
                !page.contains("secret-pw-8841"),
                "the password is not echoed"
            );
            // The row stays shown, with the value typed.
            assert!(socket_row_shown(&page), "{page}");
            assert!(page.contains(&format!("value=\"{path}\"")), "{page}");
        }
    }
    assert!(!dir.path().join(".env").exists());
}

#[rocket::async_test]
async fn a_missing_socket_file_is_refused_when_the_form_is_submitted() {
    let (dir, client) = wizard().await;
    let token = first_token(&client).await;
    let missing = dir.path().join("no-such.sock");
    let missing = missing.to_str().unwrap();
    let response = post_database(
        &client,
        &token,
        &[
            ("driver", "mysql"),
            ("dbname", "site"),
            ("unix_socket", missing),
            // The host is ignored when a socket is given: this one would be refused alone.
            ("dbhost", "not a host!"),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::UnprocessableEntity);
    let page = body(response).await;
    assert!(
        page.contains(&format!("The Unix socket {missing} does not exist.")),
        "{page}"
    );
    assert!(
        !page.contains("must be a host name"),
        "the host is ignored: {page}"
    );
}

#[rocket::async_test]
async fn an_existing_socket_path_passes_the_check_and_the_host_is_ignored() {
    let (dir, client) = wizard().await;
    let token = first_token(&client).await;
    // A real Unix socket nobody serves: the path check passes, the connection fails.
    let path = dir.path().join("mysql.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&path).expect("binds a socket");
    let path = path.to_str().unwrap();
    let response = post_database(
        &client,
        &token,
        &[
            ("driver", "mariadb"),
            ("dbname", "site"),
            ("uname", "me"),
            ("unix_socket", path),
            ("dbhost", "not a host!"),
            ("dbport", "99999"),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::UnprocessableEntity);
    let page = body(response).await;
    assert!(!page.contains(NOT_ABSOLUTE), "{page}");
    assert!(!page.contains("does not exist"), "{page}");
    assert!(!page.contains("must be a host name"), "{page}");
    assert!(!page.contains("The port must be"), "{page}");
    assert!(
        page.contains("Error establishing a database connection"),
        "the connection is tried through the socket: {page}"
    );
    assert!(page.contains("Are you sure you have typed the correct socket path?"));
}
