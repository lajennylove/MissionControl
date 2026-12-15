//! Media, local source (plan section 4, W7a): an attachment's file is copied from a local
//! `wp-content/uploads` folder into Mission Control's uploads, at its `YYYY/MM` path, with its
//! sizes. A file that is missing, refused or unsafe writes no row.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mission_control_core::content::get_post_meta;
use mission_control_core::media::{
    ImageSizes, LocalStorage, Storage, delete_attachment, get_attachment,
};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::media::{
    AttachmentItem, LocalMedia, MediaOutcome, MediaSkip, import_attachment,
};
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, Value, raw};

const SITE: &str = "https://blog.example.com";
const LIMIT: u64 = 10 * 1024 * 1024;
/// A 400 by 300 JPEG, 6.7 KB, from `tests/fixtures/media/`.
const JPEG: &[u8] = include_bytes!("fixtures/media/image.jpg");

/// A scratch folder for one test: `source/` is the WordPress copy, `store/` is Mission Control's
/// uploads. Removed when the test ends, even when it fails.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mc-w7a-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("source")).expect("the scratch folder is made");
        fs::create_dir_all(root.join("store")).expect("the scratch folder is made");
        Self { root }
    }

    fn source(&self) -> PathBuf {
        self.root.join("source")
    }

    fn store(&self) -> PathBuf {
        self.root.join("store")
    }

    fn put_source(&self, relative: &str, bytes: &[u8]) {
        write(&self.source().join(relative), bytes);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().expect("a file has a folder")).expect("a folder is made");
    fs::write(path, bytes).expect("the file is written");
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

/// The media importer over `scratch`, with the storage and sizes the test also holds.
fn media(scratch: &Scratch, storage: &Arc<dyn Storage>, max_bytes: u64) -> LocalMedia {
    LocalMedia::new(
        scratch.source(),
        Arc::clone(storage),
        Arc::new(ImageSizes::new()),
        max_bytes,
    )
}

fn storage_over(scratch: &Scratch) -> Arc<dyn Storage> {
    Arc::new(LocalStorage::new(scratch.store()))
}

/// An attachment item from WordPress with `_wp_attached_file` = `attached_file`.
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
async fn a_jpeg_is_copied_to_its_yyyy_mm_path_and_gets_its_sizes() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("jpeg");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 1, "2003/05/image.jpg"),
    )
    .await
    .expect("the import runs");

    let MediaOutcome::Imported {
        local_id,
        path,
        sizes,
        relinked,
    } = outcome
    else {
        panic!("a JPEG is imported, got {outcome:?}");
    };
    assert_eq!(path, "2003/05/image.jpg");
    assert_eq!(
        sizes, 2,
        "thumbnail and medium are made for a 400 by 300 image"
    );
    assert!(!relinked);

    let stored = fs::read(scratch.store().join("2003/05/image.jpg")).expect("the copy exists");
    assert_eq!(stored, JPEG, "the bytes are copied unchanged");
    assert!(scratch.store().join("2003/05/image-150x150.jpg").is_file());
    assert!(scratch.store().join("2003/05/image-300x225.jpg").is_file());

    let attachment = get_attachment(db, local_id)
        .await
        .expect("the attachment reads")
        .expect("the attachment exists");
    assert_eq!(attachment.file, "2003/05/image.jpg");
    assert_eq!(attachment.mime_type, "image/jpeg");
    assert_eq!(attachment.title, "Harbour");
    assert_eq!(attachment.caption, "Boats at dawn");
    assert_eq!(attachment.alt, "The harbour");
    let metadata = attachment.metadata.expect("an image has metadata");
    assert_eq!((metadata.width, metadata.height), (400, 300));
    assert_eq!(metadata.sizes.len(), 2);

    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 1)
            .await
            .expect("the ledger reads"),
        Some(local_id)
    );
}

#[tokio::test]
async fn a_file_without_year_and_month_takes_the_folder_of_its_own_date() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("date");
    scratch.put_source("image.jpg", JPEG);
    let storage = storage_over(&scratch);

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 2, "image.jpg"),
    )
    .await
    .expect("the import runs");

    let MediaOutcome::Imported { path, .. } = outcome else {
        panic!("the file is imported, got {outcome:?}");
    };
    assert_eq!(
        path, "2003/05/image.jpg",
        "the item's date gives the folder"
    );
    assert!(scratch.store().join("2003/05/image.jpg").is_file());
}

#[tokio::test]
async fn a_missing_file_is_reported_and_makes_no_row() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("missing");
    let storage = storage_over(&scratch);

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 3, "2003/05/gone.jpg"),
    )
    .await
    .expect("the import runs");

    assert_eq!(
        outcome,
        MediaOutcome::Skipped {
            path: "2003/05/gone.jpg".to_string(),
            reason: MediaSkip::Missing,
        }
    );
    assert_eq!(attachment_rows(db).await, 0, "no attachment row is written");
    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 3)
            .await
            .expect("the ledger reads"),
        None
    );
    assert!(!scratch.store().join("2003").exists(), "no file is written");
}

