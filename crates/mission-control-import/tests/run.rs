//! Run and report (plan section 6, W9): the passes run in order (terms, users, posts, media), a
//! second run adds nothing, `--dry-run` writes nothing, a bad attachment does not stop the run, and
//! the report lists every skip with its reason.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mission_control_core::media::{ImageSizes, LocalStorage, Storage};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::tx;
use mission_control_import::wp2mc::media::LocalMedia;
use mission_control_import::wp2mc::report::{Report, to_json};
use mission_control_import::wp2mc::run::{RunOptions, run};
use mission_control_import::wxr::{Author, Category, Item, ItemTerm, Meta, Tag, Term, Wxr};
use mission_control_testing::{create_users_table, database};
use orbit_orm::{Database, Value, raw};
use serde_json::Value as Json;

/// A 400 by 300 JPEG, from `tests/fixtures/media/`.
const JPEG: &[u8] = include_bytes!("fixtures/media/image.jpg");
const LIMIT: u64 = 10 * 1024 * 1024;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A value no other test in this process or database uses: site, slugs and logins are made from it,
/// because the terms, posts and users of a shared database outlive one test.
fn unique(label: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{label}{}x{n}", std::process::id())
}

/// A scratch folder: `source/` is the WordPress uploads, `store/` is Mission Control's uploads.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mc-w9-{}", unique(label)));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("source/2003/05")).expect("the source folder is made");
        fs::create_dir_all(root.join("store")).expect("the store folder is made");
        fs::write(root.join("source/2003/05/image.jpg"), JPEG).expect("the image is written");
        Self { root }
    }

    fn source(&self) -> PathBuf {
        self.root.join("source")
    }

    fn store(&self) -> PathBuf {
        self.root.join("store")
    }

    fn store_files(&self) -> usize {
        fn count(path: &std::path::Path) -> usize {
            let Ok(entries) = fs::read_dir(path) else {
                return 0;
            };
            entries
                .flatten()
                .map(|e| {
                    if e.path().is_dir() {
                        count(&e.path())
                    } else {
                        1
                    }
                })
                .sum()
        }
        count(&self.store())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A database with the core migrations, the users table, and the importing admin.
async fn ready() -> (mission_control_testing::TestDatabase, i64) {
    let test = database().await;
    let db = test.db();
    create_users_table(db).await;
    migrator()
        .expect("the core migrations are valid")
        .run(db)
        .await
        .expect("the core migrations run");
    let admin = unique("admin");
    insert_user(db, &admin).await;
    let id = user_id(db, &admin).await;
    (test, id)
}

async fn insert_user(db: &Database, login: &str) {
    let email = format!("{login}@example.test");
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[login.into(), email.as_str().into(), "hash".into()],
    )
    .await
    .expect("the user is inserted");
}

async fn user_id(db: &Database, login: &str) -> i64 {
    let row: Option<(i64,)> =
        raw::fetch_optional(db, "SELECT id FROM users WHERE name = ?", &[login.into()])
            .await
            .expect("the user is read");
    row.expect("the user exists").0
}

async fn count(db: &Database, sql: &str, params: &[Value]) -> i64 {
    raw::fetch_scalar(db, sql, params)
        .await
        .expect("the count is read")
}

/// The local ID of the post titled `title`.
async fn stored_post(db: &Database, title: &str) -> i64 {
    raw::fetch_scalar(
        db,
        "SELECT id FROM posts WHERE title = ? AND post_type = 'post'",
        &[Value::from(title)],
    )
    .await
    .expect("the post is read")
}

/// Row counts of every table the run writes: nothing may change on a dry run.
async fn snapshot(db: &Database) -> Vec<i64> {
    vec![
        count(db, "SELECT COUNT(*) FROM users", &[]).await,
        count(db, "SELECT COUNT(*) FROM terms", &[]).await,
        count(db, "SELECT COUNT(*) FROM posts", &[]).await,
        count(db, "SELECT COUNT(*) FROM post_meta", &[]).await,
        count(db, "SELECT COUNT(*) FROM wp2mc_import_map", &[]).await,
    ]
}

