//! Unit tests for the HTTP source (W7b). They run a local server on loopback, which the public
//! policy refuses, so the source here is built with `allow_loopback` set. Only this test build has
//! that field. The refusals of the public policy are in `tests/fetch.rs`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mission_control_core::media::{ImageSizes, LocalStorage, Storage, get_attachment};
use mission_control_core::migrations::migrator;
use orbit_orm::{Database, Value, raw};

use super::{FetchOutcome, FetchSkip, HttpMedia};
use crate::ledger::{self, SourceKind};
use crate::wp2mc::media::{AttachmentItem, MediaOutcome, MediaSkip};
use mission_control_testing::{create_users_table, database, unique_email};

const SITE: &str = "https://blog.example.com";
const LIMIT: u64 = 10 * 1024 * 1024;
/// A 400 by 300 JPEG, 6.7 KB, from `tests/fixtures/media/`.
const JPEG: &[u8] = include_bytes!("../../../tests/fixtures/media/image.jpg");

/// What the local server answers: a status, a body, whether it sends a `Content-Length`, and a
/// `Location` for a redirect.
#[derive(Clone)]
struct Answer {
    status: u16,
    body: Vec<u8>,
    length: bool,
    location: Option<String>,
}

impl Answer {
    fn ok(body: &[u8]) -> Self {
        Self {
            status: 200,
            body: body.to_vec(),
            length: true,
            location: None,
        }
    }

    fn redirect(to: &str) -> Self {
        Self {
            status: 302,
            body: Vec::new(),
            length: true,
            location: Some(to.to_owned()),
        }
    }
}

/// A local server that answers each request with `route(path)`. Returns its base address and the
/// request lines it has seen.
fn serve(route: impl Fn(&str) -> Answer + Send + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().take(32) {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
            records.lock().expect("records").push(request);
            let answer = route(&path);
            let mut head = format!(
                "HTTP/1.1 {} Test\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n",
                answer.status
            );
            if let Some(location) = &answer.location {
                head.push_str(&format!("Location: {location}\r\n"));
            }
            if answer.length {
                head.push_str(&format!("Content-Length: {}\r\n", answer.body.len()));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&answer.body);
        }
    });
    (format!("http://{address}"), seen)
}

/// A scratch folder for one test: `store/` is Mission Control's uploads.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mc-w7b-unit-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("store")).expect("the scratch folder is made");
        Self { root }
    }

    fn store(&self) -> PathBuf {
        self.root.join("store")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The source over `scratch`, with loopback allowed for the local server.
fn source(scratch: &Scratch, base: &str, max_bytes: u64) -> HttpMedia {
    let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(scratch.store()));
    let mut media = HttpMedia::new(storage, Arc::new(ImageSizes::new()), max_bytes, base, true);
    media.allow_loopback = true;
    media
}

async fn ready() -> (mission_control_testing::TestDatabase, i64) {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator()
        .expect("the core migrations are valid")
        .run(test.db())
        .await
        .expect("the core migrations run");
    let email = unique_email("author");
    raw::execute(
        test.db(),
        "INSERT INTO users (name, email, password_hash, created_at) VALUES ('author', ?, '', NULL)",
        &[Value::from(email.as_str())],
    )
    .await
    .expect("the author is inserted");
    let row: Option<(i64,)> = raw::fetch_optional(
        test.db(),
        "SELECT id FROM users WHERE email = ?",
        &[Value::from(email.as_str())],
    )
    .await
    .expect("the author is read back");
    let (author,) = row.expect("the author exists");
    (test, author)
}

fn item(author: i64, source_id: i64, attached_file: &str) -> AttachmentItem<'_> {
    AttachmentItem {
        source_id,
        attached_file,
        post_date: "2003-05-06 10:00:00",
        title: "Harbour",
        caption: "Boats at dawn",
        description: "",
        alt: "The harbour",
        parent: None,
        author,
    }
}

async fn attachment_rows(db: &Database) -> i64 {
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT COUNT(*) FROM posts WHERE post_type = ?",
        &[Value::from("attachment")],
    )
    .await
    .expect("the attachments are counted");
    row.map_or(0, |(count,)| count)
}

