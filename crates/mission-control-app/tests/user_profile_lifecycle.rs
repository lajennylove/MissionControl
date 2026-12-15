//! The profile layer over Ignite's users (Task 8.1), on the app's own paths: a user created from
//! the admin's Users screen or with the app's `ignite user create` command has its
//! `user_profiles` row, with a unique nicename from the login, as soon as the creation returns
//! (Ignite's `on_user_created`, in the creation's transaction); a user deleted from the Users
//! screen or with `ignite user delete` has none left (`on_user_deleted`).
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use std::io::Write;
use std::process::{Command, Stdio};

use admin_support::{post, run, sign_in, token, user};
use mission_control_core::users::profile::UserProfile;
use orbit_orm::{Database, raw};
use rocket::http::Status;

async fn user_id(db: &Database, email: &str) -> i64 {
    raw::fetch_scalar(db, "SELECT id FROM users WHERE email = ?", &[email.into()])
        .await
        .unwrap()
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

/// Runs the app's `ignite` console (`mission-control-app ignite ...`) on the flow's database,
/// with `stdin` as its standard input, from the temporary folder so no `.env` is read.
fn console(args: &[&str], stdin: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
        .arg("ignite")
        .args(args)
        .env(
            "DATABASE_URL",
            std::env::var("DATABASE_URL").expect("the flow sets DATABASE_URL"),
        )
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("runs the console");
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().expect("waits for the console")
}

#[test]
fn a_user_created_and_deleted_from_the_users_screen_has_its_profile_and_then_none() {
    run("profile_panel", |client, db| async move {
        let (admin_id, admin) = user(&db, "ada", "administrator").await;
        // The helper creates users with Ignite's `create_user`, which runs the callbacks too.
        assert_eq!(
            UserProfile::find(&db, admin_id)
                .await
                .unwrap()
                .unwrap()
                .nicename,
            "ada"
        );
        sign_in(&client, &admin).await;
        let csrf = token(&client).await;
        for (name, email) in [("ann", "ann@example.test"), ("ann.", "ann2@example.test")] {
            let response = post(
                &client,
                "/mc-admin/users",
                &[
                    ("_token", csrf.as_str()),
                    ("name", name),
                    ("email", email),
                    ("first_name", ""),
                    ("last_name", ""),
                    ("url", ""),
                    ("password", "a new password 1"),
                    ("role", "author"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther, "adds {name}");
        }
        let first = user_id(&db, "ann@example.test").await;
        let second = user_id(&db, "ann2@example.test").await;
        let profile = UserProfile::find(&db, second).await.unwrap().unwrap();
        assert_eq!(profile.login, "ann.");
        assert_eq!(profile.display_name, "ann.");
        assert_eq!(profile.nicename, "ann-2");
        assert_eq!(
            UserProfile::find(&db, first)
                .await
                .unwrap()
                .unwrap()
                .nicename,
            "ann"
        );

        let response = post(
            &client,
            &format!("/mc-admin/users/{first}/actions/delete"),
            &[("_token", csrf.as_str())],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "deletes ann");
        drop(response);
        assert_eq!(profile_rows(&db, first).await, 0);
        assert_eq!(profile_rows(&db, second).await, 1);
    });
}

#[test]
fn a_user_created_and_deleted_with_the_ignite_console_has_its_profile_and_then_none() {
    run("profile_console", |_client, db| async move {
        let email = "cli.user@example.test";
        let created = console(
            &[
                "user",
                "create",
                "--email",
                email,
                "--name",
                "Cli User",
                "--password-stdin",
            ],
            "a long console password\n",
        );
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        let id = user_id(&db, email).await;
        let profile = UserProfile::find(&db, id).await.unwrap().unwrap();
        assert_eq!(profile.nicename, "cli-user");
        assert_eq!(profile.login, "Cli User");

        let deleted = console(&["user", "delete", email], "");
        assert!(
            deleted.status.success(),
            "{}",
            String::from_utf8_lossy(&deleted.stderr)
        );
        assert_eq!(profile_rows(&db, id).await, 0);
    });
}
