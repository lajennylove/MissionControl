//! The admin's media library (Task 6.4, Rulings R127 to R129): the `attachment` screen, uploads
//! with the admin session and Ignite's CSRF token (`/mc-admin/async-upload` and the upload
//! page), the picker's query (`/mc-admin/admin-ajax`), and Ignite's media fields.
//!
//! The admin runs on every database, so the flow runs on the one
//! `MC_TEST_DATABASE_URL` names (a fresh SQLite file when it is unset), on a database of its own
//! ([`scratch_database`]) with the installer's migrations, dropped at the end. Ignite reads its database from `DATABASE_URL`, so the flow sets
//! it for the process; every test here holds [`LOCK`] so none runs while it changes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ignite_panel::{authz, users};
use image::codecs::jpeg::JpegEncoder;
use image::{Rgb, RgbImage};
use mission_control::{AppOptions, editor_version, rocket_with_options};
use mission_control_app::install::run::run_migrations;
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::{Post, get_post_meta, set_option};
use mission_control_testing::{ScratchDatabase, scratch_database};
use orbit_orm::{Database, Model};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rocket::http::{ContentType, Header, Status};
use rocket::local::asynchronous::{Client, LocalResponse};
use serde_json::{Value, json};

/// Held by every test here: the flow sets `DATABASE_URL` for the process.
static LOCK: Mutex<()> = Mutex::new(());

/// The password of every test user.
const PASSWORD: &str = "correct horse battery staple";

/// The upload limit of the test app: 512 KiB.
const UPLOAD_MAX: u64 = 512 * 1024;

/// The multipart boundary the tests send.
const BOUNDARY: &str = "mc-test-boundary-7d1f";

fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

fn config(database_url: &str, uploads_dir: PathBuf) -> Config {
    Config {
        database_url: database_url.to_owned(),
        secret_key: "unused: Ignite reads IGNITE_SECRET_KEY".to_owned(),
        debug: false,
        upload_max_bytes: UPLOAD_MAX,
        themes_dir: shipped_themes(),
        uploads_dir,
        plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
        environment: Environment::Local,
        trusted_proxies: TrustedProxies::None,
    }
}

fn jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(&image)
        .unwrap();
    out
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

/// A `multipart/form-data` body with `fields` and, when given, the file part `async-upload`.
fn multipart(fields: &[(&str, &str)], file: Option<(&str, &[u8])>) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some((file_name, bytes)) = file {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"async-upload\"; \
                 filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

fn multipart_type() -> ContentType {
    ContentType::new("multipart", "form-data").with_params(("boundary", BOUNDARY))
}

fn token_in(html: &str) -> String {
    let start = html
        .find("name=\"_token\" value=\"")
        .unwrap_or_else(|| panic!("a form token in: {html}"))
        + "name=\"_token\" value=\"".len();
    let end = html[start..].find('"').unwrap() + start;
    html[start..end].to_owned()
}

fn header(response: &LocalResponse<'_>, name: &str) -> String {
    response
        .headers()
        .get_one(name)
        .unwrap_or_default()
        .to_owned()
}

async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

async fn post<'c>(client: &'c Client, uri: &str, fields: &[(&str, &str)]) -> LocalResponse<'c> {
    client
        .post(uri.to_owned())
        .header(ContentType::Form)
        .body(form(fields))
        .dispatch()
        .await
}

async fn token(client: &Client) -> String {
    // A signed-in client is sent away from the sign-in page, so its token comes from the dashboard.
    let (mut status, mut html) = get(client, "/mc-admin/login").await;
    if status == Status::SeeOther {
        (status, html) = get(client, "/mc-admin").await;
    }
    assert_eq!(status, Status::Ok, "{html}");
    token_in(&html)
}

/// The CSRF token of a signed-in client's session, read from the dashboard (the sign-in page
/// redirects a signed-in client).
async fn dashboard_token(client: &Client) -> String {
    let (status, html) = get(client, "/mc-admin").await;
    assert_eq!(status, Status::Ok, "{html}");
    token_in(&html)
}

async fn sign_in(client: &Client, email: &str) {
    let csrf = token(client).await;
    let response = post(
        client,
        "/mc-admin/login",
        &[("_token", &csrf), ("email", email), ("password", PASSWORD)],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther, "signs {email} in");
}

async fn sign_out(client: &Client) {
    // Signed in, the sign-in page redirects, so the token comes from the dashboard.
    let csrf = token_in(&get(client, "/mc-admin").await.1);
    let response = post(client, "/mc-admin/logout", &[("_token", &csrf)]).await;
    assert_eq!(response.status(), Status::SeeOther);
}

async fn user(db: &Database, name: &str, role: &str) -> String {
    let email = format!("{name}@example.test");
    users::create_user(db, name, &email, PASSWORD)
        .await
        .expect("creates the user");
    authz::assign_role(db, &email, role)
        .await
        .expect("gives the role");
    email
}

/// A JSON answer: its status, body and `X-MC-Total`.
async fn json_of(response: LocalResponse<'_>) -> (Status, Value, String) {
    let status = response.status();
    assert_eq!(
        header(&response, "Content-Type"),
        "application/json",
        "{status}"
    );
    assert_eq!(header(&response, "Cache-Control"), "no-store");
    let total = header(&response, "X-MC-Total");
    let body = response.into_string().await.unwrap_or_default();
    let value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}"));
    (status, value, total)
}

/// Uploads `file` to `async-upload` with the token in the header (when given) and the
/// form's other `fields`.
async fn upload<'c>(
    client: &'c Client,
    header_token: Option<&str>,
    fields: &[(&str, &str)],
    file: Option<(&str, &[u8])>,
) -> LocalResponse<'c> {
    let mut request = client
        .post("/mc-admin/async-upload")
        .header(multipart_type())
        .body(multipart(fields, file));
    if let Some(token) = header_token {
        request = request.header(Header::new("X-CSRF-TOKEN", token.to_owned()));
    }
    request.dispatch().await
}

/// `bytes` in KB with two decimals, as `size_format( $bytes, 2 )` writes them.
fn format_kb(bytes: usize) -> String {
    #[allow(clippy::cast_precision_loss)]
    let kb = (bytes as f64 / 1024.0 * 100.0).round() / 100.0;
    format!("{kb:.2}")
}

