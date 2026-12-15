//! Media, HTTP source (plan section 4, W7b), with the public policy: the source is off unless the
//! operator turns it on, and it never connects to a loopback, private, link-local or unspecified
//! address, whether the URL names it, a name resolves to it, or a redirect gives it. The fetch
//! paths that need a server are in `src/wp2mc/fetch/tests.rs`, which allows loopback for that
//! server only.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mission_control_core::media::{ImageSizes, LocalStorage, Storage};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::fetch::{FetchOutcome, FetchSkip, HttpMedia, blocked_address};
use mission_control_import::wp2mc::media::AttachmentItem;
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, Value, raw};

const SITE: &str = "https://blog.example.com";
const LIMIT: u64 = 10 * 1024 * 1024;

/// A local server that answers every request with a 200 and records each request line.
fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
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
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nJPEG",
            );
        }
    });
    (format!("http://{address}"), seen)
}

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

fn source(scratch: &Scratch, enabled: bool) -> HttpMedia {
    let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(scratch.store()));
    HttpMedia::new(
        storage,
        Arc::new(ImageSizes::new()),
        LIMIT,
        "https://unused.example.com",
        enabled,
    )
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
        caption: "",
        description: "",
        alt: "",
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
    let (base, requests) = serve();

    let media = source(&scratch, false);
    assert!(!media.is_on(), "the source is off when it is not enabled");
    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 1, "2003/05/image.jpg"),
            &format!("{base}/image.jpg"),
        )
        .await
        .expect("the fetch runs");

    assert_eq!(outcome, FetchOutcome::Off);
    assert!(
        requests.lock().expect("records").is_empty(),
        "no request is sent"
    );
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_loopback_url_is_refused_before_any_connection() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("loopback");
    let (base, requests) = serve();
    let media = source(&scratch, true);

    let url = format!("{base}/wp-content/uploads/2003/05/image.jpg");
    let outcome = media
        .fetch(db, SITE, &item(author, 2, "2003/05/image.jpg"), &url)
        .await
        .expect("the fetch runs");

    assert_eq!(
        outcome,
        FetchOutcome::Skipped {
            url: url.clone(),
            reason: FetchSkip::Blocked("127.0.0.1".parse().expect("an address")),
        }
    );
    assert!(
        requests.lock().expect("records").is_empty(),
        "the server is never reached"
    );
    assert_eq!(attachment_rows(db).await, 0);
    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 2)
            .await
            .expect("the ledger reads"),
        None
    );
    assert!(!scratch.store().join("2003/05/image.jpg").exists());
}

#[tokio::test]
async fn a_name_that_resolves_to_loopback_is_refused_before_any_connection() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("localhost");
    let (base, requests) = serve();
    let port = base.rsplit(':').next().expect("a port");
    let media = source(&scratch, true);

    let outcome = media
        .fetch(
            db,
            SITE,
            &item(author, 3, "2003/05/image.jpg"),
            &format!("http://localhost:{port}/image.jpg"),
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
        "localhost is refused, got {outcome:?}"
    );
    assert!(requests.lock().expect("records").is_empty());
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn literal_private_link_local_and_unspecified_addresses_are_refused() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("literals");
    let media = source(&scratch, true);

    for url in [
        "http://[::1]:9/image.jpg",
        "http://10.0.0.1:9/image.jpg",
        "http://172.16.4.2/image.jpg",
        "http://192.168.1.10/image.jpg",
        "http://169.254.169.254/latest/meta-data/",
        "http://0.0.0.0/image.jpg",
        "http://[fe80::1]/image.jpg",
        "http://[fd00::1]/image.jpg",
        "http://[::ffff:127.0.0.1]:9/image.jpg",
    ] {
        let outcome = media
            .fetch(db, SITE, &item(author, 4, "2003/05/image.jpg"), url)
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
            "{url} is refused, got {outcome:?}"
        );
    }
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_path_that_leaves_the_uploads_is_refused_before_any_request() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("unsafe");
    let (base, requests) = serve();
    let media = source(&scratch, true);

    for attached in [
        "../../evil.jpg",
        "2003/../x.jpg",
        "/etc/x.jpg",
        "2003\\x.jpg",
    ] {
        let outcome = media
            .fetch(
                db,
                SITE,
                &item(author, 10, attached),
                &format!("{base}/image.jpg"),
            )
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
async fn a_url_that_is_not_http_is_refused_before_any_request() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("scheme");
    let media = source(&scratch, true);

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
    assert_eq!(attachment_rows(db).await, 0);
}

#[test]
fn the_blocked_ranges_are_refused_and_public_addresses_are_not() {
    let blocked = [
        "127.0.0.1",
        "127.255.0.9",
        "10.1.2.3",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.0.1",
        "169.254.169.254",
        "0.0.0.0",
        "100.64.0.1",
        "100.127.255.255",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fe80::1",
        "febf::1",
        "fec0::1",
        "fc00::1",
        "fd12:3456::1",
        "ff02::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "64:ff9b::808:808",
    ];
    for text in blocked {
        let ip: IpAddr = text.parse().expect("an address");
        assert!(blocked_address(ip), "{text} is blocked");
    }
    let allowed = [
        "8.8.8.8",
        "93.184.216.34",
        "172.15.0.1",
        "172.32.0.1",
        "100.63.255.255",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
    ];
    for text in allowed {
        let ip: IpAddr = text.parse().expect("an address");
        assert!(!blocked_address(ip), "{text} is allowed");
    }
}
