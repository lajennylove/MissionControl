//! The bulk actions of the admin lists, on Ignite's bulk-action support: the Users list's "Change
//! role to ..." (WordPress's bulk `promote`), in place of per-row links, and the post lists's
//! "Move to Trash". Each list shows the bulk select and the checkbox column in both admin
//! themes (the Ignite default and the WordPress theme), and each action applies to the ticked
//! rows, one record at a time, so a refused record is reported while the others still change.
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use admin_support::{choose_theme, get, new_post, post, run, sign_in, sign_out, token, user};
use ignite_panel::authz;
use mission_control_core::content::{Post, PostStatus};
use orbit_orm::{Database, Model};
use rocket::http::Status;
use rocket::local::asynchronous::Client;

/// The admin themes the lists are checked in.
const THEMES: [&str; 2] = ["ignite", "wordpress"];

const ROLES: [&str; 5] = [
    "Administrator",
    "Editor",
    "Author",
    "Contributor",
    "Subscriber",
];

/// Posts the bulk form of the list at `/mc-admin/{slug}`: `action` on the ticked `ids`.
async fn bulk(client: &Client, slug: &str, action: &str, ids: &[i64]) -> Status {
    let csrf = token(client).await;
    let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
    let mut fields = vec![("_token", csrf.as_str()), ("bulk_action", action)];
    fields.extend(ids.iter().map(|id| ("ids[]", id.as_str())));
    let response = post(client, &format!("/mc-admin/{slug}/bulk"), &fields).await;
    let status = response.status();
    if status == Status::SeeOther {
        assert!(
            admin_support::location(&response).starts_with(&format!("/mc-admin/{slug}")),
            "back to the list"
        );
    }
    status
}

/// The list at `slug`, which shows the flash the last bulk action left.
async fn list(client: &Client, slug: &str) -> String {
    let (status, html) = get(client, &format!("/mc-admin/{slug}")).await;
    assert_eq!(status, Status::Ok, "{html}");
    html
}

/// What every bulk list shows in either theme: the form with the select and its Apply, the
/// header checkbox that selects all, and a checkbox for each of `ids`.
fn assert_bulk_markup(html: &str, theme: &str, labels: &[&str], ids: &[i64]) {
    assert!(html.contains("id=\"ig-bulk-form\""), "{theme}: {html}");
    assert!(html.contains("name=\"bulk_action\""), "{theme}: {html}");
    assert!(html.contains("Bulk actions"), "{theme}: {html}");
    assert!(html.contains("data-ig-select-all"), "{theme}: {html}");
    for label in labels {
        assert!(
            html.contains(&format!(">{label}</option>")),
            "{theme}: `{label}` in {html}"
        );
    }
    for id in ids {
        assert!(
            html.contains(&format!("name=\"ids[]\" value=\"{id}\"")),
            "{theme}: the checkbox of {id} in {html}"
        );
    }
    // Each theme's own markup: WordPress's check column, Ignite's plain cells.
    if theme == "wordpress" {
        assert!(html.contains("check-column"), "{html}");
        assert!(html.contains("bulkactions"), "{html}");
    }
}

async fn roles(db: &Database, id: i64) -> Vec<String> {
    authz::roles_of(db, id).await.expect("reads the roles")
}

async fn status_of(db: &Database, id: i64) -> PostStatus {
    Post::query()
        .find(db, id)
        .await
        .expect("reads the post")
        .expect("the post exists")
        .status
}