/// A WXR file for `site`: two authors' worth of data reduced to one author, `ann`, plus the items
/// the run must handle and the items it must skip.
fn wxr(ann: &str, slug: &str) -> Wxr {
    let meta = |key: &str, value: &str| Meta {
        key: key.into(),
        value: value.into(),
    };
    Wxr {
        authors: vec![Author {
            author_id: 1,
            login: ann.into(),
            email: format!("{ann}@example.test"),
            display_name: "Ann".into(),
            first_name: "Ann".into(),
            last_name: "Lee".into(),
        }],
        categories: vec![
            Category {
                term_id: 10,
                nicename: format!("{slug}-news"),
                parent: String::new(),
                name: "News".into(),
                description: String::new(),
                meta: vec![],
            },
            Category {
                term_id: 11,
                nicename: format!("{slug}-local"),
                parent: format!("{slug}-news"),
                name: "Local".into(),
                description: String::new(),
                meta: vec![],
            },
        ],
        tags: vec![Tag {
            term_id: 20,
            slug: format!("{slug}-tag"),
            name: "Tag".into(),
            description: String::new(),
            meta: vec![],
        }],
        terms: vec![
            Term {
                term_id: 30,
                taxonomy: format!("{slug}-genre"),
                slug: format!("{slug}-jazz"),
                parent: String::new(),
                name: "Jazz".into(),
                description: String::new(),
                meta: vec![],
            },
            Term {
                term_id: 31,
                taxonomy: "nav_menu".into(),
                slug: format!("{slug}-main"),
                parent: String::new(),
                name: "Main".into(),
                description: String::new(),
                meta: vec![],
            },
        ],
        items: vec![
            Item {
                post_id: 100,
                title: "Hello".into(),
                status: "publish".into(),
                post_type: "post".into(),
                post_name: format!("{slug}-hello"),
                post_date_gmt: "2026-05-01 10:00:00".into(),
                post_modified_gmt: "2026-05-02 11:00:00".into(),
                creator: ann.into(),
                is_sticky: true,
                comment_count: 2,
                terms: vec![ItemTerm {
                    domain: "category".into(),
                    nicename: format!("{slug}-news"),
                    name: "News".into(),
                }],
                meta: vec![
                    meta("_edit_last", "1"),
                    meta("rating", "5"),
                    meta("_thumbnail_id", "200"),
                ],
                ..Item::default()
            },
            Item {
                post_id: 101,
                title: "About".into(),
                status: "publish".into(),
                post_type: "page".into(),
                post_name: format!("{slug}-about"),
                post_date_gmt: "2026-05-01 10:00:00".into(),
                post_modified_gmt: "2026-05-01 10:00:00".into(),
                creator: ann.into(),
                ..Item::default()
            },
            Item {
                post_id: 102,
                title: "A product".into(),
                status: "publish".into(),
                post_type: "product".into(),
                creator: ann.into(),
                ..Item::default()
            },
            Item {
                post_id: 103,
                title: "Draft in progress".into(),
                status: "auto-draft".into(),
                post_type: "post".into(),
                creator: ann.into(),
                ..Item::default()
            },
            attachment(200, "Harbour", "2003/05/image.jpg", ann),
            attachment(201, "Escape", "../../etc/passwd", ann),
            attachment(202, "Gone", "2003/05/missing.jpg", ann),
        ],
        ..Wxr::default()
    }
}

fn attachment(id: i64, title: &str, attached: &str, creator: &str) -> Item {
    Item {
        post_id: id,
        title: title.into(),
        status: "inherit".into(),
        post_type: "attachment".into(),
        post_date: "2003-05-06 10:00:00".into(),
        creator: creator.into(),
        meta: vec![Meta {
            key: "_wp_attached_file".into(),
            value: attached.into(),
        }],
        ..Item::default()
    }
}

fn media(scratch: &Scratch, storage: &Arc<dyn Storage>) -> LocalMedia {
    LocalMedia::new(
        scratch.source(),
        Arc::clone(storage),
        Arc::new(ImageSizes::new()),
        LIMIT,
    )
}

fn storage(scratch: &Scratch) -> Arc<dyn Storage> {
    Arc::new(LocalStorage::new(scratch.store()))
}

fn options<'a>(
    site: &'a str,
    admin: i64,
    dry_run: bool,
    media: Option<&'a LocalMedia>,
) -> RunOptions<'a> {
    RunOptions {
        site,
        admin,
        dry_run,
        media,
        fetch: None,
        rewrite_urls: false,
    }
}

fn pass<'a>(
    report: &'a Report,
    name: &str,
) -> &'a mission_control_import::wp2mc::report::PassReport {
    report
        .passes
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("the report has a {name} pass"))
}