async fn attachments(db: &Database) -> i64 {
    Post::query()
        .where_eq("post_type", "attachment")
        .count(db)
        .await
        .unwrap()
}

#[test]
fn the_media_library_uploads_lists_edits_and_deletes() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let scratch = rocket::tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(scratch_database("media"));
    // SAFETY: no other thread reads or writes the environment now. Every test of this process
    // holds `LOCK`, and the runtime above is gone; the next one starts after this call.
    unsafe { std::env::set_var("DATABASE_URL", scratch.url()) };
    rocket::async_test(flow(&scratch));
    // SAFETY: as above: the runtime of the flow has ended, and `LOCK` is held.
    unsafe { std::env::remove_var("DATABASE_URL") };
}

async fn flow(scratch: &ScratchDatabase) {
    run_migrations(scratch.url()).await.expect("migrates");
    let uploads = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::connect(scratch.url()).await.expect("connects"));
    set_option(&db, "home", &json!("http://localhost"))
        .await
        .unwrap();
    let client = Client::tracked(rocket_with_options(
        config(scratch.url(), uploads.path().to_path_buf()),
        AppOptions {
            database: Some(Arc::clone(&db)),
            ..AppOptions::default()
        },
    ))
    .await
    .expect("the app ignites");
    let editor = user(&db, "edna", "editor").await;
    let author = user(&db, "arthur", "author").await;
    let subscriber = user(&db, "sue", "subscriber").await;
    let jpeg = jpeg_bytes(800, 600);
    assert!((jpeg.len() as u64) < UPLOAD_MAX, "{}", jpeg.len());

    // A visitor: JSON 401 from the endpoints, the sign-in page from the screens.
    let (status, body, _) = json_of(upload(&client, None, &[], Some(("a.jpg", &jpeg))).await).await;
    assert_eq!(status, Status::Unauthorized);
    assert_eq!(body["success"], false);
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments")
        .dispatch()
        .await;
    assert_eq!(json_of(response).await.0, Status::Unauthorized);
    for uri in ["/mc-admin/attachment", "/mc-admin/attachment/new"] {
        let response = client.get(uri).dispatch().await;
        assert_eq!(response.status(), Status::SeeOther, "{uri}");
        assert_eq!(header(&response, "Location"), "/mc-admin/login", "{uri}");
    }
    assert_eq!(attachments(&db).await, 0);

    sign_in(&client, &editor).await;
    let (status, dashboard) = get(&client, "/mc-admin").await;
    assert_eq!(status, Status::Ok);
    assert!(dashboard.contains("Media"), "{dashboard}");
    let csrf = dashboard_token(&client).await;

    // A post to attach uploads to (the editor's Add Media sends its id): the New screen's save
    // creates it and opens its edit form.
    let response = post(
        &client,
        "/mc-admin/post",
        &[("_token", &csrf), ("title", "With media")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let edit = header(&response, "Location").to_owned();
    let post_id: i64 = edit
        .strip_prefix("/mc-admin/post/")
        .and_then(|rest| rest.strip_suffix("/edit"))
        .unwrap()
        .parse()
        .unwrap();
    let post_id_text = post_id.to_string();

    // Without the token, or with a wrong one: 419, nothing stored.
    let response = upload(&client, None, &[], Some(("photo.jpg", &jpeg))).await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status.code, 419, "{body}");
    let response = upload(&client, Some("wrong"), &[], Some(("photo.jpg", &jpeg))).await;
    assert_eq!(json_of(response).await.0.code, 419);
    let response = upload(
        &client,
        None,
        &[("_token", "wrong")],
        Some(("photo.jpg", &jpeg)),
    )
    .await;
    assert_eq!(json_of(response).await.0.code, 419);
    assert_eq!(attachments(&db).await, 0);

    // With the token in the header: the attachment with its sizes, attached to the post.
    let response = upload(
        &client,
        Some(&csrf),
        &[("post_id", &post_id_text)],
        Some(("Harbour Boats.jpg", &jpeg)),
    )
    .await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::Ok, "{body}");
    assert_eq!(body["success"], true);
    let item = &body["data"];
    let photo = item["id"].as_i64().expect("an id");
    assert_eq!(item["title"], "Harbour Boats");
    assert_eq!(item["filename"], "Harbour-Boats.jpg");
    assert_eq!(item["uploadedTo"], post_id);
    assert_eq!(item["type"], "image");
    assert_eq!(
        item["editLink"],
        format!("/mc-admin/attachment/{photo}/edit")
    );
    let url = item["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with("http://localhost/mc-content/uploads/")
            && url.ends_with("/Harbour-Boats.jpg"),
        "{url}"
    );
    let medium = item["sizes"]["medium"]["url"].as_str().unwrap().to_owned();
    assert!(medium.ends_with("/Harbour-Boats-300x225.jpg"), "{medium}");
    let thumbnail = item["sizes"]["thumbnail"]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = url
        .strip_prefix("http://localhost/mc-content/uploads/")
        .unwrap()
        .to_owned();
    let folder = file.rsplit_once('/').unwrap().0.to_owned();
    let on_disk = |name: &str| uploads.path().join(&folder).join(name);
    for name in [
        "Harbour-Boats.jpg",
        "Harbour-Boats-300x225.jpg",
        "Harbour-Boats-150x150.jpg",
    ] {
        assert!(on_disk(name).exists(), "{name}");
    }
    assert!(
        thumbnail.ends_with("/Harbour-Boats-150x150.jpg"),
        "{thumbnail}"
    );
    // The file is served from the uploads, as data.
    let response = client
        .get(format!("/mc-content/uploads/{file}"))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(header(&response, "X-Content-Type-Options"), "nosniff");
    let stored = Post::query().find(&*db, photo).await.unwrap().unwrap();
    assert_eq!(stored.parent_id, Some(post_id));
    assert_eq!(stored.post_type, "attachment");

    // With the token in the form instead: a PDF, not attached.
    let pdf: &[u8] =
        b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n";
    let response = upload(
        &client,
        None,
        &[("_token", &csrf)],
        Some(("Annual Report.pdf", pdf)),
    )
    .await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::Ok, "{body}");
    let report = body["data"]["id"].as_i64().unwrap();
    assert_eq!(body["data"]["uploadedTo"], 0);
    assert_eq!(body["data"]["type"], "application");

    // Refused files: a type that is not allowed, a lie about the type, no file, too large.
    let response = upload(&client, Some(&csrf), &[], Some(("shell.sh", b"echo 1;"))).await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::BadRequest);
    assert_eq!(
        body["data"]["message"],
        "Sorry, you are not allowed to upload this file type."
    );
    assert_eq!(body["data"]["filename"], "shell.sh");
    let response = upload(&client, Some(&csrf), &[], Some(("fake.jpg", b"not a jpeg"))).await;
    assert_eq!(json_of(response).await.0, Status::BadRequest);
    let response = upload(&client, Some(&csrf), &[], None).await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::BadRequest);
    assert_eq!(body["data"]["message"], "No file was uploaded.");
    let big = vec![b'a'; (UPLOAD_MAX + 1) as usize];
    let response = upload(&client, Some(&csrf), &[], Some(("big.txt", &big))).await;
    assert_eq!(json_of(response).await.0, Status::PayloadTooLarge);
    let huge = vec![b'a'; (UPLOAD_MAX + 2 * 1024 * 1024) as usize];
    let response = upload(&client, Some(&csrf), &[], Some(("huge.txt", &huge))).await;
    assert_eq!(json_of(response).await.0, Status::PayloadTooLarge);
    let response = client
        .post("/mc-admin/async-upload")
        .header(ContentType::Form)
        .header(Header::new("X-CSRF-TOKEN", csrf.clone()))
        .body("a=b")
        .dispatch()
        .await;
    assert_eq!(json_of(response).await.0, Status::BadRequest);
    // A post the editor cannot attach to: none with that id.
    let response = upload(
        &client,
        Some(&csrf),
        &[("post_id", "999999999")],
        Some(("photo.jpg", &jpeg)),
    )
    .await;
    assert_eq!(json_of(response).await.0, Status::Forbidden);
    assert_eq!(attachments(&db).await, 2);

    // The picker's query: newest first, searched, paged, with WordPress's total.
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments")
        .dispatch()
        .await;
    let (status, body, total) = json_of(response).await;
    assert_eq!(status, Status::Ok);
    assert_eq!(total, "2");
    let ids: Vec<i64> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [report, photo]);
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments&search=harbour&page=1&per_page=500")
        .dispatch()
        .await;
    let (_, body, total) = json_of(response).await;
    assert_eq!(total, "1");
    assert_eq!(body["data"][0]["id"], photo);
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments&type=image&page=x")
        .dispatch()
        .await;
    assert_eq!(json_of(response).await.2, "1");
    let response = client
        .get("/mc-admin/admin-ajax?action=delete-post")
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::BadRequest);
    assert_eq!(response.into_string().await.unwrap(), "0");

    // The screen opens in WordPress's grid mode (Task A8): the page, its script and the list
    // view link; the items come from `query-attachments`.
    let (status, grid) = get(&client, "/mc-admin/attachment").await;
    assert_eq!(status, Status::Ok);
    assert!(grid.contains("id=\"mc-media-grid\""), "{grid}");
    assert!(
        grid.contains("/mc-includes/js/media-grid.js?ver="),
        "{grid}"
    );
    assert!(
        grid.contains("href=\"/mc-admin/attachment?mode=list\""),
        "{grid}"
    );
    assert!(grid.contains("data-token=\""), "{grid}");
    // The grid is inside the admin layout, as every screen: the sidebar, the top bar and the
    // main wrapper, once each, and it is the default view.
    assert!(grid.contains("aria-label=\"Main\""), "{grid}");
    assert!(grid.contains("<aside"), "{grid}");
    assert!(grid.contains("<main"), "{grid}");
    assert_eq!(grid.matches("<html").count(), 1, "{grid}");
    assert!(grid.contains("<header"), "{grid}");
    assert!(grid.contains("class=\"mc-view-switch\""), "{grid}");
    assert!(!grid.contains("<table"), "{grid}");
    // WordPress's "Load more" under the grid, with its count (WordPress 5.8 and later).
    assert!(grid.contains(">Load more</button>"), "{grid}");
    assert!(grid.contains("class=\"mc-grid-count\""), "{grid}");
    assert!(grid.contains("<label for=\"mc-grid-search\">"), "{grid}");
    // The search field is boxed as the modals' search fields are (Ignite's input).
    assert!(
        grid.contains("<input type=\"search\" id=\"mc-grid-search\" class=\"ig-input\""),
        "{grid}"
    );
    let (_, explicit) = get(&client, "/mc-admin/attachment?mode=grid").await;
    assert!(explicit.contains("id=\"mc-media-grid\""), "{explicit}");
    let response = client
        .get(format!(
            "/mc-includes/js/media-grid.js?ver={}",
            mission_control::editor_version()
        ))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::Ok);
    let script = response.into_string().await.unwrap();
    // Each thumbnail carries the item's alternative text.
    assert!(script.contains("img.alt = item.alt || '';"), "the grid");
    assert!(script.contains("media items"), "the grid's count");
    // The list view, and the list's own search, sort and pages, are Ignite's list.
    let (status, list) = get(&client, "/mc-admin/attachment?mode=list").await;
    assert_eq!(status, Status::Ok);
    assert!(!list.contains("mc-media-grid"), "{list}");
    // The list is inside the same layout and has the switch back to the grid.
    assert!(list.contains("aria-label=\"Main\""), "{list}");
    assert!(list.contains("<main"), "{list}");
    assert!(list.contains("class=\"mc-view-switch\""), "{list}");
    assert!(
        list.contains("href=\"/mc-admin/attachment?mode=grid\""),
        "{list}"
    );
    assert!(list.contains("<table"), "{list}");
    let (_, sorted) = get(&client, "/mc-admin/attachment?sort=col_title&dir=asc").await;
    assert!(!sorted.contains("mc-media-grid"), "{sorted}");
    // The mode is remembered per user, as `upload.php` saves `?mode=` in the user option
    // `media_library_mode`: after List view, the plain address (the Media menu) is the list,
    // kept out of caches (the page carries the session's token).
    let response = client.get("/mc-admin/attachment").dispatch().await;
    assert_eq!(
        response.headers().get_one("Cache-Control"),
        Some("no-store")
    );
    let remembered = response.into_string().await.unwrap();
    assert!(!remembered.contains("mc-media-grid"), "{remembered}");
    assert!(remembered.contains("<table"), "{remembered}");
    assert!(
        remembered.contains("href=\"/mc-admin/attachment?mode=grid\""),
        "{remembered}"
    );
    // A mode that is neither is ignored; the saved list stays.
    let (_, ignored) = get(&client, "/mc-admin/attachment?mode=tiles").await;
    assert!(!ignored.contains("mc-media-grid"), "{ignored}");
    // Grid view is saved in turn: the plain address is the grid again.
    let (_, regrid) = get(&client, "/mc-admin/attachment?mode=grid").await;
    assert!(regrid.contains("mc-media-grid"), "{regrid}");
    let (_, plain) = get(&client, "/mc-admin/attachment").await;
    assert!(plain.contains("mc-media-grid"), "{plain}");
    // The list's Thumbnail column shows each image's thumbnail (WordPress's 60 by 60 icon in
    // `WP_Media_List_Table`), and nothing for a file that is not an image.
    assert!(list.contains("Thumbnail"), "{list}");
    assert!(
        list.contains(&format!(
            "<td class=\"mc-list-thumb\"><img src=\"{thumbnail}\" alt=\"\" width=\"60\" height=\"60\""
        )),
        "{list}"
    );
    assert!(
        list.contains("<td class=\"mc-list-thumb\"></td>"),
        "the PDF: {list}"
    );
    // Listed with the file name and type, searchable.
    assert!(list.contains("Harbour Boats"), "{list}");
    assert!(list.contains("Harbour-Boats.jpg"), "{list}");
    assert!(list.contains("application/pdf"), "{list}");
    assert!(
        list.contains(&format!("/mc-admin/attachment/{photo}/edit")),
        "{list}"
    );

    // A page beyond the last is sent to the last page, as `set_pagination_args` redirects;
    // page 1 has no Previous.
    let response = client
        .get("/mc-admin/attachment?sort=col_title&dir=asc&page=99")
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::SeeOther);
    assert_eq!(
        header(&response, "Location"),
        "/mc-admin/attachment?sort=col_title&dir=asc"
    );
    let (_, first) = get(&client, "/mc-admin/attachment?mode=list").await;
    assert!(first.contains("<span>Page 1 of 1"), "{first}");
    assert!(!first.contains(">Previous</a>"), "{first}");

    // A title left empty is the file's name without its extension (`media_handle_upload`).
    let response = post(
        &client,
        &format!("/mc-admin/attachment/{photo}"),
        &[("_token", &csrf), ("title", "  ")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let saved = Post::query().find(&*db, photo).await.unwrap().unwrap();
    assert_eq!(saved.title, "Harbour-Boats");

    // The edit form saves the title, alt text, caption and description.
    let (status, form_page) = get(&client, &format!("/mc-admin/attachment/{photo}/edit")).await;
    assert_eq!(status, Status::Ok, "{form_page}");
    assert!(form_page.contains("name=\"alt\""), "{form_page}");
    let response = post(
        &client,
        &format!("/mc-admin/attachment/{photo}"),
        &[
            ("_token", &csrf),
            ("title", "Boats at dawn"),
            ("alt", "Fishing <b>boats</b> in the harbour"),
            ("caption", "Taken at <em>six</em>"),
            ("description", "<p>A long description</p>"),
        ],
    )
    .await;
    let status = response.status();
    let body = response.into_string().await.unwrap_or_default();
    assert_eq!(status, Status::SeeOther, "{body}");
    let saved = Post::query().find(&*db, photo).await.unwrap().unwrap();
    assert_eq!(saved.title, "Boats at dawn");
    assert_eq!(saved.excerpt, "Taken at <em>six</em>");
    assert_eq!(saved.content, "<p>A long description</p>");
    assert_eq!(
        get_post_meta(&db, photo, "_wp_attachment_image_alt")
            .await
            .unwrap(),
        Some(json!("Fishing boats in the harbour"))
    );
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments&search=dawn")
        .dispatch()
        .await;
    let (_, body, _) = json_of(response).await;
    assert_eq!(body["data"][0]["alt"], "Fishing boats in the harbour");
    let (_, list) = get(&client, "/mc-admin/attachment?q=dawn").await;
    assert!(list.contains("Boats at dawn"), "{list}");
    assert!(!list.contains("Annual Report"), "{list}");
    // The search also matches the file name, as `wp_query_attachment_filenames` adds it.
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments&search=Harbour-Boats")
        .dispatch()
        .await;
    let (_, body, total) = json_of(response).await;
    assert_eq!(total, "1", "{body}");
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments&search=no-such-media")
        .dispatch()
        .await;
    assert_eq!(json_of(response).await.2, "0");

    // The edit form shows the file and its facts, as WordPress's attachment edit screen
    // (`attachment_submitbox_metadata`): the preview with its alternative text, the upload
    // date, the file's address, name, type, size and dimensions.
    let (status, edit_form) = get(&client, &format!("/mc-admin/attachment/{photo}/edit")).await;
    assert_eq!(status, Status::Ok);
    assert!(
        edit_form.contains(&format!(
            "<img class=\"mc-attachment-image\" src=\"{url}\" alt=\"Fishing boats in the harbour\">"
        )),
        "{edit_form}"
    );
    assert!(edit_form.contains("Uploaded on: <strong>"), "{edit_form}");
    assert!(
        edit_form.contains(&format!("id=\"attachment_url\" readonly value=\"{url}\"")),
        "{edit_form}"
    );
    assert!(
        edit_form.contains("File name: <strong>Harbour-Boats.jpg</strong>"),
        "{edit_form}"
    );
    assert!(
        edit_form.contains("File type: <strong>JPG</strong>"),
        "{edit_form}"
    );
    assert!(
        edit_form.contains(&format!(
            "File size: <strong>{} KB</strong>",
            format_kb(jpeg.len())
        )),
        "{edit_form}"
    );
    assert!(
        edit_form.contains("Dimensions: <strong>800 by 600 pixels</strong>"),
        "{edit_form}"
    );
    // The fields are still there, after the facts.
    let facts_at = edit_form.find("mc-attachment-details").unwrap();
    let alt_at = edit_form.find("name=\"alt\"").unwrap();
    assert!(facts_at < alt_at);
    let (_, pdf_form) = get(&client, &format!("/mc-admin/attachment/{report}/edit")).await;
    assert!(
        pdf_form.contains("File type: <strong>PDF</strong>"),
        "{pdf_form}"
    );
    assert!(
        pdf_form.contains(&format!("File size: <strong>{}.00 B</strong>", pdf.len())),
        "{pdf_form}"
    );
    assert!(!pdf_form.contains("Dimensions:"), "{pdf_form}");
    assert!(pdf_form.contains("Annual Report</a>"), "{pdf_form}");

    // Ignite's create is refused: files are uploaded.
    let response = post(
        &client,
        "/mc-admin/attachment",
        &[("_token", &csrf), ("title", "x")],
    )
    .await;
    assert_eq!(response.status(), Status::Forbidden);

    // The upload page (Ruling R129, `media-new`): inside the admin layout, titled as the
    // other screens are, with WordPress's upload area; a form that works without JavaScript.
    let (status, page) = get(&client, "/mc-admin/attachment/new").await;
    assert_eq!(status, Status::Ok, "{page}");
    let title = page
        .split_once("<title>")
        .and_then(|(_, rest)| rest.split_once("</title>"))
        .map(|(title, _)| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    assert!(title.starts_with("Add New Media File · "), "{title}");
    let (_, list_page) = get(&client, "/mc-admin/attachment").await;
    let list_title = list_page
        .split_once("<title>")
        .and_then(|(_, rest)| rest.split_once("</title>"))
        .map(|(title, _)| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    assert_eq!(
        title.strip_prefix("Add New Media File"),
        list_title.strip_prefix("Media"),
        "the same pattern: {title} / {list_title}"
    );
    assert!(page.contains(">Add New Media File</h1>"), "{page}");
    assert!(page.contains("aria-label=\"Main\""), "{page}");
    assert!(page.contains("<aside"), "{page}");
    assert!(page.contains("<main"), "{page}");
    assert!(page.contains("<header"), "{page}");
    assert_eq!(page.matches("<html").count(), 1, "{page}");
    assert!(page.contains("Drop files to upload"), "{page}");
    assert!(page.contains(">or</p>"), "{page}");
    assert!(page.contains(">Select Files</label>"), "{page}");
    assert!(page.contains("enctype=\"multipart/form-data\""), "{page}");
    assert!(page.contains("name=\"async-upload\""), "{page}");
    assert!(
        page.contains("action=\"/mc-admin/attachment/new\""),
        "{page}"
    );
    assert!(page.contains("Maximum upload file size: 512 KB."), "{page}");
    // Ignite's own New form (its fields and its Create button) is gone.
    assert!(!page.contains("name=\"caption\""), "{page}");
    assert!(
        page.contains(&format!(
            "/mc-includes/css/editor.css?ver={}",
            editor_version()
        )),
        "{page}"
    );
    assert!(
        page.contains(&format!(
            "/mc-includes/js/media-upload.js?ver={}",
            editor_version()
        )),
        "{page}"
    );
    let response = client
        .get(format!(
            "/mc-includes/js/media-upload.js?ver={}",
            editor_version()
        ))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::Ok);
    let script = response.into_string().await.unwrap();
    assert!(script.contains("async-upload"), "the uploader");
    assert!(script.contains("has failed to upload."), "the uploader");
    let page_token = token_in(&page);
    assert_eq!(page_token, csrf);
    let browser_upload = |fields: Vec<(&'static str, String)>, file: (&'static str, Vec<u8>)| {
        let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
        client
            .post("/mc-admin/attachment/new")
            .header(multipart_type())
            .body(multipart(&fields, Some((file.0, &file.1))))
    };
    let response = browser_upload(
        vec![("_token", csrf.clone())],
        ("Lighthouse.jpg", jpeg.clone()),
    )
    .dispatch()
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let to = header(&response, "Location");
    let lighthouse: i64 = to
        .strip_prefix("/mc-admin/attachment/")
        .and_then(|rest| rest.strip_suffix("/edit"))
        .unwrap_or_else(|| panic!("to the edit form: {to}"))
        .parse()
        .unwrap();
    assert_eq!(get(&client, &to).await.0, Status::Ok);
    // A refused upload goes back to the upload page, which shows WordPress's message once.
    let response = browser_upload(vec![], ("Lighthouse.jpg", jpeg.clone()))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::SeeOther);
    assert_eq!(header(&response, "Location"), "/mc-admin/attachment/new");
    let (status, body) = get(&client, "/mc-admin/attachment/new").await;
    assert_eq!(status, Status::Ok);
    assert!(
        body.contains("The link you followed has expired."),
        "{body}"
    );
    assert!(body.contains("role=\"alert\""), "{body}");
    let (_, again) = get(&client, "/mc-admin/attachment/new").await;
    assert!(
        !again.contains("The link you followed has expired."),
        "shown once: {again}"
    );
    let response = browser_upload(
        vec![("_token", csrf.clone())],
        ("<b>evil</b>.exe", b"MZ".to_vec()),
    )
    .dispatch()
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let (_, body) = get(&client, "/mc-admin/attachment/new").await;
    assert!(
        body.contains("“&lt;b&gt;evil&lt;/b&gt;.exe” has failed to upload."),
        "{body}"
    );
    assert!(!body.contains("<b>evil"), "{body}");
    assert_eq!(attachments(&db).await, 3);

    // HEAD on the new routes creates nothing and sends no body: the upload page and the query
    // answer as their GET does; `async-upload` has no GET, so HEAD finds no route (Ignite's
    // list route has no resource of that name).
    for (uri, expected) in [
        ("/mc-admin/attachment/new", Status::Ok),
        ("/mc-admin/admin-ajax?action=query-attachments", Status::Ok),
        ("/mc-admin/async-upload", Status::NotFound),
    ] {
        let response = client.head(uri).dispatch().await;
        assert_eq!(response.status(), expected, "{uri}");
        assert!(
            response.into_bytes().await.unwrap_or_default().is_empty(),
            "{uri}"
        );
    }
    assert_eq!(attachments(&db).await, 3);

    // The featured image: an attachment's id is accepted, anything else refused with
    // WordPress's message on the field.
    let response = post(
        &client,
        &format!("/mc-admin/post/{post_id}"),
        &[
            ("_token", &csrf),
            ("title", "With a picture"),
            ("status", "draft"),
            ("featured_media", &post_id_text),
        ],
    )
    .await;
    let status = response.status();
    let body = response.into_string().await.unwrap_or_default();
    assert_eq!(status, Status::UnprocessableEntity, "{body}");
    assert!(body.contains("Invalid featured media ID."), "{body}");
    assert!(!body.contains("must be the id of a media item"), "{body}");
    let response = post(
        &client,
        &format!("/mc-admin/post/{post_id}"),
        &[
            ("_token", &csrf),
            ("title", "With a picture"),
            ("status", "draft"),
            ("featured_media", &photo.to_string()),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    assert_eq!(
        get_post_meta(&db, post_id, "_thumbnail_id").await.unwrap(),
        Some(json!(photo))
    );
    let (_, edit_page) = get(&client, &edit).await;
    assert!(
        edit_page.contains("name=\"featured_media\" type=\"number\""),
        "{edit_page}"
    );
    assert!(
        edit_page.contains(&format!("value=\"{photo}\"")),
        "{edit_page}"
    );
    // The editor's form loads editor.js, which loads the picker, served from the bundle.
    let response = client
        .get(format!("/mc-includes/js/media.js?ver={}", editor_version()))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(
        header(&response, "Content-Type"),
        "text/javascript; charset=utf-8"
    );
    let script = response.into_string().await.unwrap();
    assert!(script.contains("query-attachments"), "the picker script");

    // Delete removes the attachment and its files for good, and the featured image.
    let response = post(
        &client,
        &format!("/mc-admin/attachment/{photo}/delete"),
        &[("_token", &csrf)],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    assert!(Post::query().find(&*db, photo).await.unwrap().is_none());
    for name in [
        "Harbour-Boats.jpg",
        "Harbour-Boats-300x225.jpg",
        "Harbour-Boats-150x150.jpg",
    ] {
        assert!(!on_disk(name).exists(), "{name} is deleted");
    }
    assert_eq!(
        get_post_meta(&db, post_id, "_thumbnail_id").await.unwrap(),
        None
    );
    assert_eq!(
        get(&client, &format!("/mc-admin/attachment/{photo}/edit"))
            .await
            .0,
        Status::NotFound
    );
    // A post is not an attachment: its id is no media screen's.
    assert_eq!(
        get(&client, &format!("/mc-admin/attachment/{post_id}/edit"))
            .await
            .0,
        Status::NotFound
    );
    sign_out(&client).await;

    // Boxed: the flow's future is too large for the test thread's stack otherwise.
    Box::pin(an_author_manages_their_own_media(
        &client,
        &db,
        &author,
        &jpeg,
        lighthouse,
        &post_id_text,
    ))
    .await;

    Box::pin(the_grid_loads_more_searches_and_links_the_file(
        &client, &editor,
    ))
    .await;

    // A subscriber may not upload or list.
    sign_in(&client, &subscriber).await;
    let csrf = dashboard_token(&client).await;
    let before = attachments(&db).await;
    let response = upload(&client, Some(&csrf), &[], Some(("nope.jpg", &jpeg))).await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::Forbidden);
    assert_eq!(
        body["data"]["message"],
        "Sorry, you are not allowed to upload files."
    );
    let response = client
        .get("/mc-admin/admin-ajax?action=query-attachments")
        .dispatch()
        .await;
    assert_eq!(json_of(response).await.0, Status::Forbidden);
    for uri in ["/mc-admin/attachment", "/mc-admin/attachment/new"] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::Forbidden, "{uri}: {body}");
    }
    let response = client
        .post("/mc-admin/attachment/new")
        .header(multipart_type())
        .body(multipart(&[("_token", &csrf)], Some(("nope.jpg", &jpeg))))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::Forbidden);
    assert_eq!(attachments(&db).await, before);
    sign_out(&client).await;

    // Fail closed: a second app in the process finds Ignite's `attachment` taken by the first;
    // it does not serve the media screens, and refuses them instead of letting Ignite's coarse
    // grants decide.
    let second = Client::tracked(rocket_with_options(
        config(scratch.url(), uploads.path().to_path_buf()),
        AppOptions {
            database: Some(Arc::clone(&db)),
            ..AppOptions::default()
        },
    ))
    .await
    .expect("the second app ignites");
    sign_in(&second, &editor).await;
    for uri in [
        "/mc-admin/attachment".to_owned(),
        "/mc-admin/attachment/new".to_owned(),
        format!("/mc-admin/attachment/{lighthouse}/edit"),
    ] {
        let (status, body) = get(&second, &uri).await;
        assert_eq!(status, Status::ServiceUnavailable, "{uri}: {body}");
        assert!(body.contains("not available"), "{uri}: {body}");
    }
    let csrf = dashboard_token(&second).await;
    let response = post(
        &second,
        &format!("/mc-admin/attachment/{lighthouse}/delete"),
        &[("_token", &csrf)],
    )
    .await;
    assert_eq!(response.status(), Status::ServiceUnavailable);
    assert!(
        Post::query()
            .find(&*db, lighthouse)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(get(&second, "/mc-admin").await.0, Status::Ok);
    db.close().await;
}

#[test]
fn without_the_ignite_database_url_the_media_endpoints_answer_the_503_page() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    rocket::async_test(on_sqlite());
}