#[tokio::test]
async fn a_jpeg_is_fetched_with_a_relative_url_and_imported_like_a_local_file() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("ok");
    let (base, requests) = serve(|_| Answer::ok(JPEG));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 2, "2003/05/image.jpg"),
            "/wp-content/uploads/2003/05/image.jpg",
        )
        .await
        .expect("the fetch runs");

    let FetchOutcome::Media(MediaOutcome::Imported {
        local_id,
        path,
        sizes,
        relinked,
    }) = outcome
    else {
        panic!("the JPEG is imported, got {outcome:?}");
    };
    assert_eq!(path, "2003/05/image.jpg");
    assert_eq!(sizes, 2, "thumbnail and medium are made");
    assert!(!relinked);
    {
        let seen = requests.lock().expect("records");
        assert_eq!(seen.len(), 1, "one GET is sent");
        assert!(
            seen[0].starts_with("GET /wp-content/uploads/2003/05/image.jpg "),
            "the request is for the resolved path, got {:?}",
            seen[0]
        );
    }
    let stored = fs::read(scratch.store().join("2003/05/image.jpg")).expect("the copy exists");
    assert_eq!(stored, JPEG, "the fetched bytes are stored unchanged");
    let attachment = get_attachment(db, local_id)
        .await
        .expect("the attachment reads")
        .expect("the attachment exists");
    assert_eq!(attachment.mime_type, "image/jpeg");
    assert_eq!(attachment.alt, "The harbour");
    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 2)
            .await
            .expect("the ledger reads"),
        Some(local_id)
    );
}

#[tokio::test]
async fn an_absolute_url_is_fetched_as_it_is() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("absolute");
    let (base, requests) = serve(|_| Answer::ok(JPEG));
    let media = source(&scratch, "https://unused.example.com", LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 3, "2003/05/photo.jpg"),
            &format!("{base}/files/photo.jpg"),
        )
        .await
        .expect("the fetch runs");

    assert!(matches!(
        outcome,
        FetchOutcome::Media(MediaOutcome::Imported { .. })
    ));
    let seen = requests.lock().expect("records");
    assert!(
        seen[0].starts_with("GET /files/photo.jpg "),
        "got {:?}",
        seen[0]
    );
}

#[tokio::test]
async fn a_redirect_is_followed_and_its_target_is_imported() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("redirect");
    let (base, requests) = serve(|path| {
        if path == "/start.jpg" {
            Answer::redirect("/final/image.jpg")
        } else {
            Answer::ok(JPEG)
        }
    });
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 13, "2003/05/image.jpg"),
            "/start.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(matches!(
        outcome,
        FetchOutcome::Media(MediaOutcome::Imported { .. })
    ));
    let seen = requests.lock().expect("records");
    assert_eq!(
        seen.len(),
        2,
        "the start and the redirect target are requested"
    );
    assert!(
        seen[1].starts_with("GET /final/image.jpg "),
        "got {:?}",
        seen[1]
    );
}

#[tokio::test]
async fn a_redirect_to_a_private_address_is_refused_before_it_is_connected() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("redirect-private");
    let (base, requests) = serve(|_| Answer::redirect("http://10.0.0.1:9/image.jpg"));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 14, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert_eq!(
        outcome,
        FetchOutcome::Skipped {
            url: "/image.jpg".to_owned(),
            reason: FetchSkip::Blocked("10.0.0.1".parse().expect("an address")),
        }
    );
    assert_eq!(
        requests.lock().expect("records").len(),
        1,
        "only the first hop is sent"
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_redirect_to_the_metadata_address_is_refused() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("redirect-metadata");
    let (base, requests) = serve(|_| Answer::redirect("http://169.254.169.254/latest/meta-data/"));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 15, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(
            outcome,
            FetchOutcome::Skipped {
                reason: FetchSkip::Blocked(_),
                ..
            }
        ),
        "got {outcome:?}"
    );
    assert_eq!(requests.lock().expect("records").len(), 1);
}