#[tokio::test]
async fn the_passes_run_in_order_and_the_report_counts_each() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("order");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(
        db,
        &wxr(&ann, &slug),
        &options(&site, admin, false, Some(&media)),
    )
    .await
    .expect("the run completes");

    let names: Vec<&str> = report.passes.iter().map(|p| p.name).collect();
    assert_eq!(names, ["terms", "users", "media", "posts"]);
    assert!(!report.dry_run);

    // The featured image of post 100 is the local attachment, because media ran before posts.
    let post = stored_post(db, "Hello").await;
    let attachment = ledger::find(db, SourceKind::Attachment, &site, 200)
        .await
        .expect("the ledger is read")
        .expect("the attachment is mapped");
    assert_eq!(
        mission_control_core::content::get_post_meta(db, post, "_thumbnail_id")
            .await
            .expect("the meta is read"),
        Some(serde_json::json!(attachment))
    );

    // Categories (2) and the tag and the custom term; the menu term is skipped.
    assert_eq!(pass(&report, "terms").imported, 4);
    assert_eq!(pass(&report, "users").imported, 1);
    assert_eq!(pass(&report, "posts").imported, 2);
    assert_eq!(pass(&report, "media").imported, 1);

    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM posts WHERE post_type = 'post'",
            &[]
        )
        .await,
        1
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM posts WHERE post_type = 'page'",
            &[]
        )
        .await,
        1
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM posts WHERE post_type = 'attachment'",
            &[]
        )
        .await,
        1
    );
    assert!(scratch.store_files() > 0, "the good file is copied");
}

#[tokio::test]
async fn every_skip_is_listed_with_its_reason() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("skips");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(
        db,
        &wxr(&ann, &slug),
        &options(&site, admin, false, Some(&media)),
    )
    .await
    .expect("the run completes");

    let posts = pass(&report, "posts");
    let product = posts
        .skipped
        .iter()
        .find(|e| e.source_id == 102)
        .expect("the unknown type is listed");
    assert!(product.reason.contains("product"), "{}", product.reason);
    assert!(
        posts.skipped.iter().any(|e| e.source_id == 103),
        "auto-draft is listed"
    );
    assert_eq!(posts.dropped.get("comments"), Some(&2));
    assert_eq!(posts.dropped.get("sticky"), Some(&1));

    let terms = pass(&report, "terms");
    assert!(
        terms
            .skipped
            .iter()
            .any(|e| e.source_id == 31 && !e.reason.is_empty()),
        "the menu term is listed with a reason"
    );

    let media_pass = pass(&report, "media");
    let unsafe_path = media_pass
        .skipped
        .iter()
        .find(|e| e.source_id == 201)
        .expect("the unsafe path is listed");
    assert!(!unsafe_path.reason.is_empty());
    let missing = media_pass
        .skipped
        .iter()
        .find(|e| e.source_id == 202)
        .expect("the missing file is listed");
    assert!(missing.reason.contains("missing.jpg"), "{}", missing.reason);
    assert_eq!(media_pass.skipped.len(), 2);
}

#[tokio::test]
async fn one_bad_attachment_does_not_stop_the_run() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("bad");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(
        db,
        &wxr(&ann, &slug),
        &options(&site, admin, false, Some(&media)),
    )
    .await
    .expect("the run completes");

    assert_eq!(pass(&report, "media").imported, 1);
    assert_eq!(pass(&report, "posts").imported, 2);
    let local = ledger::find(db, SourceKind::Attachment, &site, 200)
        .await
        .expect("the ledger is read");
    assert!(local.is_some(), "the good attachment is mapped");
}

#[tokio::test]
async fn dry_run_writes_nothing_and_counts_what_a_run_would_do() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("dry");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));
    let file = wxr(&ann, &slug);

    let before = snapshot(db).await;
    let report = run(db, &file, &options(&site, admin, true, Some(&media)))
        .await
        .expect("the dry run completes");

    assert_eq!(snapshot(db).await, before, "no row is written");
    assert_eq!(scratch.store_files(), 0, "no file is written");
    assert!(report.dry_run);
    assert_eq!(pass(&report, "terms").imported, 4);
    assert_eq!(pass(&report, "users").imported, 1);
    assert_eq!(pass(&report, "posts").imported, 2);
    assert_eq!(pass(&report, "media").imported, 1);
    assert!(
        pass(&report, "posts")
            .skipped
            .iter()
            .any(|e| e.source_id == 102)
    );
    assert!(
        pass(&report, "media")
            .skipped
            .iter()
            .any(|e| e.source_id == 202)
    );
}

#[tokio::test]
async fn a_second_run_adds_nothing() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("again");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));
    let file = wxr(&ann, &slug);

    run(db, &file, &options(&site, admin, false, Some(&media)))
        .await
        .expect("the first run completes");
    let before = snapshot(db).await;
    let report = run(db, &file, &options(&site, admin, false, Some(&media)))
        .await
        .expect("the second run completes");

    assert_eq!(snapshot(db).await, before);
    assert_eq!(pass(&report, "terms").imported, 0);
    assert_eq!(pass(&report, "terms").already_imported, 4);
    assert_eq!(pass(&report, "users").imported, 0);
    assert_eq!(pass(&report, "users").already_imported, 1);
    assert_eq!(pass(&report, "posts").imported, 0);
    assert_eq!(pass(&report, "posts").already_imported, 2);
    assert_eq!(pass(&report, "media").imported, 0);
    assert_eq!(pass(&report, "media").already_imported, 1);
}

