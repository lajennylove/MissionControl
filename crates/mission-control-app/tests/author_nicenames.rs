//! Author nicenames are unique, as WordPress makes `user_nicename` unique: the first user whose
//! name makes "ann" keeps it, the next one gets "ann-2", then "ann-3", and so on. The author
//! archive `/author/<nicename>/` reaches each user. Each test runs on a fresh scratch database
//! (`MC_TEST_DATABASE_URL` names the server, or a temporary SQLite file when it is unset).

use mission_control_core::content::PermalinkStructure;
use mission_control_core::front::{Archive, Query, Resolved, resolve};
use mission_control_core::migrations::migrator;
use mission_control_core::users::nicename::{nicenames, sync_nicenames, user_by_nicename};
use mission_control_testing::{create_users_table, scratch_database, unique_email};
use orbit_orm::{Database, raw};

/// Connects to a fresh database with the users table and the core migrations applied.
async fn fresh(label: &str) -> (mission_control_testing::ScratchDatabase, Database) {
    let scratch = scratch_database(label).await;
    let db = Database::connect(scratch.url())
        .await
        .expect("connects to the scratch database");
    create_users_table(&db).await;
    migrator()
        .unwrap()
        .run(&db)
        .await
        .expect("runs the core migrations");
    (scratch, db)
}

/// Inserts a user named `name` and returns its id.
async fn user(db: &Database, name: &str, tag: &str) -> i64 {
    let email = unique_email(tag);
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[name.into(), email.clone().into(), "hash".into()],
    )
    .await
    .expect("inserts the user");
    raw::fetch_scalar(db, "SELECT id FROM users WHERE email = ?", &[email.into()])
        .await
        .expect("reads the id")
}

async fn author_archive(db: &Database, path: &str) -> Resolved {
    resolve(
        db,
        path,
        &Query::parse(""),
        &PermalinkStructure::post_name(),
    )
    .await
    .unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[rocket::async_test]
async fn two_users_named_ann_get_ann_and_ann_2() {
    let (_scratch, db) = fresh("nicename_two").await;
    let first = user(&db, "Ann", "first").await;
    let second = user(&db, "Ann", "second").await;
    sync_nicenames(&db).await.unwrap();

    let names = nicenames(&db).await.unwrap();
    assert_eq!(names.get(&first).map(String::as_str), Some("ann"));
    assert_eq!(names.get(&second).map(String::as_str), Some("ann-2"));
    assert_eq!(
        author_archive(&db, "/author/ann-2/").await,
        Resolved::Archive {
            archive: Archive::Author(second),
            paged: 1
        }
    );
    assert_eq!(
        author_archive(&db, "/author/ann/").await,
        Resolved::Archive {
            archive: Archive::Author(first),
            paged: 1
        }
    );
    assert_eq!(user_by_nicename(&db, "ann-2").await.unwrap(), Some(second));
}

#[rocket::async_test]
async fn a_third_user_named_ann_gets_ann_3() {
    let (_scratch, db) = fresh("nicename_three").await;
    let _first = user(&db, "Ann", "a").await;
    let _second = user(&db, "Ann", "b").await;
    let third = user(&db, "Ann", "c").await;
    let names = nicenames(&db).await.unwrap();
    assert_eq!(names.get(&third).map(String::as_str), Some("ann-3"));
}

#[rocket::async_test]
async fn the_migration_fixes_existing_duplicates_and_the_lower_id_keeps_the_plain_name() {
    // The duplicates exist before the core migrations run, as on a site that already has them.
    let scratch = scratch_database("nicename_migration").await;
    let db = Database::connect(scratch.url()).await.unwrap();
    create_users_table(&db).await;
    let older = user(&db, "Ann", "older").await;
    let newer = user(&db, "Ann <b>", "newer").await;
    migrator().unwrap().run(&db).await.unwrap();
    sync_nicenames(&db).await.unwrap();

    let names = nicenames(&db).await.unwrap();
    assert_eq!(names.get(&older).map(String::as_str), Some("ann"));
    assert_eq!(names.get(&newer).map(String::as_str), Some("ann-2"));
    assert_eq!(
        author_archive(&db, "/author/ann-2/").await,
        Resolved::Archive {
            archive: Archive::Author(newer),
            paged: 1
        }
    );
}

#[rocket::async_test]
async fn a_renamed_user_gets_the_nicename_of_the_new_name() {
    let (_scratch, db) = fresh("nicename_rename").await;
    let ann = user(&db, "Ann", "rename").await;
    sync_nicenames(&db).await.unwrap();
    raw::execute(
        &db,
        "UPDATE users SET name = ? WHERE id = ?",
        &["Bea".into(), ann.into()],
    )
    .await
    .unwrap();
    sync_nicenames(&db).await.unwrap();
    assert_eq!(
        nicenames(&db).await.unwrap().get(&ann).map(String::as_str),
        Some("bea")
    );
    assert_eq!(user_by_nicename(&db, "ann").await.unwrap(), None);
}