#[tokio::test]
async fn a_redirect_loop_stops_after_the_redirect_limit() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("loop");
    let (base, requests) = serve(|_| Answer::redirect("/loop.jpg"));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 16, "2003/05/image.jpg"),
            "/loop.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(
            outcome,
            FetchOutcome::Skipped {
                reason: FetchSkip::Request(_),
                ..
            }
        ),
        "got {outcome:?}"
    );
    assert_eq!(
        requests.lock().expect("records").len(),
        6,
        "the first request and five redirects"
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_file_over_the_upload_limit_is_refused_by_its_content_length() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("big-length");
    let (base, _requests) = serve(|_| Answer::ok(JPEG));
    let media = source(&scratch, &base, 1024);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 4, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(
            outcome,
            FetchOutcome::Skipped {
                reason: FetchSkip::Refused(_),
                ..
            }
        ),
        "an over-limit file is refused, got {outcome:?}"
    );
    assert_eq!(attachment_rows(db).await, 0, "no row is written");
    assert!(!scratch.store().join("2003/05/image.jpg").exists());
    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 4)
            .await
            .expect("the ledger reads"),
        None
    );
}

#[tokio::test]
async fn a_file_over_the_upload_limit_is_refused_when_it_is_streamed() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("big-stream");
    let (base, _requests) = serve(|_| Answer {
        status: 200,
        body: JPEG.to_vec(),
        length: false,
        location: None,
    });
    let media = source(&scratch, &base, 1024);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 5, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(
            outcome,
            FetchOutcome::Skipped {
                reason: FetchSkip::Refused(_),
                ..
            }
        ),
        "a streamed over-limit file is refused, got {outcome:?}"
    );
    assert_eq!(attachment_rows(db).await, 0);
    assert!(!scratch.store().join("2003/05/image.jpg").exists());
}

#[tokio::test]
async fn bytes_that_are_not_the_type_the_name_claims_are_refused() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("wrong");
    let (base, _requests) = serve(|_| Answer::ok(b"<html>not a picture</html>"));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 6, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    let FetchOutcome::Media(MediaOutcome::Skipped { path, reason }) = outcome else {
        panic!("wrong bytes are refused by the upload check, got {outcome:?}");
    };
    assert_eq!(path, "2003/05/image.jpg");
    assert!(matches!(reason, MediaSkip::Refused(_)), "got {reason:?}");
    assert_eq!(attachment_rows(db).await, 0, "no row is written");
    assert!(!scratch.store().join("2003/05/image.jpg").exists());
}

#[tokio::test]
async fn an_empty_body_is_refused() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("empty");
    let (base, _requests) = serve(|_| Answer::ok(b""));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 7, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(outcome, FetchOutcome::Media(MediaOutcome::Skipped { .. })),
        "an empty file is refused, got {outcome:?}"
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn an_error_status_writes_no_row() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("status");
    let (base, _requests) = serve(|_| Answer {
        status: 404,
        body: b"gone".to_vec(),
        length: true,
        location: None,
    });
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 8, "2003/05/image.jpg"),
            "/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert_eq!(
        outcome,
        FetchOutcome::Skipped {
            url: "/image.jpg".to_owned(),
            reason: FetchSkip::Status(404),
        }
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn an_attachment_that_is_already_imported_is_not_fetched_again() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("again");
    let (base, requests) = serve(|_| Answer::ok(JPEG));
    let media = source(&scratch, &base, LIMIT);
    let entry = item(author, 9, "2003/05/image.jpg");

    let first = media
        .fetch(db, SITE, &entry, "/image.jpg")
        .await
        .expect("the first run");
    let FetchOutcome::Media(MediaOutcome::Imported { local_id, .. }) = first else {
        panic!("the first run imports, got {first:?}");
    };
    let second = media
        .fetch(db, SITE, &entry, "/image.jpg")
        .await
        .expect("the second run");

    assert_eq!(
        second,
        FetchOutcome::Media(MediaOutcome::AlreadyImported { local_id })
    );
    assert_eq!(
        requests.lock().expect("records").len(),
        1,
        "one GET in total"
    );
    assert_eq!(attachment_rows(db).await, 1);
}

#[tokio::test]
async fn a_missing_attached_file_takes_its_name_from_the_url() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("no-meta");
    let (base, requests) = serve(|_| Answer::ok(JPEG));
    let media = source(&scratch, &base, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 12, ""),
            "/wp-content/uploads/2003/05/image.jpg",
        )
        .await
        .expect("the fetch runs");

    let FetchOutcome::Media(MediaOutcome::Imported { path, .. }) = outcome else {
        panic!("the file is imported under the URL's name, got {outcome:?}");
    };
    assert_eq!(
        path, "2003/05/image.jpg",
        "the folder is the item's own date"
    );
    assert_eq!(requests.lock().expect("records").len(), 1);
}