async fn on_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("media.db").display()
    );
    let db = Arc::new(Database::connect(&url).await.unwrap());
    mission_control_testing::create_users_table(&db).await;
    mission_control_core::migrations::migrator()
        .unwrap()
        .run(&db)
        .await
        .unwrap();
    let client = Client::tracked(rocket_with_options(
        config(&url, dir.path().join("uploads")),
        AppOptions {
            database: Some(Arc::clone(&db)),
            ..AppOptions::default()
        },
    ))
    .await
    .expect("the app ignites");
    // Ignite's panel is built once per process (it keeps the resource slugs it takes, and the
    // flow of this file holds them), so this test leaves `DATABASE_URL` unset and checks the one
    // refusal that remains: an admin whose `DATABASE_URL` is not the site's database.
    // The admin's 503 page answers every media path.
    for uri in [
        "/mc-admin/attachment",
        "/mc-admin/attachment/new",
        "/mc-admin/admin-ajax?action=query-attachments",
    ] {
        let (status, body) = get(&client, uri).await;
        assert_eq!(status, Status::ServiceUnavailable, "{uri}");
        assert!(body.contains("DATABASE_URL"), "{uri}: {body}");
    }
    let response = client
        .post("/mc-admin/async-upload")
        .header(multipart_type())
        .body(multipart(&[], None))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::ServiceUnavailable);
    db.close().await;
}

