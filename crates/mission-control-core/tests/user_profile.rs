//! The profile layer over Ignite's users (Task 8.1): each user has one `user_profiles` row,
//! written in the transaction that creates the user (Ignite's `on_user_created`) and removed in
//! the one that deletes it (`on_user_deleted`), as WordPress's `wp_insert_user` writes the
//! `wp_users` row with its `user_nicename` and `wp_delete_user` removes the user's meta.
//!
//! The callbacks are run here the way Ignite's `users::create_user` and `users::delete_user` run
//! them: in one transaction with the insert or the delete of the `users` row. The panel's and
//! the CLI's paths are tested in `mission-control-app/tests/user_profile_lifecycle.rs`.
//!
//! Each test has a scratch database of its own, so the nicenames of other suites' users do not
//! take the names these tests expect.

use chrono::NaiveDate;
use mission_control_core::content::{get_user_meta, set_user_meta};
use mission_control_core::migrations::migrator;
use mission_control_core::users::nicename::{nicenames, sync_nicenames};
use mission_control_core::users::profile::{Profile, UserProfile, create_profile, delete_profile};
use mission_control_testing::{
    ScratchDatabase, create_users_table, scratch_database, unique_email,
};
use orbit_orm::{Database, Error, Transaction, raw};
use serde_json::json;

