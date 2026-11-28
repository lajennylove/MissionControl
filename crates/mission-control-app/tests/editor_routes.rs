//! The routes the editor's script calls. Ignite's panel registers its resource slugs once per
//! process, so this flow has its own test binary (see `editor_fixes.rs` for the other panel flow).

mod admin_support;

use admin_support::{get, new_post, post, run, sign_in, sign_out, token, user};
use mission_control_core::content::{Post, set_option};
use orbit_orm::Model;
use rocket::http::Status;
use serde_json::{Value, json};

/// The routes the editor's script calls, as a signed-in administrator
/// and as a visitor, and the preview of a draft on the public site.
#[test]
fn the_editor_routes_answer_the_user_who_may_edit_the_post() {
    run("editor_fixes_routes", |client, db| async move {
        let (admin_id, admin) = user(&db, "ada", "administrator").await;
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        sign_in(&client, &admin).await;
        let id = new_post(
            &client,
            "post",
            &[("title", "Route Draft"), ("status", "draft")],
        )
        .await;

        // The context of a new post: the user, and (here) no defaults.
        let (status, body) = get(
            &client,
            "/mc-admin/admin-ajax?action=mc-editor-context&post_type=post",
        )
        .await;
        assert_eq!(status, Status::Ok, "{body}");
        let context: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(context["user"]["id"], admin_id);
        assert!(context.get("post").is_none(), "{body}");

        // The context of the draft: its preview, the Permalink line, and its revisions.
        let (status, body) = get(
            &client,
            &format!("/mc-admin/admin-ajax?action=mc-editor-context&post_type=post&post={id}"),
        )
        .await;
        assert_eq!(status, Status::Ok, "{body}");
        let context: Value = serde_json::from_str(&body).unwrap();
        let details = &context["post"];
        assert_eq!(details["status"], "draft");
        assert_eq!(details["preview_url"], format!("/?p={id}&preview=true"));
        let html = details["permalink_html"].as_str().unwrap();
        assert!(html.contains("edit-slug"), "{html}");
        assert!(details["revisions"].is_array(), "{body}");

        // The revision action answers on the same address: the editor's own JSON answer for a
        // revision that is not there, never a redirect or the media route's 400.
        let (status, body) = get(
            &client,
            &format!("/mc-admin/admin-ajax?action=get-revision&post={id}&revision=999999"),
        )
        .await;
        assert_eq!(status, Status::NotFound, "{body}");
        assert!(serde_json::from_str::<Value>(&body).is_ok(), "{body}");

        // The slug endpoint answers the line for the new slug, and saves nothing.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/admin-ajax?action=sample-permalink",
            &[
                ("_token", &csrf),
                ("post_id", &id.to_string()),
                ("new_slug", "A New Slug"),
                ("new_title", "Route Draft"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let line = response.into_string().await.unwrap_or_default();
        assert!(
            line.contains("<span id=\"editable-post-name-full\">a-new-slug</span>"),
            "{line}"
        );
        let stored = Post::query().find(&*db, id).await.unwrap().unwrap();
        assert_ne!(stored.slug, "a-new-slug");

        // The preview: the draft for the user who may edit it, a 404 for a visitor.
        let (status, html) = get(&client, &format!("/?p={id}&preview=true")).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(html.contains("Route Draft"), "{html}");
        sign_out(&client).await;
        let (status, html) = get(&client, &format!("/?p={id}&preview=true")).await;
        assert_eq!(status, Status::NotFound, "{html}");
        let (status, _) = get(
            &client,
            &format!("/mc-admin/admin-ajax?action=mc-editor-context&post_type=post&post={id}"),
        )
        .await;
        assert_ne!(status, Status::Ok);
    });
}
