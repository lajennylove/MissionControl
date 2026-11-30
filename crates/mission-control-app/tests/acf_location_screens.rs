//! Field group fields on the user and term screens (MC-T09, gap 1): a field whose group's location
//! is a user role shows on the user's form, and one whose location is a taxonomy shows on the
//! term's form. The form saves the value on the user (its user meta) or the term (its term meta),
//! as ACF saves them on `user_5` and `term_3`, and the edit form shows it again. A field of a
//! group whose location does not match the screen is neither shown nor saved.
//!
//! The groups are made through the Field Groups screen, as an administrator makes them, so the
//! screens are rebuilt from the stored groups.

mod admin_support;

use admin_support::{get, location, post, run, sign_in, token, user};
use mission_control_core::content::{get_term_meta, get_user_meta};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::Value;

/// Creates a text field `label` in a new group titled `title`, located by `param` `==` `value`,
/// through the Field Groups screen. Returns the field's key, the name its form input carries.
async fn text_field_group(
    client: &Client,
    db: &Database,
    title: &str,
    label: &str,
    param: &str,
    value: &str,
) -> String {
    let csrf = token(client).await;
    let response = post(
        client,
        "/mc-admin/field-groups",
        &[
            ("_token", csrf.as_str()),
            ("title", title),
            ("fields[0][label]", label),
            ("fields[0][name]", &label.to_lowercase()),
            ("fields[0][type]", "text"),
            ("location[0][rules][0][param]", param),
            ("location[0][rules][0][operator]", "=="),
            ("location[0][rules][0][value]", value),
        ],
    )
    .await;
    assert_eq!(response.status(), Status::SeeOther, "creates the group");
    let to = location(&response);
    drop(response);
    let group_key = to
        .strip_prefix("/mc-admin/field-groups/")
        .and_then(|rest| rest.strip_suffix("/edit"))
        .expect("the new group's edit form")
        .to_owned();
    let stored: Vec<(String,)> = raw::fetch_all(
        db,
        "SELECT definition FROM field_groups WHERE group_key = ?",
        &[group_key.as_str().into()],
    )
    .await
    .unwrap();
    let group: Value = serde_json::from_str(&stored[0].0).unwrap();
    group["fields"][0]["key"]
        .as_str()
        .expect("the field has a key")
        .to_owned()
}

#[test]
fn a_term_field_is_saved_on_the_term_and_shown_on_its_edit_form() {
    run("acf_location_term", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let key = text_field_group(
            &client,
            &db,
            "Term details",
            "Source",
            "taxonomy",
            "category",
        )
        .await;

        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/category",
            &[
                ("_token", csrf.as_str()),
                ("name", "News"),
                ("description", ""),
                (key.as_str(), "Wire"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "creates the category");
        let to = location(&response);
        drop(response);
        let term_id: i64 = to
            .strip_prefix("/mc-admin/category/")
            .and_then(|rest| rest.strip_suffix("/edit"))
            .and_then(|id| id.parse().ok())
            .expect("redirects to the category's edit form");

        let value = get_term_meta(&db, term_id, "source").await.unwrap();
        assert_eq!(value, Some(Value::from("Wire")));

        let (status, html) = get(&client, &format!("/mc-admin/category/{term_id}/edit")).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(html.contains("Source"), "the field is on the form: {html}");
        assert!(html.contains("Wire"), "the saved value is shown: {html}");
    });
}

#[test]
fn a_user_field_is_saved_for_a_user_with_the_role_and_not_for_others() {
    run("acf_location_user", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let key = text_field_group(
            &client,
            &db,
            "Editor details",
            "Badge",
            "user_role",
            "editor",
        )
        .await;

        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/users",
            &[
                ("_token", csrf.as_str()),
                ("name", "ned"),
                ("email", "ned@example.test"),
                ("first_name", ""),
                ("last_name", ""),
                ("url", ""),
                ("password", "a new password 1"),
                ("role", "editor"),
                (key.as_str(), "Gold"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "adds the editor");
        drop(response);
        let ned: i64 =
            raw::fetch_scalar(&*db, "SELECT id FROM users WHERE name = ?", &["ned".into()])
                .await
                .unwrap();
        assert_eq!(
            get_user_meta(&db, ned, "badge").await.unwrap(),
            Some(Value::from("Gold"))
        );

        let (status, html) = get(&client, &format!("/mc-admin/users/{ned}/edit")).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(html.contains("Badge"), "the editor's form shows it: {html}");

        // A subscriber's form does not show the editor's field, and a save does not store it.
        let (subscriber, _) = user(&db, "sam", "subscriber").await;
        let (status, html) = get(&client, &format!("/mc-admin/users/{subscriber}/edit")).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(!html.contains("Badge"), "the subscriber's form: {html}");
        let csrf = token(&client).await;
        let response = post(
            &client,
            &format!("/mc-admin/users/{subscriber}/edit"),
            &[
                ("_token", csrf.as_str()),
                ("name", "sam"),
                ("email", "sam@example.test"),
                ("first_name", ""),
                ("last_name", ""),
                ("url", ""),
                ("role", "subscriber"),
                (key.as_str(), "Silver"),
            ],
        )
        .await;
        drop(response);
        assert_eq!(get_user_meta(&db, subscriber, "badge").await.unwrap(), None);
    });
}