#[tokio::test]
async fn a_file_that_is_not_the_type_it_claims_is_refused_and_makes_no_row() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("refused");
    scratch.put_source("2003/05/notes.jpg", b"this is plain text, not a picture");
    let storage = storage_over(&scratch);

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 4, "2003/05/notes.jpg"),
    )
    .await
    .expect("the import runs");

    assert!(
        matches!(
            outcome,
            MediaOutcome::Skipped {
                reason: MediaSkip::Refused(_),
                ..
            }
        ),
        "the bytes do not match the extension, got {outcome:?}"
    );
    assert_eq!(attachment_rows(db).await, 0);
    assert!(!scratch.store().join("2003/05/notes.jpg").exists());
}

#[tokio::test]
async fn a_file_over_the_upload_limit_is_refused_before_it_is_copied() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("limit");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, 1024),
        &item(author, 5, "2003/05/image.jpg"),
    )
    .await
    .expect("the import runs");

    assert!(matches!(
        outcome,
        MediaOutcome::Skipped {
            reason: MediaSkip::Refused(_),
            ..
        }
    ));
    assert_eq!(attachment_rows(db).await, 0);
    assert!(!scratch.store().join("2003").exists());
}

#[tokio::test]
async fn a_path_that_leaves_the_uploads_folder_is_refused() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("escape");
    write(&scratch.root.join("secret.jpg"), JPEG);
    let storage = storage_over(&scratch);

    for attached in ["../secret.jpg", "/etc/passwd", "2003/../../secret.jpg"] {
        let outcome = import_attachment(
            db,
            SITE,
            &media(&scratch, &storage, LIMIT),
            &item(author, 6, attached),
        )
        .await
        .expect("the import runs");
        assert!(
            matches!(
                outcome,
                MediaOutcome::Skipped {
                    reason: MediaSkip::UnsafePath,
                    ..
                }
            ),
            "{attached:?} is refused, got {outcome:?}"
        );
    }
    assert_eq!(attachment_rows(db).await, 0);
}

#[tokio::test]
async fn a_name_already_in_the_folder_takes_the_next_number() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("clash");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);
    storage
        .put("2003/05/image.jpg", b"an earlier file")
        .expect("the earlier file is written");

    let outcome = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 7, "2003/05/image.jpg"),
    )
    .await
    .expect("the import runs");

    let MediaOutcome::Imported { path, .. } = outcome else {
        panic!("the file is imported, got {outcome:?}");
    };
    assert_eq!(path, "2003/05/image-1.jpg");
    assert_eq!(
        fs::read(scratch.store().join("2003/05/image.jpg")).expect("the earlier file exists"),
        b"an earlier file",
        "an existing file is never replaced"
    );
}

#[tokio::test]
async fn a_second_run_imports_nothing() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("rerun");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);
    let media = media(&scratch, &storage, LIMIT);
    let attached = item(author, 8, "2003/05/image.jpg");

    let first = import_attachment(db, SITE, &media, &attached)
        .await
        .expect("the first run imports");
    let MediaOutcome::Imported { local_id, .. } = first else {
        panic!("the first run imports, got {first:?}");
    };

    let second = import_attachment(db, SITE, &media, &attached)
        .await
        .expect("the second run runs");
    assert_eq!(second, MediaOutcome::AlreadyImported { local_id });
    assert_eq!(attachment_rows(db).await, 1);
    assert!(!scratch.store().join("2003/05/image-1.jpg").exists());
}

#[tokio::test]
async fn an_attachment_deleted_since_the_last_run_is_imported_again() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("relink");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);
    let media = media(&scratch, &storage, LIMIT);
    let attached = item(author, 9, "2003/05/image.jpg");

    let MediaOutcome::Imported { local_id, .. } = import_attachment(db, SITE, &media, &attached)
        .await
        .expect("the first run imports")
    else {
        panic!("the first run imports");
    };
    assert!(
        delete_attachment(db, &storage, local_id)
            .await
            .expect("the attachment is deleted")
    );

    let again = import_attachment(db, SITE, &media, &attached)
        .await
        .expect("the run imports again");
    let MediaOutcome::Imported {
        local_id: new_id,
        relinked,
        ..
    } = again
    else {
        panic!("the deleted attachment is imported again, got {again:?}");
    };
    assert!(relinked, "the report says the row was imported again");
    assert_ne!(new_id, local_id);
    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 9)
            .await
            .expect("the ledger reads"),
        Some(new_id),
        "the ledger now points at the new row"
    );
    assert_eq!(attachment_rows(db).await, 1);
}

#[tokio::test]
async fn the_post_meta_of_the_file_is_set_as_wordpress_sets_it() {
    let (test, author) = ready().await;
    let db = test.db();
    let scratch = Scratch::new("meta");
    scratch.put_source("2003/05/image.jpg", JPEG);
    let storage = storage_over(&scratch);

    let MediaOutcome::Imported { local_id, .. } = import_attachment(
        db,
        SITE,
        &media(&scratch, &storage, LIMIT),
        &item(author, 10, "2003/05/image.jpg"),
    )
    .await
    .expect("the import runs") else {
        panic!("the file is imported");
    };

    let attached = get_post_meta(db, local_id, "_wp_attached_file")
        .await
        .expect("the meta reads");
    assert_eq!(attached, Some(serde_json::json!("2003/05/image.jpg")));
}
