//! Field groups whose location rules depend on the post or the signed-in user (Task A7, G47):
//! ACF's Post Status, Post Template, Page Template and Current User Role rules. As ACF's
//! `ACF_Form_Post::add_meta_boxes` asks `acf_get_field_groups` with the post's id and type when
//! WordPress builds the edit screen, Mission Control evaluates these rules for the post being
//! edited (its stored status and template) and the signed-in user (their roles) when it builds
//! the form, and shows the groups that match as their own boxes, which Mission Control renders
//! and saves (inputs named `acf[<field key>]`, as ACF names them).
//!
//! The rules are evaluated again each time the form is built: a status changed by a save shows
//! its groups on the next load, as ACF (whose screen check in the browser does not watch the
//! status) shows them. A save stores only the fields of groups located on the post, as
//! `ACF_Form_Post::save_post` restricts its input to them.

mod admin_support;

use admin_support::{get, location, new_post, post, run, sign_in, sign_out, token, user};
use mission_control_core::content::{delete_post_meta, get_post_meta, set_post_meta};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::{Value, json};

/// Posts `fields` to `uri` with the session's form token: the status and the body.
async fn send(client: &Client, uri: &str, fields: &[(&str, &str)]) -> (Status, String) {
    let csrf = token(client).await;
    let mut all = vec![("_token", csrf.as_str())];
    all.extend_from_slice(fields);
    let response = post(client, uri, &all).await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

/// Creates a group titled `title` with one text field `label`, located by `param` `==` `value`
/// (and, when given, `post_type` `==` `post_type`), through the Field Groups screen. Returns the
/// field's key.
async fn group_with_rule(
    client: &Client,
    db: &Database,
    title: &str,
    label: &str,
    post_type: Option<&str>,
    param: &str,
    value: &str,
) -> String {
    let name = label.to_lowercase();
    let mut fields = vec![
        ("title", title),
        ("fields[0][label]", label),
        ("fields[0][name]", name.as_str()),
        ("fields[0][type]", "text"),
        ("location[0][rules][0][param]", param),
        ("location[0][rules][0][operator]", "=="),
        ("location[0][rules][0][value]", value),
    ];
    if let Some(post_type) = post_type {
        fields.extend([
            ("location[0][rules][1][param]", "post_type"),
            ("location[0][rules][1][operator]", "=="),
            ("location[0][rules][1][value]", post_type),
        ]);
    }
    let csrf = token(client).await;
    let mut all = vec![("_token", csrf.as_str())];
    all.extend_from_slice(&fields);
    let response = post(client, "/mc-admin/field-groups", &all).await;
    assert_eq!(response.status(), Status::SeeOther, "creates {title}");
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
    assert_eq!(
        group["location"][0][0]["param"], param,
        "the rule is stored"
    );
    group["fields"][0]["key"]
        .as_str()
        .expect("the field has a key")
        .to_owned()
}

/// The ACF input name of the field `key`.
fn input(key: &str) -> String {
    format!("acf[{key}]")
}

/// Whether the edit form of `uri` shows the box `title` with the input of `key`.
async fn shows(client: &Client, uri: &str, title: &str, key: &str) -> bool {
    let (status, html) = get(client, uri).await;
    assert_eq!(status, Status::Ok, "{uri}: {html}");
    let named = html.contains(&format!("name=\"{}\"", input(key)));
    assert_eq!(
        named,
        html.contains(title),
        "{uri}: the box and its input show together: {html}"
    );
    // The carrier Ignite holds the boxes' values in is never shown as a field of its own.
    assert!(!html.contains("data-ignite-field=\"acf\""), "{uri}: {html}");
    named
}

#[test]
fn a_post_status_group_shows_on_posts_with_that_status_and_saves() {
    run("acf_post_rules_status", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let key = group_with_rule(
            &client,
            &db,
            "Draft notes",
            "Reviewer",
            Some("post"),
            "post_status",
            "draft",
        )
        .await;

        // The New screen is a draft (ACF reads an auto-draft as a draft): the box shows, and the
        // first save stores its value.
        assert!(shows(&client, "/mc-admin/post/new", "Draft notes", &key).await);
        let draft = new_post(
            &client,
            "post",
            &[
                ("title", "Work in progress"),
                ("status", "draft"),
                (input(&key).as_str(), "Grace"),
            ],
        )
        .await;
        assert_eq!(
            get_post_meta(&db, draft, "reviewer").await.unwrap(),
            Some(json!("Grace"))
        );
        assert_eq!(
            get_post_meta(&db, draft, "_reviewer").await.unwrap(),
            Some(json!(key))
        );
        let edit = format!("/mc-admin/post/{draft}/edit");
        assert!(shows(&client, &edit, "Draft notes", &key).await);
        let (_, html) = get(&client, &edit).await;
        assert!(html.contains("value=\"Grace\""), "the value shows: {html}");

        // A published post does not show it, and a save that sends it anyway stores nothing.
        let published = new_post(&client, "post", &[("title", "Out"), ("status", "publish")]).await;
        let uri = format!("/mc-admin/post/{published}/edit");
        assert!(!shows(&client, &uri, "Draft notes", &key).await);
        let (status, body) = send(
            &client,
            &format!("/mc-admin/post/{published}"),
            &[
                ("title", "Out"),
                ("status", "publish"),
                (input(&key).as_str(), "Mallory"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, published, "reviewer").await.unwrap(),
            None
        );

        // Publishing the draft: the save keeps the value sent with the form that showed the
        // box, and on the next load the box is gone (the status rule no longer holds).
        let (status, body) = send(
            &client,
            &format!("/mc-admin/post/{draft}"),
            &[
                ("title", "Work in progress"),
                ("status", "publish"),
                (input(&key).as_str(), "Hopper"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, draft, "reviewer").await.unwrap(),
            Some(json!("Hopper"))
        );
        assert!(!shows(&client, &edit, "Draft notes", &key).await);
        // A save of the published post that does not send the box keeps the stored value.
        let (status, body) = send(
            &client,
            &format!("/mc-admin/post/{draft}"),
            &[("title", "Work in progress"), ("status", "publish")],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, draft, "reviewer").await.unwrap(),
            Some(json!("Hopper"))
        );
        // Back to draft: the box shows again with the stored value.
        let (status, body) = send(
            &client,
            &format!("/mc-admin/post/{draft}"),
            &[("title", "Work in progress"), ("status", "draft")],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        let (_, html) = get(&client, &edit).await;
        assert!(html.contains("value=\"Hopper\""), "{html}");
        sign_out(&client).await;
    });
}

#[test]
fn a_page_template_group_shows_on_pages_with_that_template() {
    run("acf_post_rules_template", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let key = group_with_rule(
            &client,
            &db,
            "Wide layout",
            "Banner",
            None,
            "page_template",
            "templates/page-no-title",
        )
        .await;

        let wide = new_post(
            &client,
            "page",
            &[("title", "Landing"), ("status", "draft")],
        )
        .await;
        set_post_meta(
            &db,
            wide,
            "_wp_page_template",
            &json!("templates/page-no-title"),
        )
        .await
        .unwrap();
        let plain = new_post(&client, "page", &[("title", "About"), ("status", "draft")]).await;

        let wide_uri = format!("/mc-admin/page/{wide}/edit");
        assert!(shows(&client, &wide_uri, "Wide layout", &key).await);
        assert!(
            !shows(
                &client,
                &format!("/mc-admin/page/{plain}/edit"),
                "Wide layout",
                &key
            )
            .await
        );
        // A page template rule is for pages: a post never shows it.
        assert!(!shows(&client, "/mc-admin/post/new", "Wide layout", &key).await);

        let (status, body) = send(
            &client,
            &format!("/mc-admin/page/{wide}"),
            &[
                ("title", "Landing"),
                ("status", "draft"),
                (input(&key).as_str(), "Summer sale"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, wide, "banner").await.unwrap(),
            Some(json!("Summer sale"))
        );
        let (_, html) = get(&client, &wide_uri).await;
        assert!(html.contains("value=\"Summer sale\""), "{html}");

        // The form lists the fields it shows, so a field sent blank (which the form's parser
        // drops) is cleared, as ACF saves an empty text field.
        let (_, html) = get(&client, &wide_uri).await;
        assert!(
            html.contains(&format!("name=\"acf[_fields]\" value=\"{key}\"")),
            "{html}"
        );
        let (status, body) = send(
            &client,
            &format!("/mc-admin/page/{wide}"),
            &[
                ("title", "Landing"),
                ("status", "draft"),
                ("acf[_fields]", key.as_str()),
                (input(&key).as_str(), ""),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, wide, "banner").await.unwrap(),
            Some(json!(""))
        );
        sign_out(&client).await;
    });
}

#[test]
fn a_current_user_role_group_shows_for_users_with_that_role_only() {
    run("acf_post_rules_role", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        let (_, editor) = user(&db, "edna", "editor").await;
        sign_in(&client, &admin).await;
        let key = group_with_rule(
            &client,
            &db,
            "Editorial",
            "Desk",
            Some("post"),
            "current_user_role",
            "editor",
        )
        .await;
        // The administrator is no editor: the box is not on the form, and a save does not store
        // the field.
        assert!(!shows(&client, "/mc-admin/post/new", "Editorial", &key).await);
        let id = new_post(
            &client,
            "post",
            &[
                ("title", "Shared"),
                ("status", "draft"),
                (input(&key).as_str(), "Admin desk"),
            ],
        )
        .await;
        assert_eq!(get_post_meta(&db, id, "desk").await.unwrap(), None);
        let uri = format!("/mc-admin/post/{id}/edit");
        assert!(!shows(&client, &uri, "Editorial", &key).await);
        sign_out(&client).await;

        // The editor sees it on the same post and saves it (the administrator's post lock,
        // which the A6 lock screen would show, is released first).
        delete_post_meta(&db, id, "_edit_lock").await.unwrap();
        sign_in(&client, &editor).await;
        assert!(shows(&client, &uri, "Editorial", &key).await);
        let (status, body) = send(
            &client,
            &format!("/mc-admin/post/{id}"),
            &[
                ("title", "Shared"),
                ("status", "draft"),
                (input(&key).as_str(), "Culture"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther, "{body}");
        assert_eq!(
            get_post_meta(&db, id, "desk").await.unwrap(),
            Some(json!("Culture"))
        );
        let (_, html) = get(&client, &uri).await;
        assert!(html.contains("value=\"Culture\""), "{html}");
        sign_out(&client).await;
    });
}
