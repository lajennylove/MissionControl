//! Users (plan section 5): a new author gets an unusable password and a profile, an existing login
//! maps to the existing user without a change, and a duplicate email falls back to the importing
//! admin and is reported. A second run adds nothing.

use mission_control_core::content::get_user_meta;
use mission_control_core::migrations::migrator;
use mission_control_core::users::profile::UserProfile;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::users::import_users;
use mission_control_import::wxr::{Author, Wxr};
use mission_control_testing::{create_users_table, database};
use orbit_orm::{Database, Value, raw};
use serde_json::json;

const SITE: &str = "https://blog.example.com";

/// A database with the core migrations applied, so the profile and ledger tables exist.
async fn ready() -> mission_control_testing::TestDatabase {
    let test = database().await;
    create_users_table(test.db()).await;
    // A shared server database keeps the stand-in `users` table between tests (the testing crate
    // clears its core tables only), so the rows of earlier tests are removed here.
    raw::execute(test.db(), "DELETE FROM users", &[])
        .await
        .expect("the users table is cleared");
    migrator()
        .expect("the core migrations are valid")
        .run(test.db())
        .await
        .expect("the core migrations run");
    test
}

/// Inserts a user row as an existing site has it, and returns its id.
async fn insert_user(db: &Database, name: &str, email: &str, hash: &str) -> i64 {
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[Value::from(name), Value::from(email), Value::from(hash)],
    )
    .await
    .expect("the user row is inserted");
    user_id(db, name)
        .await
        .expect("the inserted user has an id")
}

async fn user_id(db: &Database, name: &str) -> Option<i64> {
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT id FROM users WHERE name = ?",
        &[Value::from(name)],
    )
    .await
    .expect("the user is read");
    row.map(|(id,)| id)
}

async fn password_hash(db: &Database, id: i64) -> String {
    let row: Option<(String,)> = raw::fetch_optional(
        db,
        "SELECT password_hash FROM users WHERE id = ?",
        &[Value::Int(id)],
    )
    .await
    .expect("the password is read");
    row.expect("the user exists").0
}

async fn count(db: &Database, sql: &str) -> i64 {
    let row: Option<(i64,)> = raw::fetch_optional(db, sql, &[])
        .await
        .expect("the count is read");
    row.expect("a count row").0
}

fn author(author_id: i64, login: &str, email: &str) -> Author {
    Author {
        author_id,
        login: login.into(),
        email: email.into(),
        display_name: format!("{login} display"),
        first_name: "First".into(),
        last_name: "Last".into(),
    }
}

fn file(authors: Vec<Author>) -> Wxr {
    Wxr {
        authors,
        ..Wxr::default()
    }
}

#[tokio::test]
async fn a_new_user_gets_an_unusable_password_and_a_profile() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let wxr = file(vec![author(2, "carol", "carol@example.test")]);

    let pass = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(pass.imported, 1);
    assert!(pass.fallback.is_empty());
    let id = user_id(db, "carol").await.expect("carol is created");
    assert_eq!(pass.authors.get("carol"), Some(&id));

    let hash = password_hash(db, id).await;
    assert!(hash.starts_with("$argon2"), "argon2 PHC string, got {hash}");
    for guess in ["", "carol", "password", "display"] {
        assert!(
            !ignite_core::verify_password(&hash, guess),
            "a guessed password must not verify"
        );
    }

    let profile = UserProfile::find(db, id)
        .await
        .unwrap()
        .expect("the profile exists");
    assert_eq!(profile.login, "carol");
    assert_eq!(profile.nicename, "carol");
    assert_eq!(profile.display_name, "carol display");

    let first = get_user_meta(db, id, "first_name").await.unwrap();
    assert_eq!(first, Some(json!("First")));
    let last = get_user_meta(db, id, "last_name").await.unwrap();
    assert_eq!(last, Some(json!("Last")));
}

#[tokio::test]
async fn each_new_user_gets_its_own_random_password_hash() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let wxr = file(vec![
        author(2, "carol", "carol@example.test"),
        author(3, "dave", "dave@example.test"),
    ]);

    import_users(db, SITE, &wxr, admin).await.unwrap();

    let carol = password_hash(db, user_id(db, "carol").await.unwrap()).await;
    let dave = password_hash(db, user_id(db, "dave").await.unwrap()).await;
    assert_ne!(carol, dave);
}

