//! Media, HTTP source (plan section 4, W7b): an attachment's file is fetched from its
//! `wp:attachment_url`, relative URLs resolved against `wp:base_site_url`. Off unless the operator
//! turns it on, as WordPress has it. Over `MC_UPLOAD_MAX_BYTES`, or bytes that are not the type
//! the name claims, the file is refused and writes no row. The fetch runs against a local server.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mission_control_core::media::{ImageSizes, LocalStorage, Storage, get_attachment};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::fetch::{FetchOutcome, FetchSkip, HttpMedia};
use mission_control_import::wp2mc::media::{AttachmentItem, MediaOutcome, MediaSkip};
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, Value, raw};

const SITE: &str = "https://blog.example.com";
const LIMIT: u64 = 10 * 1024 * 1024;
/// A 400 by 300 JPEG, 6.7 KB, from `tests/fixtures/media/`.
const JPEG: &[u8] = include_bytes!("fixtures/media/image.jpg");

/// How the local server answers: the status, the body, and whether it sends a `Content-Length`.
#[derive(Clone)]
struct Answer {
    status: u16,
    body: Vec<u8>,
    length: bool,
}

impl Answer {
    fn ok(body: &[u8]) -> Self {
        Self {
            status: 200,
            body: body.to_vec(),
            length: true,
        }
    }
}

/// A local server that gives `answer` to every request. Returns its base address and the request
/// lines it has seen, so a test can count the requests.
fn serve(answer: Answer) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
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
            records.lock().expect("records").push(request);
            let mut head = format!(
                "HTTP/1.1 {} Test\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n",
                answer.status
            );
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

/// A scratch folder for one test: `store/` is Mission Control's uploads. Removed when the test
/// ends, even when it fails.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mc-w7b-{label}-{}", std::process::id()));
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

/// The HTTP source over `scratch`'s storage, with the site address the server gave.
fn source(scratch: &Scratch, base: &str, enabled: bool, max_bytes: u64) -> HttpMedia {
    let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(scratch.store()));
    HttpMedia::new(
        storage,
        Arc::new(ImageSizes::new()),
        max_bytes,
        base,
        enabled,
    )
    .expect("the client is built")
}

/// A database with the core migrations, and an author for the attachments. The `users` table is
/// shared on a server and never emptied, so the author gets a unique email and its own ID.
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

/// An attachment item with `_wp_attached_file` = `attached_file`.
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
async fn fetching_is_off_unless_the_operator_turns_it_on() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("off");
    let (base, requests) = serve(Answer::ok(JPEG));

    let media = source(&scratch, &base, false, LIMIT);
    assert!(!media.is_on(), "the source is off when it is not enabled");
    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 1, "2003/05/image.jpg"),
            "/wp-content/uploads/2003/05/image.jpg",
        )
        .await
        .expect("the fetch runs");

    assert_eq!(outcome, FetchOutcome::Off);
    assert!(
        requests.lock().expect("records").is_empty(),
        "no request is sent"
    );
    assert_eq!(attachment_rows(db).await, 0);
    assert!(!scratch.store().join("2003/05/image.jpg").exists());
}

#[tokio::test]
async fn a_jpeg_is_fetched_with_a_relative_url_and_imported_like_a_local_file() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("ok");
    let (base, requests) = serve(Answer::ok(JPEG));

    let media = source(&scratch, &base, true, LIMIT);
    assert!(media.is_on());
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
    let (base, requests) = serve(Answer::ok(JPEG));

    let media = source(&scratch, "https://unused.example.com", true, LIMIT);
    let url = format!("{base}/files/photo.jpg");
    let outcome = media
        .fetch(db, SITE, &item(author, 3, "2003/05/photo.jpg"), &url)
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
async fn a_file_over_the_upload_limit_is_refused_by_its_content_length() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("big-length");
    let (base, _requests) = serve(Answer::ok(JPEG));

    let media = source(&scratch, &base, true, 1024);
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
    let (base, _requests) = serve(Answer {
        status: 200,
        body: JPEG.to_vec(),
        length: false,
    });

    let media = source(&scratch, &base, true, 1024);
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
    let (base, _requests) = serve(Answer::ok(b"<html>not a picture</html>"));

    let media = source(&scratch, &base, true, LIMIT);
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
    let (base, _requests) = serve(Answer::ok(b""));

    let media = source(&scratch, &base, true, LIMIT);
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
    let (base, _requests) = serve(Answer {
        status: 404,
        body: b"gone".to_vec(),
        length: true,
    });

    let media = source(&scratch, &base, true, LIMIT);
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
    let (base, requests) = serve(Answer::ok(JPEG));
    let media = source(&scratch, &base, true, LIMIT);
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
async fn a_path_that_leaves_the_uploads_is_refused_before_any_request() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("unsafe");
    let (base, requests) = serve(Answer::ok(JPEG));
    let media = source(&scratch, &base, true, LIMIT);

    for attached in [
        "../../evil.jpg",
        "2003/../x.jpg",
        "/etc/x.jpg",
        "2003\\x.jpg",
    ] {
        let outcome = media
            .fetch(db, SITE, &item(author, 10, attached), "/image.jpg")
            .await
            .expect("the fetch runs");
        assert!(
            matches!(
                outcome,
                FetchOutcome::Skipped {
                    reason: FetchSkip::UnsafePath,
                    ..
                }
            ),
            "{attached:?} is refused, got {outcome:?}"
        );
    }
    assert!(
        requests.lock().expect("records").is_empty(),
        "no request is sent"
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_missing_attached_file_takes_its_name_from_the_url() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("no-meta");
    let (base, requests) = serve(Answer::ok(JPEG));
    let media = source(&scratch, &base, true, LIMIT);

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

#[tokio::test]
async fn a_url_that_is_not_http_is_refused_before_any_request() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("scheme");
    let (base, requests) = serve(Answer::ok(JPEG));
    let media = source(&scratch, &base, true, LIMIT);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 11, "2003/05/image.jpg"),
            "file:///etc/passwd",
        )
        .await
        .expect("the fetch runs");

    assert!(
        matches!(
            outcome,
            FetchOutcome::Skipped {
                reason: FetchSkip::BadUrl(_),
                ..
            }
        ),
        "a file: URL is refused, got {outcome:?}"
    );
    assert!(requests.lock().expect("records").is_empty());
    assert_eq!(attachment_rows(db).await, 0);
}
