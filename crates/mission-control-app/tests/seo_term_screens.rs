//! The SEO check script belongs to the post editor only. WordPress's term screens
//! (`/mc-admin/<taxonomy>/new` and `/edit`) are not post screens: the check asks
//! `admin-ajax?action=mc-seo-check` about a post type, and a taxonomy key such as `genre` is none,
//! so the request answered 404 (about ten times a screen in the browser console). The pages of a
//! custom taxonomy must not load the script; the post type screens still do.

mod admin_support;

use admin_support::{get, location, new_post, post, run, sign_in, token, user};
use mission_control_core::content::{Taxonomy, Term};
use rocket::http::Status;
use rocket::local::asynchronous::Client;

/// Posts `fields` to `uri` with the session's form token: the status and the redirect.
async fn send(client: &Client, uri: &str, fields: &[(&str, &str)]) -> (Status, String) {
    let csrf = token(client).await;
    let mut all = vec![("_token", csrf.as_str())];
    all.extend_from_slice(fields);
    let response = post(client, uri, &all).await;
    (response.status(), location(&response))
}

#[test]
fn a_custom_taxonomy_screen_does_not_load_the_post_editors_seo_check() {
    run("seo_term_screens", |client, db| async move {
        let (_, admin) = user(&db, "termseo", "administrator").await;
        sign_in(&client, &admin).await;
        let (status, _) = send(
            &client,
            "/mc-admin/post-types",
            &[
                ("plural_label", "Books"),
                ("singular_label", "Book"),
                ("key", "book"),
                ("public", "on"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther);
        let (status, _) = send(
            &client,
            "/mc-admin/taxonomies",
            &[
                ("plural_label", "Genres"),
                ("singular_label", "Genre"),
                ("key", "genre"),
                ("post_types[]", "book"),
                ("public", "on"),
            ],
        )
        .await;
        assert_eq!(status, Status::SeeOther);
        let (status, _) = send(&client, "/mc-admin/genre", &[("name", "Fantasy")]).await;
        assert_eq!(status, Status::SeeOther);
        let term = Term::find_by_slug(
            &db,
            &Taxonomy::new("genre", true, vec!["book".to_owned()]),
            "fantasy",
        )
        .await
        .unwrap()
        .expect("the term exists");

        for uri in [
            "/mc-admin/genre/new".to_owned(),
            format!("/mc-admin/genre/{}/edit", term.term_id),
            "/mc-admin/category/new".to_owned(),
            "/mc-admin/post_tag/new".to_owned(),
        ] {
            let (status, html) = get(&client, &uri).await;
            assert_eq!(status, Status::Ok, "{uri}: {html}");
            assert!(
                !html.contains("/js/seo-check.js"),
                "{uri} loads the post editor's SEO check"
            );
        }

        // The post type screens keep the check.
        let id = new_post(&client, "book", &[("title", "Dune")]).await;
        for uri in [
            "/mc-admin/book/new".to_owned(),
            format!("/mc-admin/book/{id}/edit"),
            "/mc-admin/post/new".to_owned(),
        ] {
            let (status, html) = get(&client, &uri).await;
            assert_eq!(status, Status::Ok, "{uri}: {html}");
            assert!(html.contains("/js/seo-check.js"), "{uri} has no SEO check");
        }
    });
}