#[tokio::test]
async fn without_an_uploads_folder_every_attachment_is_listed() {
    let (test, admin) = ready().await;
    let db = test.db();
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(db, &wxr(&ann, &slug), &options(&site, admin, false, None))
        .await
        .expect("the run completes");

    let media_pass = pass(&report, "media");
    assert_eq!(media_pass.imported, 0);
    assert_eq!(media_pass.skipped.len(), 3);
    assert!(
        media_pass
            .skipped
            .iter()
            .all(|e| e.reason.contains("uploads")),
        "each attachment says why"
    );
}

#[tokio::test]
async fn the_json_report_lists_skips_and_the_new_user_without_a_password() {
    let (test, admin) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("json");
    let storage = storage(&scratch);
    let media = media(&scratch, &storage);
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(
        db,
        &wxr(&ann, &slug),
        &options(&site, admin, false, Some(&media)),
    )
    .await
    .expect("the run completes");
    let json: Json = to_json(&report);

    assert_eq!(json["dry_run"], Json::Bool(false));
    let passes = json["passes"].as_array().expect("passes is an array");
    let names: Vec<&str> = passes.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["terms", "users", "media", "posts"]);

    let posts = passes.iter().find(|p| p["name"] == "posts").unwrap();
    assert!(
        posts["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["source_id"] == 102 && e["reason"].as_str().unwrap().contains("product")),
        "the unknown type is in the JSON"
    );

    let users = passes.iter().find(|p| p["name"] == "users").unwrap();
    assert!(
        users["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["title"] == ann.as_str()
                && e["reason"].as_str().unwrap().contains("password")),
        "the new user is listed as having no password"
    );

    let text = json.to_string();
    assert!(
        !text.contains("$argon2"),
        "no password hash is in the report"
    );
    assert!(
        !text.contains("DATABASE_URL"),
        "no connection string is in the report"
    );
}

/// One ledger row for term `source`, written on the transaction the test holds.
async fn ledger_row(
    tx: &mut orbit_orm::Transaction,
    source: i64,
    local: i64,
    site: &str,
) -> Result<u64, orbit_orm::Error> {
    raw::execute(
        tx,
        "INSERT INTO wp2mc_import_map (source_kind, source_site, source_id, local_id, created_at) \
         VALUES (?, ?, ?, ?, ?)",
        &[
            Value::from("term"),
            Value::from(site),
            Value::Int(source),
            Value::Int(local),
            Value::DateTime(chrono::Utc::now().naive_utc()),
        ],
    )
    .await
}

#[tokio::test]
async fn a_refused_item_is_rolled_back_and_the_transaction_goes_on() {
    let (test, _admin) = ready().await;
    let db = test.db();
    let site = format!("https://{}.example.test", unique("savepoint"));

    db.transaction(async |tx| {
        ledger_row(tx, 1, 100, &site).await?;

        // An item the database refuses: the same ledger key a second time.
        tx::begin_item(tx).await?;
        let refused = ledger_row(tx, 1, 101, &site).await;
        assert!(refused.is_err(), "the duplicate key is refused");
        tx::abandon_item(tx).await?;

        // The next item still works, inside the same transaction.
        tx::begin_item(tx).await?;
        ledger_row(tx, 2, 200, &site).await?;
        tx::finish_item(tx).await?;
        Ok::<(), orbit_orm::Error>(())
    })
    .await
    .expect("the transaction commits");

    let kept: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT local_id FROM wp2mc_import_map WHERE source_site = ? AND source_id = 1",
        &[Value::from(site.as_str())],
    )
    .await
    .expect("the ledger is read");
    assert_eq!(kept, Some((100,)), "the first mapping kept its own row");
    let second = count(
        db,
        "SELECT COUNT(*) FROM wp2mc_import_map WHERE source_site = ? AND source_id = 2",
        &[Value::from(site.as_str())],
    )
    .await;
    assert_eq!(second, 1, "the item after the refused one was kept");
}

#[tokio::test]
async fn the_summary_names_each_pass() {
    let (test, admin) = ready().await;
    let db = test.db();
    let slug = unique("s");
    let ann = unique("ann");
    let site = format!("https://{}.example.test", unique("site"));

    let report = run(db, &wxr(&ann, &slug), &options(&site, admin, false, None))
        .await
        .expect("the run completes");
    let text = report.summary();

    for name in ["terms", "users", "media", "posts"] {
        assert!(text.contains(name), "{name} is in the summary:\n{text}");
    }
}
