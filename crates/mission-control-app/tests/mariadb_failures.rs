//! Fixes for the failures of the MariaDB browser pass (MC-T04): one test for each item that
//! changed code. A31 and O20 (the health route) are the first test, and C14, G04, G05, G06 and
//! Q05 (a stale checklist) the second.
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`), or on a
//! fresh SQLite file when it is unset.

mod admin_support;

use admin_support::{
    choose_theme, get, location, new_post, post, run, sign_in, sign_out, token, token_in, user,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ignite_panel::authz;
use mission_control_core::users::app_password;
use mission_control_core::users::profile::Profile;
use orbit_orm::{Database, raw};
use rocket::http::{Header, Status};
use rocket::local::asynchronous::Client;
use serde_json::Value;

const THEMES: [&str; 2] = ["ignite", "wordpress"];

async fn user_id(db: &Database, name: &str) -> i64 {
    raw::fetch_scalar(db, "SELECT id FROM users WHERE name = ?", &[name.into()])
        .await
        .unwrap()
}

/// A31 and O20: the health route is the product's `/up`; there is no second one under the
/// admin path.
async fn the_health_route_is_up_and_there_is_no_second_one(client: &Client, db: &Database) {
    let (status, body) = get(client, "/up").await;
    assert_eq!(status, Status::Ok, "{body}");
    assert!(body.contains("Application up"), "{body}");
    let (_, admin) = user(db, "upton", "administrator").await;
    for signed_in in [false, true] {
        if signed_in {
            sign_in(client, &admin).await;
        }
        let (status, body) = get(client, "/mc-admin/up").await;
        assert_ne!(status, Status::Ok, "{body}");
        assert!(!body.contains("Application up"), "{body}");
    }
}

/// C14, G04, G05, G06 and Q05: the lists have bulk actions, and the Users list has no per-row
/// "Change role to" links (the checklist was stale).
async fn the_lists_have_bulk_actions_and_users_have_no_row_role_links(
    client: &Client,
    db: &Database,
) {
    let (_, admin) = user(db, "bulky", "administrator").await;
    sign_in(client, &admin).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let (_, posts) = get(client, "/mc-admin/post").await;
        assert!(posts.contains("Move to Trash"), "{theme}: {posts}");
        let (_, users) = get(client, "/mc-admin/users").await;
        assert!(users.contains("Change role to"), "{theme}: {users}");
        assert!(!users.contains("/actions/change_role"), "{theme}: {users}");
    }
}

/// E04: the media details panel always shows the Title, Alternative Text, Caption and Description
/// rows (the grid script builds the panel, for both admin themes).
async fn the_media_details_panel_always_shows_the_text_rows(client: &Client, _db: &Database) {
    let (status, script) = get(client, "/mc-includes/js/media-grid.js").await;
    assert_eq!(status, Status::Ok, "{script}");
    for row in [
        "fact('Title', item.title, true);",
        "fact('Alternative Text', item.alt, true);",
        "fact('Caption', item.caption, true);",
        "fact('Description', item.description, true);",
    ] {
        assert!(script.contains(row), "{row}");
    }
    // The facts of the file stay hidden when empty.
    assert!(script.contains("fact('Uploaded by', item.authorName);"));
}

fn user_form<'a>(name: &'a str, email: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("name", name),
        ("email", email),
        ("first_name", ""),
        ("last_name", ""),
        ("url", ""),
        ("password", "a new password 1"),
        ("role", "subscriber"),
    ]
}

/// G10 and G13: the user forms refuse an email with WordPress's messages, in both themes.
async fn the_user_forms_use_wordpresss_email_messages(client: &Client, db: &Database) {
    let (_, admin) = user(db, "emmett", "administrator").await;
    user(db, "other", "editor").await;
    sign_in(client, &admin).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let csrf = token(client).await;
        // Add New User, an email `is_email` refuses.
        let mut sent = vec![("_token", csrf.as_str())];
        sent.extend(user_form("newbie", "not-an-email"));
        let response = post(client, "/mc-admin/users", &sent).await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{theme}");
        let body = response.into_string().await.unwrap();
        assert!(
            body.contains("The email address is not correct."),
            "{theme}: {body}"
        );
        assert!(!body.contains("must be a valid email"), "{theme}: {body}");
        // An email another user has.
        let mut sent = vec![("_token", csrf.as_str())];
        sent.extend(user_form("newbie", "other@example.test"));
        let response = post(client, "/mc-admin/users", &sent).await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{theme}");
        let body = response.into_string().await.unwrap();
        assert!(
            body.contains("This email is already registered. Please choose another one."),
            "{theme}: {body}"
        );
        // Edit User, the same two.
        let id = user_id(db, "other").await;
        for (email, message) in [
            ("nope", "The email address is not correct."),
            (
                "emmett@example.test",
                "This email is already registered. Please choose another one.",
            ),
        ] {
            let response = post(
                client,
                &format!("/mc-admin/users/{id}"),
                &[
                    ("_token", &csrf),
                    ("email", email),
                    ("first_name", ""),
                    ("last_name", ""),
                    ("url", ""),
                    ("password", ""),
                    ("role", "editor"),
                ],
            )
            .await;
            assert_eq!(response.status(), Status::UnprocessableEntity, "{theme}");
            let body = response.into_string().await.unwrap();
            assert!(body.contains(message), "{theme}: {email}: {body}");
        }
    }
}

/// H05: the profile form, in both themes, refuses an empty nickname, an invalid email and a
/// website that is not an address together, each message on its field.
async fn the_profile_shows_wordpresss_messages_together(client: &Client, db: &Database) {
    let (id, email) = user(db, "prue", "editor").await;
    sign_in(client, &email).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let (_, page) = get(client, "/mc-admin/profile").await;
        let csrf = token_in(&page);
        let response = post(
            client,
            "/mc-admin/profile",
            &[
                ("_token", &csrf),
                ("name", "prue"),
                ("email", "bad"),
                ("first_name", ""),
                ("last_name", ""),
                ("nickname", ""),
                ("display_name", "prue"),
                ("url", "not a url"),
                ("description", ""),
            ],
        )
        .await;
        let html = if response.status() == Status::SeeOther {
            let to = location(&response);
            drop(response);
            get(client, &to).await.1
        } else {
            assert_eq!(response.status(), Status::UnprocessableEntity, "{theme}");
            response.into_string().await.unwrap()
        };
        for message in [
            "Please enter a nickname.",
            "The email address is not correct.",
            "Please enter a valid URL.",
        ] {
            assert!(html.contains(message), "{theme}: {message} in {html}");
        }
        assert!(!html.contains("Enter an email address."), "{theme}");
        let saved = Profile::load(db, id, "prue", &email).await.unwrap();
        assert_ne!(saved.url, "not a url", "{theme}: nothing is saved");
    }
}

/// G12: the username is read only on Edit User (and not changed by a name sent anyway), and
/// editable on Add New User, in both themes.
async fn the_username_is_read_only_on_edit_user(client: &Client, db: &Database) {
    let (_, admin) = user(db, "uriah", "administrator").await;
    let (target, _) = user(db, "fixed", "author").await;
    sign_in(client, &admin).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let (status, edit) = get(client, &format!("/mc-admin/users/{target}/edit")).await;
        assert_eq!(status, Status::Ok, "{theme}");
        assert!(
            edit.contains("id=\"name\" name=\"name\" readonly"),
            "{theme}: {edit}"
        );
        assert!(edit.contains("Usernames cannot be changed."), "{theme}");
        let (_, new) = get(client, "/mc-admin/users/new").await;
        assert!(!new.contains("readonly"), "{theme}: {new}");
        assert!(!new.contains("Usernames cannot be changed."), "{theme}");
        // A refused save shows the form read only too.
        let csrf = token(client).await;
        let response = post(
            client,
            &format!("/mc-admin/users/{target}"),
            &[("_token", &csrf), ("name", "changed"), ("email", "nope")],
        )
        .await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{theme}");
        let body = response.into_string().await.unwrap();
        assert!(body.contains("readonly"), "{theme}: {body}");
    }
    assert_eq!(user_id(db, "fixed").await, target);
}

/// G16: the Roles form lists the abilities as WordPress's capability checkboxes, in groups, with
/// every ability the screens use, and saves them.
async fn the_role_form_has_grouped_capability_checkboxes(client: &Client, db: &Database) {
    let (_, admin) = user(db, "rhea", "administrator").await;
    sign_in(client, &admin).await;
    let editor: i64 = raw::fetch_scalar(
        db,
        "SELECT id FROM roles WHERE name = ?",
        &["editor".into()],
    )
    .await
    .unwrap();
    for theme in THEMES {
        choose_theme(client, theme).await;
        let (status, form) = get(client, &format!("/mc-admin/roles/{editor}/edit")).await;
        assert_eq!(status, Status::Ok, "{theme}");
        for heading in [
            ">Posts</legend>",
            ">Pages</legend>",
            ">Appearance</legend>",
            ">Plugins</legend>",
            ">Users</legend>",
            ">Site and tools</legend>",
            ">Legacy levels</legend>",
        ] {
            assert!(form.contains(heading), "{theme}: {heading} in {form}");
        }
        assert!(!form.contains("<select"), "{theme}: no select: {form}");
        assert!(!form.contains("do_not_allow"), "{theme}");
        // The editor's capabilities are checked, and `manage_options` is not.
        assert!(
            form.contains("name=\"abilities[]\" value=\"edit_posts\" checked"),
            "{theme}"
        );
        assert!(
            form.contains("name=\"abilities[]\" value=\"manage_options\">"),
            "{theme}"
        );
        // Every ability the screens use is offered: the screens' abilities are WordPress's
        // capabilities (`ScreenCaps`), not `<slug>.viewAny`.
        let offered = authz::permissions(db).await.unwrap();
        for ability in ignite_panel::ignite_core::runtime_resources()
            .iter()
            .flat_map(|resource| resource.ability_names())
            .filter(|ability| ability != "do_not_allow")
        {
            assert!(offered.contains(&ability), "{ability} is registered");
            assert!(
                form.contains(&format!("value=\"{ability}\"")),
                "{theme}: {ability} is offered"
            );
        }
    }
    // Saving the checkboxes stores them.
    let csrf = token(client).await;
    let response = post(
        client,
        &format!("/mc-admin/roles/{editor}"),
        &[
            ("_token", &csrf),
            ("name", "editor"),
            ("abilities[]", "read"),
            ("abilities[]", "manage_options"),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther);
    drop(response);
    let mut stored = authz::role_permissions(db, "editor").await.unwrap();
    stored.sort();
    assert_eq!(stored, ["manage_options", "read"]);
}

async fn me(client: &Client, username: &str, secret: &str) -> (Status, Value) {
    let response = client
        .get("/mc-json/mc/v2/users/me")
        .header(Header::new(
            "Authorization",
            format!("Basic {}", STANDARD.encode(format!("{username}:{secret}"))),
        ))
        .dispatch()
        .await;
    let status = response.status();
    let text = response.into_string().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// H15: an application password works on REST with HTTP Basic, by username or by email, spaced
/// or not (in a `local` environment or over HTTPS, as WordPress allows).
async fn an_application_password_works_by_username_or_email(client: &Client, db: &Database) {
    let (id, email) = user(db, "hattie", "editor").await;
    let (password, _) = app_password::create(db, id, "Laptop", None).await.unwrap();
    let spaced = password.chunked().to_string();
    let plain = password.as_str().to_owned();
    for (username, secret) in [
        ("hattie", &plain),
        ("hattie", &spaced),
        (email.as_str(), &plain),
        (email.as_str(), &spaced),
    ] {
        let (status, body) = me(client, username, secret).await;
        assert_eq!(status, Status::Ok, "{username}");
        assert_eq!(body["id"], id, "{username}");
    }
    // An unknown username is WordPress's `invalid_username`.
    let (status, body) = me(client, "nobody", &plain).await;
    assert_eq!(status, Status::Unauthorized);
    assert_eq!(body["code"], "invalid_username");
}

/// M08: the keys of the admin's own pages are refused as post type keys.
async fn reserved_post_type_keys_are_refused(client: &Client, db: &Database) {
    let (_, admin) = user(db, "reggie", "administrator").await;
    sign_in(client, &admin).await;
    for key in ["install", "login", "admin-ajax", "async-upload", "profile"] {
        let csrf = token(client).await;
        let response = post(
            client,
            "/mc-admin/post-types",
            &[
                ("_token", &csrf),
                ("plural_label", "Things"),
                ("singular_label", "Thing"),
                ("key", key),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{key}");
        let body = response.into_string().await.unwrap();
        assert!(!body.contains("Record created."), "{key}");
        let stored: i64 = raw::fetch_scalar(
            db,
            "SELECT COUNT(*) FROM post_types WHERE slug = ?",
            &[key.into()],
        )
        .await
        .unwrap();
        assert_eq!(stored, 0, "{key} is not stored");
    }
}

async fn row_action(client: &Client, id: i64, name: &str) -> (Status, String) {
    let csrf = token(client).await;
    let response = post(
        client,
        &format!("/mc-admin/post/{id}/actions/{name}"),
        &[("_token", &csrf)],
    )
    .await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

/// P18: another user's post, by an Author: Trash, Restore and Delete Permanently answer 403 with
/// WordPress's refusal messages, and nothing changes. The owner may.
async fn another_users_post_actions_are_refused_with_wordpresss_messages(
    client: &Client,
    db: &Database,
) {
    let (_, admin) = user(db, "olga", "administrator").await;
    let (_, author) = user(db, "aaron", "author").await;
    sign_in(client, &admin).await;
    let id = new_post(client, "post", &[("title", "Olga's post")]).await;
    sign_out(client).await;

    let status_of = || async {
        let status: String =
            raw::fetch_scalar(db, "SELECT status FROM posts WHERE id = ?", &[id.into()])
                .await
                .unwrap();
        status
    };
    sign_in(client, &author).await;
    let (status, body) = row_action(client, id, "trash").await;
    assert_eq!(status, Status::Forbidden, "{body}");
    assert!(
        body.contains("Sorry, you are not allowed to move this item to the Trash."),
        "{body}"
    );
    assert_ne!(status_of().await, "trash");
    sign_out(client).await;

    // The owner trashes it; the Author may neither restore nor delete it.
    sign_in(client, &admin).await;
    let (status, _) = row_action(client, id, "trash").await;
    assert_eq!(status, Status::SeeOther);
    assert_eq!(status_of().await, "trash");
    sign_out(client).await;
    sign_in(client, &author).await;
    let (status, body) = row_action(client, id, "untrash").await;
    assert_eq!(status, Status::Forbidden, "{body}");
    assert!(
        body.contains("Sorry, you are not allowed to restore this item from the Trash."),
        "{body}"
    );
    let (status, body) = row_action(client, id, "delete").await;
    assert_eq!(status, Status::Forbidden, "{body}");
    assert!(
        body.contains("Sorry, you are not allowed to delete this item."),
        "{body}"
    );
    assert_eq!(status_of().await, "trash");
}

/// The fixes run in one app: Ignite's resource registry is process-wide, so a second app in the
/// same process would not serve the screens.
#[test]
fn the_failures_of_the_mariadb_pass_are_fixed() {
    run("mariadb_failures", |client, db| async move {
        let (client, db) = (&client, &*db);
        the_health_route_is_up_and_there_is_no_second_one(client, db).await;
        the_lists_have_bulk_actions_and_users_have_no_row_role_links(client, db).await;
        the_media_details_panel_always_shows_the_text_rows(client, db).await;
        the_user_forms_use_wordpresss_email_messages(client, db).await;
        the_profile_shows_wordpresss_messages_together(client, db).await;
        the_username_is_read_only_on_edit_user(client, db).await;
        the_role_form_has_grouped_capability_checkboxes(client, db).await;
        an_application_password_works_by_username_or_email(client, db).await;
        reserved_post_type_keys_are_refused(client, db).await;
        another_users_post_actions_are_refused_with_wordpresss_messages(client, db).await;
    });
}
