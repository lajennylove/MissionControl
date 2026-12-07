//! A category saved on a post while the server runs is a choice of the New Post form's
//! Categories checklist at once, without a restart (browser E2E, docs/mc-c34-e2e.md). Saving
//! the same name again, in any case, ticks the existing row and creates no second term.

mod admin_support;

use admin_support::{get, location, post, run, sign_in, token, user};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;

/// The id of the category named `name`, read from the database.
async fn category_id(db: &Database, name: &str) -> Option<i64> {
    let rows: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT t.id FROM terms t INNER JOIN term_taxonomy tt ON tt.term_id = t.id \
         WHERE tt.taxonomy = 'category' AND t.name = ?",
        &[name.into()],
    )
    .await
    .expect("reads the categories");
    rows.first().map(|(id,)| *id)
}

/// The number of category terms named `name`, compared without case.
async fn category_count(db: &Database, name: &str) -> usize {
    let rows: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT t.id FROM terms t INNER JOIN term_taxonomy tt ON tt.term_id = t.id \
         WHERE tt.taxonomy = 'category' AND LOWER(t.name) = LOWER(?)",
        &[name.into()],
    )
    .await
    .expect("reads the categories");
    rows.len()
}

/// Saves a new post with `fields` on the New Post form; the form's token comes from `client`.
async fn save_post(client: &Client, fields: &[(&str, &str)]) {
    let csrf = token(client).await;
    let mut all = vec![("_token", csrf.as_str())];
    all.extend_from_slice(fields);
    let response = post(client, "/mc-admin/post", &all).await;
    assert_eq!(response.status(), Status::SeeOther, "creates the post");
    let _ = location(&response);
}

#[test]
fn a_category_saved_on_a_post_is_a_choice_of_the_next_new_post_form() {
    run("categories_live", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;

        // The first post creates NEWS through the Add New Category text field.
        let (_, before) = get(&client, "/mc-admin/post/new").await;
        assert!(!before.contains(">NEWS</option>"), "{before}");
        save_post(
            &client,
            &[
                ("title", "A news post"),
                ("tax_category[]", ""),
                ("new_category", "NEWS"),
            ],
        )
        .await;
        let id = category_id(&db, "NEWS").await.expect("NEWS is saved");

        // The next New Post form lists NEWS, with no restart of the server.
        let (status, html) = get(&client, "/mc-admin/post/new").await;
        assert_eq!(status, Status::Ok);
        assert!(
            html.contains(&format!("value=\"{id}\"")) && html.contains(">NEWS</option>"),
            "the new form lists the runtime category: {html}"
        );

        // Typing "news" again ticks the existing row and creates no second term.
        let id_text = id.to_string();
        save_post(
            &client,
            &[
                ("title", "Another news post"),
                ("tax_category[]", &id_text),
                ("new_category", "news"),
            ],
        )
        .await;
        assert_eq!(category_count(&db, "NEWS").await, 1, "no duplicate term");
    });
}
