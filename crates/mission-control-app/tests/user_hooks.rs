//! `mc_user_register` and `mc_profile_update`: each runs once after a successful save, with the
//! user's id, and never after a refused one.
//!
//! Users are created from the admin's Users screen only: the REST API does not write users yet
//! (`rest/users.rs`), so there is no second creation path to test. A profile is saved from the
//! profile page in either admin theme, and from the Users screen's Edit User form.
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use std::sync::{Arc, Mutex};

use admin_support::{choose_theme, get, location, post, run, sign_in, token, token_in, user};
use mission_control_core::hooks::Hooks;
use mission_control_core::hooks::names::{MC_PROFILE_UPDATE, MC_USER_REGISTER};
use mission_control_core::hooks::payloads::{ProfileUpdate, UserRegister};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;

type Seen = Arc<Mutex<Vec<String>>>;

/// Records each run of the two hooks as `register <id>` or `update <id>`.
fn watch(client: &Client) -> Seen {
    let hooks = client
        .rocket()
        .state::<Arc<Hooks>>()
        .expect("the hooks are managed")
        .clone();
    let seen: Seen = Arc::default();
    {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            MC_USER_REGISTER,
            move |event: Arc<UserRegister>| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("register {}", event.user_id));
                }
            },
            10,
        );
    }
    {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            MC_PROFILE_UPDATE,
            move |event: Arc<ProfileUpdate>| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("update {}", event.user_id));
                }
            },
            10,
        );
    }
    seen
}

fn taken(seen: &Seen) -> Vec<String> {
    std::mem::take(&mut *seen.lock().unwrap())
}

async fn user_id(db: &Database, name: &str) -> i64 {
    raw::fetch_scalar(db, "SELECT id FROM users WHERE name = ?", &[name.into()])
        .await
        .unwrap()
}

#[test]
fn a_user_created_from_the_admin_runs_mc_user_register_once() {
    run("user_hooks_register", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let seen = watch(&client);
        let csrf = token(&client).await;
        let fields = |name: &'static str, email: &'static str| {
            vec![
                ("_token", csrf.as_str()),
                ("name", name),
                ("email", email),
                ("first_name", "Eddie"),
                ("last_name", "Editor"),
                ("url", ""),
                ("password", "a new password 1"),
                ("role", "editor"),
            ]
        };
        let response = post(
            &client,
            "/mc-admin/users",
            &fields("eddie", "eddie@example.test"),
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "adds the user");
        drop(response);
        let eddie = user_id(&db, "eddie").await;
        assert_eq!(taken(&seen), [format!("register {eddie}")]);

        // A refused save (the username is taken) runs nothing.
        let response = post(
            &client,
            "/mc-admin/users",
            &fields("eddie", "other@example.test"),
        )
        .await;
        assert_eq!(response.status(), Status::UnprocessableEntity);
        drop(response);
        assert_eq!(taken(&seen), Vec::<String>::new());
    });
}

#[test]
fn a_user_edit_runs_mc_profile_update_once_and_a_refused_edit_runs_nothing() {
    run("user_hooks_edit", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        let (aubrey, _) = user(&db, "aubrey", "author").await;
        sign_in(&client, &admin).await;
        let seen = watch(&client);
        let csrf = token(&client).await;
        let edit = |email: &'static str| {
            vec![
                ("_token", csrf.as_str()),
                ("name", "aubrey"),
                ("email", email),
                ("first_name", "Aubrey"),
                ("last_name", "Author"),
                ("url", ""),
                ("password", ""),
                ("role", "author"),
            ]
        };
        let uri = format!("/mc-admin/users/{aubrey}");
        let response = post(&client, &uri, &edit("aubrey@example.test")).await;
        assert_eq!(response.status(), Status::SeeOther, "saves the user");
        drop(response);
        assert_eq!(taken(&seen), [format!("update {aubrey}")]);

        let response = post(&client, &uri, &edit("not an email")).await;
        assert_eq!(response.status(), Status::UnprocessableEntity);
        drop(response);
        assert_eq!(taken(&seen), Vec::<String>::new());
    });
}

#[test]
fn a_profile_saved_in_the_wordpress_theme_runs_mc_profile_update_once() {
    run("user_hooks_wordpress", |client, db| async move {
        let (id, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        choose_theme(&client, "wordpress").await;
        let seen = watch(&client);
        let save = |nickname: &'static str| {
            let email = email.clone();
            let client = &client;
            async move {
                let csrf = token_in(&get(client, "/mc-admin/profile").await.1);
                let response = post(
                    client,
                    "/mc-admin/profile",
                    &[
                        ("_token", csrf.as_str()),
                        ("nickname", nickname),
                        ("display_name", "ada"),
                        ("email", email.as_str()),
                        ("admin_theme", "wordpress"),
                    ],
                )
                .await;
                assert_eq!(response.status(), Status::SeeOther);
                location(&response)
            }
        };
        assert!(save("Countess").await.ends_with("?updated=1"));
        assert_eq!(taken(&seen), [format!("update {id}")]);
        // A refused save (no nickname) goes back to the form with its notice, and runs nothing.
        assert!(!save("").await.contains("updated=1"));
        assert_eq!(taken(&seen), Vec::<String>::new());
    });
}

#[test]
fn a_profile_saved_in_the_ignite_theme_runs_mc_profile_update_once() {
    run("user_hooks_ignite", |client, db| async move {
        let (id, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        let seen = watch(&client);
        let save = |nickname: &'static str, display: &'static str| {
            let email = email.clone();
            let client = &client;
            async move {
                let csrf = token_in(&get(client, "/mc-admin/profile").await.1);
                post(
                    client,
                    "/mc-admin/profile",
                    &[
                        ("_token", csrf.as_str()),
                        ("name", "ada"),
                        ("email", email.as_str()),
                        ("admin_bar_front", "on"),
                        ("first_name", ""),
                        ("last_name", ""),
                        ("nickname", nickname),
                        ("display_name", display),
                        ("url", ""),
                        ("description", ""),
                    ],
                )
                .await
                .status()
            }
        };
        assert_eq!(save("Countess", "ada").await, Status::SeeOther);
        assert_eq!(taken(&seen), [format!("update {id}")]);
        // A refused save (a display name that is not one of the choices) runs nothing.
        assert_eq!(
            save("Countess", "Mallory").await,
            Status::UnprocessableEntity
        );
        assert_eq!(taken(&seen), Vec::<String>::new());
    });
}