async fn the_users_list_has_the_bulk_select_and_no_row_role_links(client: &Client, db: &Database) {
    let (admin, email) = user(db, "ada0", "administrator").await;
    let (eve, _) = user(db, "eve0", "author").await;
    sign_in(client, &email).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let html = list(client, "users").await;
        let labels: Vec<String> = ROLES
            .iter()
            .map(|r| format!("Change role to {r}"))
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        assert_bulk_markup(&html, theme, &labels, &[admin, eve]);
        // The five actions are the select's options, with the roles' names as values.
        for role in [
            "administrator",
            "editor",
            "author",
            "contributor",
            "subscriber",
        ] {
            assert!(
                html.contains(&format!("<option value=\"role-{role}\">")),
                "{theme}: {role} in {html}"
            );
        }
        // No row has a "Change role to" link or button, and Delete stays.
        assert!(!html.contains("/actions/role-"), "{theme}: {html}");
        assert!(!html.contains(">Change role to Editor</a>"), "{theme}");
        assert!(!html.contains(">Change role to Editor</button>"), "{theme}");
        assert!(
            html.contains(&format!("/mc-admin/users/{eve}/actions/delete")),
            "{theme}"
        );
    }
    sign_out(client).await;
}

async fn a_bulk_role_change_applies_to_each_ticked_user_and_counts_them(
    client: &Client,
    db: &Database,
) {
    let (_, email) = user(db, "ada1", "administrator").await;
    let (eve, _) = user(db, "eve1", "author").await;
    let (ed, _) = user(db, "ed1", "subscriber").await;
    let (bystander, _) = user(db, "bea1", "editor").await;
    sign_in(client, &email).await;
    for (theme, role) in [("ignite", "contributor"), ("wordpress", "editor")] {
        choose_theme(client, theme).await;
        let status = bulk(client, "users", &format!("role-{role}"), &[eve, ed]).await;
        assert_eq!(status, Status::SeeOther, "{theme}");
        assert_eq!(roles(db, eve).await, [role], "{theme}");
        assert_eq!(roles(db, ed).await, [role], "{theme}");
        let html = list(client, "users").await;
        assert!(
            html.contains("Changed roles for 2 users."),
            "{theme}: {html}"
        );
    }
    // A user that was not ticked keeps their role.
    assert_eq!(roles(db, bystander).await, ["editor"]);
    sign_out(client).await;
}

async fn a_bulk_role_change_refused_for_the_current_user_is_reported_and_the_others_change(
    client: &Client,
    db: &Database,
) {
    let (ada, email) = user(db, "ada2", "administrator").await;
    let (eve, _) = user(db, "eve2", "author").await;
    sign_in(client, &email).await;
    for (theme, role) in [("ignite", "contributor"), ("wordpress", "subscriber")] {
        choose_theme(client, theme).await;
        // The roles lack `promote_users`, so the administrator may not take it from themselves.
        let status = bulk(client, "users", &format!("role-{role}"), &[ada, eve]).await;
        assert_eq!(status, Status::SeeOther, "{theme}");
        assert_eq!(roles(db, ada).await, ["administrator"], "{theme}");
        assert_eq!(roles(db, eve).await, [role], "{theme}");
        let html = list(client, "users").await;
        assert!(
            html.contains("1 of 2 records processed."),
            "{theme}: {html}"
        );
        assert!(
            html.contains("must have user editing capabilities"),
            "{theme}: {html}"
        );
        assert!(!html.contains("Changed roles for"), "{theme}: {html}");
    }
    sign_out(client).await;
}

async fn a_user_without_promote_users_is_refused_and_nothing_changes(
    client: &Client,
    db: &Database,
) {
    // A role that lists and edits users, but does not promote them.
    authz::create_role(db, "usermanager").await.unwrap();
    for capability in ["read", "list_users", "edit_users"] {
        authz::grant_permission(db, "usermanager", capability)
            .await
            .unwrap();
    }
    let (_, email) = user(db, "uma3", "usermanager").await;
    let (eve, _) = user(db, "eve3", "author").await;
    let (ed, _) = user(db, "ed3", "subscriber").await;
    sign_in(client, &email).await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let status = bulk(client, "users", "role-editor", &[eve, ed]).await;
        assert_eq!(status, Status::SeeOther, "{theme}");
        assert_eq!(roles(db, eve).await, ["author"], "{theme}");
        assert_eq!(roles(db, ed).await, ["subscriber"], "{theme}");
        let html = list(client, "users").await;
        assert!(
            html.contains("0 of 2 records processed."),
            "{theme}: {html}"
        );
        assert!(
            html.contains("you are not allowed to give users that role"),
            "{theme}: {html}"
        );
    }
    sign_out(client).await;
}