#[tokio::test]
async fn an_existing_login_maps_to_the_existing_user_without_changing_it() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let alice = insert_user(db, "alice", "old@example.test", "old-hash").await;
    let wxr = file(vec![author(1, "alice", "alice@example.test")]);

    let pass = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(pass.mapped_existing, 1);
    assert_eq!(pass.imported, 0);
    assert_eq!(pass.authors.get("alice"), Some(&alice));
    assert_eq!(password_hash(db, alice).await, "old-hash");
    let email: Option<(String,)> = raw::fetch_optional(
        db,
        "SELECT email FROM users WHERE id = ?",
        &[Value::Int(alice)],
    )
    .await
    .unwrap();
    assert_eq!(email.unwrap().0, "old@example.test");
    assert_eq!(count(db, "SELECT COUNT(*) FROM users").await, 2);
    assert_eq!(
        ledger::find(db, SourceKind::User, SITE, 1).await.unwrap(),
        Some(alice)
    );
}

#[tokio::test]
async fn a_duplicate_email_falls_back_to_the_admin_and_is_reported() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    insert_user(db, "other", "bob@example.test", "other-hash").await;
    let wxr = file(vec![author(2, "bob", "bob@example.test")]);

    let pass = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.authors.get("bob"), Some(&admin));
    assert_eq!(pass.fallback.len(), 1);
    assert_eq!(pass.fallback[0].source_id, 2);
    assert_eq!(pass.fallback[0].login, "bob");
    assert!(pass.fallback[0].reason.contains("email"));
    assert_eq!(user_id(db, "bob").await, None, "no user is created");
    assert_eq!(count(db, "SELECT COUNT(*) FROM users").await, 2);
}

#[tokio::test]
async fn a_missing_or_invalid_email_and_a_bad_login_fall_back_and_are_reported() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let wxr = file(vec![
        author(2, "erin", ""),
        author(3, "frank", "not-an-email"),
        author(4, "bad/login", "gina@example.test"),
    ]);

    let pass = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.fallback.len(), 3);
    for logins in ["erin", "frank", "bad/login"] {
        assert_eq!(pass.authors.get(logins), Some(&admin));
    }
    assert_eq!(count(db, "SELECT COUNT(*) FROM users").await, 1);
}

#[tokio::test]
async fn a_second_run_adds_no_users() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let wxr = file(vec![author(2, "carol", "carol@example.test")]);

    let first = import_users(db, SITE, &wxr, admin).await.unwrap();
    let carol = user_id(db, "carol").await.unwrap();
    let second = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(first.imported, 1);
    assert_eq!(second.imported, 0);
    assert_eq!(second.already_imported, 1);
    assert_eq!(second.authors.get("carol"), Some(&carol));
    assert_eq!(count(db, "SELECT COUNT(*) FROM users").await, 2);
}

#[tokio::test]
async fn a_ledger_row_for_a_deleted_user_imports_the_user_again() {
    let test = ready().await;
    let db = test.db();
    let admin = insert_user(db, "admin", "admin@example.test", "admin-hash").await;
    let wxr = file(vec![author(2, "carol", "carol@example.test")]);
    import_users(db, SITE, &wxr, admin).await.unwrap();
    let old = user_id(db, "carol").await.unwrap();
    raw::execute(
        db,
        "DELETE FROM user_profiles WHERE user_id = ?",
        &[Value::Int(old)],
    )
    .await
    .unwrap();
    raw::execute(db, "DELETE FROM users WHERE id = ?", &[Value::Int(old)])
        .await
        .unwrap();

    let pass = import_users(db, SITE, &wxr, admin).await.unwrap();

    assert_eq!(pass.reimported, 1);
    let new = user_id(db, "carol").await.expect("carol is imported again");
    assert_ne!(new, old);
    assert_eq!(
        ledger::find(db, SourceKind::User, SITE, 2).await.unwrap(),
        Some(new)
    );
}
