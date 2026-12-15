//! The import ledger (plan section 6): which WordPress item became which local row, on each run.

use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, LedgerError, SourceKind, site_key};
use mission_control_testing::{create_users_table, database};
use orbit_orm::Error;

const SITE: &str = "https://blog.example.com";

/// A database with the core migrations applied, so `wp2mc_import_map` exists.
async fn ready() -> mission_control_testing::TestDatabase {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator()
        .expect("the core migrations are valid")
        .run(test.db())
        .await
        .expect("the core migrations run");
    test
}

#[tokio::test]
async fn an_inserted_mapping_is_found_with_its_local_id() {
    let test = ready().await;
    let db = test.db();

    ledger::record(db, SourceKind::Post, SITE, 42, 7)
        .await
        .unwrap();

    assert_eq!(
        ledger::find(db, SourceKind::Post, SITE, 42).await.unwrap(),
        Some(7)
    );
}

#[tokio::test]
async fn find_misses_another_kind_another_site_and_another_id() {
    let test = ready().await;
    let db = test.db();
    ledger::record(db, SourceKind::Post, SITE, 42, 7)
        .await
        .unwrap();

    assert_eq!(
        ledger::find(db, SourceKind::Term, SITE, 42).await.unwrap(),
        None
    );
    assert_eq!(
        ledger::find(db, SourceKind::Post, "https://other.example.com", 42)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        ledger::find(db, SourceKind::Post, SITE, 43).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn one_source_id_maps_separately_for_each_kind() {
    let test = ready().await;
    let db = test.db();

    ledger::record(db, SourceKind::Term, SITE, 5, 100)
        .await
        .unwrap();
    ledger::record(db, SourceKind::Post, SITE, 5, 200)
        .await
        .unwrap();

    assert_eq!(
        ledger::find(db, SourceKind::Term, SITE, 5).await.unwrap(),
        Some(100)
    );
    assert_eq!(
        ledger::find(db, SourceKind::Post, SITE, 5).await.unwrap(),
        Some(200)
    );
}

#[tokio::test]
async fn a_second_mapping_for_the_same_source_is_refused_and_the_first_stays() {
    let test = ready().await;
    let db = test.db();
    ledger::record(db, SourceKind::User, SITE, 3, 11)
        .await
        .unwrap();

    let err = ledger::record(db, SourceKind::User, SITE, 3, 12)
        .await
        .expect_err("the unique key refuses a second row");

    assert!(
        matches!(err, LedgerError::Database(Error::UniqueViolation { .. })),
        "{err:?}"
    );
    assert_eq!(
        ledger::find(db, SourceKind::User, SITE, 3).await.unwrap(),
        Some(11)
    );
}

#[tokio::test]
async fn a_trailing_slash_on_the_site_is_the_same_site() {
    let test = ready().await;
    let db = test.db();
    ledger::record(
        db,
        SourceKind::Attachment,
        "https://blog.example.com/",
        9,
        4,
    )
    .await
    .unwrap();

    assert_eq!(
        ledger::find(db, SourceKind::Attachment, SITE, 9)
            .await
            .unwrap(),
        Some(4)
    );
}

#[tokio::test]
async fn a_site_longer_than_the_column_is_refused_before_it_is_written() {
    let test = ready().await;
    let db = test.db();
    let long = format!("https://{}.example.com", "a".repeat(250));

    let err = ledger::record(db, SourceKind::Post, &long, 1, 1)
        .await
        .expect_err("a 270-character site does not fit");

    assert!(
        matches!(err, LedgerError::SiteTooLong { max: 255 }),
        "{err:?}"
    );
}

#[test]
fn the_kinds_are_stored_under_their_names() {
    assert_eq!(SourceKind::Term.as_str(), "term");
    assert_eq!(SourceKind::User.as_str(), "user");
    assert_eq!(SourceKind::Post.as_str(), "post");
    assert_eq!(SourceKind::Attachment.as_str(), "attachment");
}

#[test]
fn the_site_key_drops_one_trailing_slash_and_surrounding_space() {
    assert_eq!(
        site_key("https://blog.example.com/"),
        "https://blog.example.com"
    );
    assert_eq!(
        site_key("  https://blog.example.com  "),
        "https://blog.example.com"
    );
    assert_eq!(
        site_key("https://blog.example.com/blog/"),
        "https://blog.example.com/blog"
    );
}

#[tokio::test]
async fn relink_points_an_existing_mapping_at_a_new_local_row() {
    let test = ready().await;
    let db = test.db();
    ledger::record(db, SourceKind::Term, SITE, 8, 40)
        .await
        .unwrap();

    ledger::relink(db, SourceKind::Term, SITE, 8, 91)
        .await
        .unwrap();

    assert_eq!(
        ledger::find(db, SourceKind::Term, SITE, 8).await.unwrap(),
        Some(91)
    );
}