async fn the_post_lists_have_the_bulk_select_with_move_to_trash(client: &Client, db: &Database) {
    let (_, email) = user(db, "ada4", "administrator").await;
    sign_in(client, &email).await;
    let a = new_post(
        client,
        "post",
        &[("title", "Bulk A"), ("status", "publish")],
    )
    .await;
    let page = new_post(
        client,
        "page",
        &[("title", "Bulk P"), ("status", "publish")],
    )
    .await;
    for theme in THEMES {
        choose_theme(client, theme).await;
        let html = list(client, "post").await;
        assert_bulk_markup(&html, theme, &["Move to Trash"], &[a]);
        assert!(html.contains("<option value=\"trash\">"), "{theme}: {html}");
        // The row's Trash action stays.
        assert!(
            html.contains(&format!("/mc-admin/post/{a}/actions/trash")),
            "{theme}"
        );
        let html = list(client, "page").await;
        assert_bulk_markup(&html, theme, &["Move to Trash"], &[page]);
    }
    sign_out(client).await;
}

async fn move_to_trash_trashes_each_ticked_post_and_reports_one_that_is_not_trashable(
    client: &Client,
    db: &Database,
) {
    let (_, email) = user(db, "ada5", "administrator").await;
    sign_in(client, &email).await;
    for (n, theme) in THEMES.into_iter().enumerate() {
        choose_theme(client, theme).await;
        let make = |title: String| async move {
            new_post(client, "post", &[("title", &title), ("status", "publish")]).await
        };
        let first = make(format!("Trash one {n}")).await;
        let second = make(format!("Trash two {n}")).await;
        let status = bulk(client, "post", "trash", &[first, second]).await;
        assert_eq!(status, Status::SeeOther, "{theme}");
        assert_eq!(status_of(db, first).await, PostStatus::Trash, "{theme}");
        assert_eq!(status_of(db, second).await, PostStatus::Trash, "{theme}");
        let html = list(client, "post").await;
        assert!(
            html.contains("2 posts moved to the Trash."),
            "{theme}: {html}"
        );

        // A post already in the trash is not trashable (the policy refuses it, as it refuses its edit): it is reported, the other still moves.
        let third = make(format!("Trash three {n}")).await;
        let status = bulk(client, "post", "trash", &[third, first]).await;
        assert_eq!(status, Status::SeeOther, "{theme}");
        assert_eq!(status_of(db, third).await, PostStatus::Trash, "{theme}");
        let html = list(client, "post").await;
        assert!(
            html.contains("1 of 2 records processed."),
            "{theme}: {html}"
        );
        assert!(
            html.contains("You are not allowed to do this on a selected record."),
            "{theme}: {html}"
        );
        // The trashed post is restored as the row's Restore does, so the trash path is shared.
        let csrf = token(client).await;
        let response = post(
            client,
            &format!("/mc-admin/post/{first}/actions/untrash"),
            &[("_token", &csrf)],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther, "{theme}");
        drop(response);
        assert_eq!(status_of(db, first).await, PostStatus::Draft, "{theme}");
    }
    sign_out(client).await;
}

/// One app serves every section: Ignite keeps its resources in one registry for the process, so
/// the sections run in turn on one database, each with users of its own.
#[test]
fn the_bulk_actions_of_the_users_and_post_lists() {
    run("bulk_actions", |client, db| async move {
        the_users_list_has_the_bulk_select_and_no_row_role_links(&client, &db).await;
        a_bulk_role_change_applies_to_each_ticked_user_and_counts_them(&client, &db).await;
        a_bulk_role_change_refused_for_the_current_user_is_reported_and_the_others_change(
            &client, &db,
        )
        .await;
        a_user_without_promote_users_is_refused_and_nothing_changes(&client, &db).await;
        the_post_lists_have_the_bulk_select_with_move_to_trash(&client, &db).await;
        move_to_trash_trashes_each_ticked_post_and_reports_one_that_is_not_trashable(&client, &db)
            .await;
    });
}