/// An author (upload_files) uploads, lists, edits and deletes their own files, as `upload`,
/// `media-new` and `map_meta_cap`'s `edit_post` and `delete_post` let them; not another
/// user's file (`lighthouse`), nor attach to the editor's post (`post_id`).
async fn an_author_manages_their_own_media(
    client: &Client,
    db: &Database,
    author: &str,
    jpeg: &[u8],
    lighthouse: i64,
    post_id_text: &str,
) {
    sign_in(client, author).await;
    let csrf = dashboard_token(client).await;
    let (_, dashboard) = get(client, "/mc-admin").await;
    assert!(
        dashboard.contains("href=\"/mc-admin/attachment\""),
        "the Media entry: {dashboard}"
    );
    let response = upload(client, Some(&csrf), &[], Some(("mine.jpg", jpeg))).await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::Ok, "{body}");
    let mine = body["data"]["id"].as_i64().expect("the upload's id");
    let response = upload(
        client,
        Some(&csrf),
        &[("post_id", post_id_text)],
        Some(("theirs.jpg", jpeg)),
    )
    .await;
    let (status, body, _) = json_of(response).await;
    assert_eq!(status, Status::Forbidden);
    assert_eq!(
        body["data"]["message"],
        "Sorry, you are not allowed to attach files to this post."
    );
    let (status, page) = get(client, "/mc-admin/attachment/new").await;
    assert_eq!(status, Status::Ok, "{page}");
    assert!(page.contains("Drop files to upload"), "{page}");
    let response = client
        .post("/mc-admin/attachment/new")
        .header(multipart_type())
        .body(multipart(
            &[("_token", &csrf)],
            Some(("Author-Shot.jpg", jpeg)),
        ))
        .dispatch()
        .await;
    assert_eq!(response.status(), Status::SeeOther);
    let to = header(&response, "Location");
    let shot: i64 = to
        .strip_prefix("/mc-admin/attachment/")
        .and_then(|rest| rest.strip_suffix("/edit"))
        .unwrap_or_else(|| panic!("to the edit form: {to}"))
        .parse()
        .unwrap();
    // The list shows every file, with Edit on the author's own only.
    let (status, list) = get(client, "/mc-admin/attachment").await;
    assert_eq!(status, Status::Ok, "{list}");
    let (_, list) = get(client, "/mc-admin/attachment?q=Author-Shot").await;
    assert!(
        list.contains(&format!("/mc-admin/attachment/{shot}/edit")),
        "{list}"
    );
    let (_, list) = get(client, "/mc-admin/attachment?q=Lighthouse").await;
    assert!(list.contains("Lighthouse"), "{list}");
    assert!(
        !list.contains(&format!("/mc-admin/attachment/{lighthouse}/edit")),
        "{list}"
    );
    let (status, form_page) = get(client, &format!("/mc-admin/attachment/{shot}/edit")).await;
    assert_eq!(status, Status::Ok, "{form_page}");
    // An author has no `unfiltered_html`: the save runs kses, as `edit_post` does.
    let response = post(
        client,
        &format!("/mc-admin/attachment/{shot}"),
        &[
            ("_token", &csrf),
            ("title", "My shot"),
            ("caption", "Taken <em>today</em>"),
            ("description", "<p>Mine</p><script>alert(1)</script>"),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let saved = Post::query().find(db, shot).await.unwrap().unwrap();
    assert_eq!(saved.title, "My shot");
    assert_eq!(saved.excerpt, "Taken <em>today</em>");
    assert!(saved.content.contains("<p>Mine</p>"), "{}", saved.content);
    assert!(!saved.content.contains("<script"), "{}", saved.content);
    // Another user's file: no edit form, no save, no Delete.
    let (status, body) = get(client, &format!("/mc-admin/attachment/{lighthouse}/edit")).await;
    assert_eq!(status, Status::Forbidden, "{body}");
    let response = post(
        client,
        &format!("/mc-admin/attachment/{lighthouse}"),
        &[("_token", &csrf), ("title", "Taken over")],
    )
    .await;
    assert_eq!(response.status(), Status::Forbidden);
    let response = post(
        client,
        &format!("/mc-admin/attachment/{lighthouse}/delete"),
        &[("_token", &csrf)],
    )
    .await;
    assert_eq!(response.status(), Status::Forbidden);
    let kept = Post::query().find(db, lighthouse).await.unwrap().unwrap();
    assert_ne!(kept.title, "Taken over");
    // The author deletes their own files.
    for id in [shot, mine] {
        let response = post(
            client,
            &format!("/mc-admin/attachment/{id}/delete"),
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "{id}");
        assert!(Post::query().find(db, id).await.unwrap().is_none(), "{id}");
    }
    sign_out(client).await;
}

/// The ids, file names and `X-MC-TotalPages` of one `query-attachments` answer, with its total.
async fn grid_page(client: &Client, query: &str) -> (Vec<i64>, Vec<String>, String, String) {
    let response = client
        .get(format!(
            "/mc-admin/admin-ajax?action=query-attachments{query}"
        ))
        .dispatch()
        .await;
    let pages = header(&response, "X-MC-TotalPages");
    let (status, body, total) = json_of(response).await;
    assert_eq!(status, Status::Ok, "{query}: {body}");
    let items = body["data"].as_array().cloned().unwrap_or_default();
    let ids = items.iter().map(|i| i["id"].as_i64().unwrap()).collect();
    let names = items
        .iter()
        .map(|i| i["filename"].as_str().unwrap_or_default().to_owned())
        .collect();
    (ids, names, total, pages)
}

/// The grid's Load more, search and filter, and the details panel's link to the file, as
/// WordPress's media grid (`wp.media.model.Query`, 80 items a request; `wp_ajax_query_attachments`
/// with `s`; `tmpl-attachment-details-two-column`'s "View media file").
async fn the_grid_loads_more_searches_and_links_the_file(client: &Client, editor: &str) {
    // Each part boxed: the test thread's stack holds the flow's frames already.
    let (csrf, uploaded) = Box::pin(grid_uploads(client, editor)).await;
    Box::pin(grid_pages(client, &csrf, &uploaded)).await;
    Box::pin(grid_script(client)).await;
    for id in uploaded {
        let response = post(
            client,
            &format!("/mc-admin/attachment/{id}/delete"),
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "{id}");
    }
    sign_out(client).await;
}

/// Signs `editor` in and uploads seven small images; their token and ids, oldest first.
async fn grid_uploads(client: &Client, editor: &str) -> (String, Vec<i64>) {
    sign_in(client, editor).await;
    let csrf = dashboard_token(client).await;
    let tiny = jpeg_bytes(8, 8);
    let mut uploaded = Vec::new();
    for name in [
        "browse-1.jpg",
        "browse-2.jpg",
        "browse-3.jpg",
        "browse-4.jpg",
        "browse-5.jpg",
        "pier-1.jpg",
        "pier-2.jpg",
    ] {
        let response = upload(client, Some(&csrf), &[], Some((name, &tiny))).await;
        let (status, body, _) = json_of(response).await;
        assert_eq!(status, Status::Ok, "{name}: {body}");
        uploaded.push(body["data"]["id"].as_i64().unwrap());
    }
    (csrf, uploaded)
}

/// The grid's markup, its pages, the search and the filter.
async fn grid_pages(client: &Client, csrf: &str, uploaded: &[i64]) {
    // The grid asks for WordPress's page size, 80 (`wp.media.model.Query`'s `posts_per_page`),
    // and has WordPress's type filter next to the search.
    let (status, grid) = get(client, "/mc-admin/attachment?mode=grid").await;
    assert_eq!(status, Status::Ok, "{grid}");
    assert!(grid.contains("data-per-page=\"80\""), "{grid}");
    assert!(grid.contains("<select id=\"mc-grid-filter\""), "{grid}");
    assert!(
        grid.contains("<option value=\"\" selected>All media items</option>"),
        "{grid}"
    );
    assert!(
        grid.contains("<option value=\"image\">Images</option>"),
        "{grid}"
    );

    // The first page and the next ones: every item once, newest first.
    let (all, _, total, _) = grid_page(client, "&per_page=80").await;
    let count: usize = total.parse().unwrap();
    assert!(count >= 7, "{total}");
    assert_eq!(all.len(), count.min(80));
    assert_eq!(
        &all[..7],
        uploaded.iter().rev().copied().collect::<Vec<_>>()
    );
    let (first, _, _, pages) = grid_page(client, "&per_page=3&page=1").await;
    assert_eq!(first, all[..3]);
    assert_eq!(pages, count.div_ceil(3).to_string());
    let (second, _, _, _) = grid_page(client, "&per_page=3&page=2").await;
    assert_eq!(second, all[3..6]);

    // The next page keeps the search: only the matching items, on every page.
    let (one, names_one, total, pages) =
        grid_page(client, "&search=browse&per_page=2&page=1").await;
    assert_eq!((total.as_str(), pages.as_str()), ("5", "3"));
    let (two, names_two, _, _) = grid_page(client, "&search=browse&per_page=2&page=2").await;
    let (three, names_three, _, _) = grid_page(client, "&search=browse&per_page=2&page=3").await;
    assert_eq!((one.len(), two.len(), three.len()), (2, 2, 1));
    for name in names_one.iter().chain(&names_two).chain(&names_three) {
        assert!(name.starts_with("browse-"), "{name}");
    }
    // ... and the filter.
    let (_, _, total, _) = grid_page(client, "&search=browse&type=image&per_page=2&page=2").await;
    assert_eq!(total, "5");
    let (none, _, total, _) = grid_page(client, "&search=browse&type=audio").await;
    assert_eq!((none.len(), total.as_str()), (0, "0"));

    // The search matches a title, and a file name the title no longer shows.
    let renamed = uploaded[5];
    let response = post(
        client,
        &format!("/mc-admin/attachment/{renamed}"),
        &[("_token", csrf), ("title", "Lighthouse keeper at noon")],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    let (found, _, _, _) = grid_page(client, "&search=keeper").await;
    assert_eq!(found, [renamed]);
    let (found, _, _, _) = grid_page(client, "&search=pier-1").await;
    assert_eq!(found, [renamed]);

    // An empty search is no search: the full list.
    for empty in ["&search=", "&search=%20%20"] {
        let (ids, _, total, _) = grid_page(client, &format!("{empty}&per_page=80")).await;
        assert_eq!((ids, total), (all.clone(), count.to_string()), "{empty}");
    }
}

/// The grid's script.
async fn grid_script(client: &Client) {
    // The grid's script: the page size from the page, the search and the filter on every
    // request, and the details panel's "View media file" opening the file in a new tab.
    let response = client
        .get(format!(
            "/mc-includes/js/media-grid.js?ver={}",
            editor_version()
        ))
        .dispatch()
        .await;
    let script = response.into_string().await.unwrap();
    assert!(
        script.contains("getAttribute('data-per-page')"),
        "page size"
    );
    assert!(
        script.contains("url.searchParams.set('search', query)"),
        "search"
    );
    assert!(
        script.contains("url.searchParams.set('type', type)"),
        "filter"
    );
    assert!(
        script.contains("el('a', 'mc-grid-view', 'View media file')"),
        "link"
    );
    assert!(script.contains("view.href = item.url;"), "the file");
    assert!(script.contains("view.target = '_blank';"), "a new tab");
    assert!(script.contains("view.rel = 'noopener';"), "noopener");
}