/// A fresh database with the stand-in users table and the core migrations.
async fn fresh(label: &str) -> (ScratchDatabase, Database) {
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

/// Inserts a users row in `tx`, as Ignite's `create_user_with_hash` does, and returns its id.
async fn insert_user(tx: &mut Transaction, login: &str) -> Result<i64, Error> {
    let email = unique_email(login);
    raw::execute(
        &mut *tx,
        "INSERT INTO users (name, email, password_hash, created_at) VALUES (?, ?, ?, ?)",
        &[
            login.into(),
            email.clone().into(),
            "hash".into(),
            NaiveDate::from_ymd_opt(2026, 12, 7)
                .unwrap()
                .and_hms_opt(9, 30, 0)
                .unwrap()
                .into(),
        ],
    )
    .await?;
    raw::fetch_scalar(
        &mut *tx,
        "SELECT id FROM users WHERE email = ?",
        &[email.into()],
    )
    .await
}

/// Creates a user as Ignite's `create_user` does: the row, then the created callback, in one
/// transaction.
async fn create_user(db: &Database, login: &str) -> i64 {
    db.transaction(async |tx| {
        let id = insert_user(tx, login).await?;
        create_profile(id, tx).await?;
        Ok::<_, Error>(id)
    })
    .await
    .expect("creates the user")
}

/// Deletes a user as Ignite's `delete_user` does: the row, then the deleted callback, in one
/// transaction.
async fn delete_user(db: &Database, id: i64) {
    db.transaction(async |tx| {
        raw::execute(&mut *tx, "DELETE FROM users WHERE id = ?", &[id.into()]).await?;
        delete_profile(id, tx).await
    })
    .await
    .map_err(|e: Error| e)
    .expect("deletes the user");
}

async fn profile_rows(db: &Database, id: i64) -> i64 {
    raw::fetch_scalar(
        db,
        "SELECT COUNT(*) FROM user_profiles WHERE user_id = ?",
        &[id.into()],
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn creating_a_user_creates_its_profile_with_a_nicename_from_the_login() {
    let (_scratch, db) = fresh("profile_create").await;
    let id = create_user(&db, "Ann Lee").await;

    assert_eq!(profile_rows(&db, id).await, 1);
    let profile = UserProfile::find(&db, id)
        .await
        .unwrap()
        .expect("a profile");
    assert_eq!(
        profile,
        UserProfile {
            user_id: id,
            login: "Ann Lee".into(),
            nicename: "ann-lee".into(),
            // `wp_insert_user`: a new user's display name is the login, and no website.
            display_name: "Ann Lee".into(),
            url: String::new(),
            registered_at: NaiveDate::from_ymd_opt(2026, 12, 7)
                .unwrap()
                .and_hms_opt(9, 30, 0)
                .unwrap(),
        }
    );
    assert_eq!(UserProfile::find(&db, id + 1000).await.unwrap(), None);
}

#[tokio::test]
async fn the_nicename_is_unique_with_wordpresss_suffixes() {
    let (_scratch, db) = fresh("profile_unique").await;
    let first = create_user(&db, "Ann").await;
    let second = create_user(&db, "ann").await;
    let third = create_user(&db, "ANN").await;
    let nicename = async |id| UserProfile::find(&db, id).await.unwrap().unwrap().nicename;
    assert_eq!(nicename(first).await, "ann");
    assert_eq!(nicename(second).await, "ann-2");
    assert_eq!(nicename(third).await, "ann-3");

    // A lazy sync (the author archive's) keeps the names the creation gave.
    sync_nicenames(&db).await.unwrap();
    let names = nicenames(&db).await.unwrap();
    assert_eq!(names.get(&second).map(String::as_str), Some("ann-2"));
    assert_eq!(names.get(&third).map(String::as_str), Some("ann-3"));
}

#[tokio::test]
async fn a_login_without_letters_or_digits_has_a_profile_without_a_nicename() {
    let (_scratch, db) = fresh("profile_no_slug").await;
    let id = create_user(&db, "!!!").await;
    assert_eq!(profile_rows(&db, id).await, 1);
    let profile = UserProfile::find(&db, id).await.unwrap().unwrap();
    assert_eq!(profile.nicename, "");
    assert!(!nicenames(&db).await.unwrap().contains_key(&id));
}

#[tokio::test]
async fn the_profile_is_written_in_the_users_transaction() {
    let (_scratch, db) = fresh("profile_rollback").await;
    // A later step of the creation fails (as a later callback would): nothing is kept.
    let failed: Result<(), Error> = db
        .transaction(async |tx| {
            let id = insert_user(tx, "Bea").await?;
            create_profile(id, tx).await?;
            Err(Error::NotFound { table: "later" })
        })
        .await;
    assert!(failed.is_err());
    let users: i64 = raw::fetch_scalar(&db, "SELECT COUNT(*) FROM users", &[])
        .await
        .unwrap();
    let profiles: i64 = raw::fetch_scalar(&db, "SELECT COUNT(*) FROM user_profiles", &[])
        .await
        .unwrap();
    assert_eq!((users, profiles), (0, 0));

    // The name was not taken by the rolled-back user.
    let id = create_user(&db, "Bea").await;
    assert_eq!(
        UserProfile::find(&db, id).await.unwrap().unwrap().nicename,
        "bea"
    );
}

#[tokio::test]
async fn deleting_a_user_removes_its_profile_and_meta_and_frees_the_nicename() {
    let (_scratch, db) = fresh("profile_delete").await;
    let ann = create_user(&db, "Ann").await;
    let other = create_user(&db, "Cy").await;
    set_user_meta(&db, ann, "first_name", &json!("Ann"))
        .await
        .unwrap();
    set_user_meta(&db, other, "first_name", &json!("Cy"))
        .await
        .unwrap();

    delete_user(&db, ann).await;

    assert_eq!(profile_rows(&db, ann).await, 0);
    assert_eq!(UserProfile::find(&db, ann).await.unwrap(), None);
    // `wp_delete_user` removes the user's meta; another user's is kept.
    assert_eq!(get_user_meta(&db, ann, "first_name").await.unwrap(), None);
    assert_eq!(
        get_user_meta(&db, other, "first_name").await.unwrap(),
        Some(json!("Cy"))
    );
    assert_eq!(profile_rows(&db, other).await, 1);
    // The freed name goes to the next user who asks for it.
    let next = create_user(&db, "Ann").await;
    assert_eq!(
        UserProfile::find(&db, next)
            .await
            .unwrap()
            .unwrap()
            .nicename,
        "ann"
    );
}

#[tokio::test]
async fn the_profile_fields_round_trip() {
    let (_scratch, db) = fresh("profile_round_trip").await;
    let id = create_user(&db, "Dee").await;
    let mut profile = UserProfile::find(&db, id).await.unwrap().unwrap();
    profile.display_name = "Dee Dee".into();
    profile.url = "https://dee.example.test".into();
    profile.save(&db).await.unwrap();
    assert_eq!(UserProfile::find(&db, id).await.unwrap().unwrap(), profile);

    // The display name and the website are the ones the profile page shows and saves.
    let mut page = Profile::load(&db, id, "Dee", "dee@example.test")
        .await
        .unwrap();
    assert_eq!(page.display_name, "Dee Dee");
    assert_eq!(page.url, "https://dee.example.test");
    page.display_name = "D.".into();
    page.url = String::new();
    page.save_meta(&db, id).await.unwrap();
    let saved = UserProfile::find(&db, id).await.unwrap().unwrap();
    assert_eq!(
        (saved.display_name.as_str(), saved.url.as_str()),
        ("D.", "")
    );

    // The nicename comes from the login and is not changed by a save, as WordPress's profile
    // screen has no field for it; the login and the registration date are Ignite's.
    let mut renamed = saved.clone();
    renamed.nicename = "someone-else".into();
    renamed.login = "someone".into();
    renamed.save(&db).await.unwrap();
    assert_eq!(UserProfile::find(&db, id).await.unwrap().unwrap(), saved);
}

#[tokio::test]
async fn a_user_created_outside_ignite_gets_its_profile_from_the_sync() {
    let (_scratch, db) = fresh("profile_sync").await;
    // An install from before the profiles, or a row written by hand: no callback ran.
    let id = db
        .transaction(async |tx| insert_user(tx, "Fay").await)
        .await
        .map_err(|e: Error| e)
        .unwrap();
    assert_eq!(profile_rows(&db, id).await, 0);
    sync_nicenames(&db).await.unwrap();
    assert_eq!(profile_rows(&db, id).await, 1);
    assert_eq!(
        UserProfile::find(&db, id).await.unwrap().unwrap().nicename,
        "fay"
    );
}
