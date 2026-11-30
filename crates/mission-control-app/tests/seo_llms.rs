//! llms.txt (SEOPress PRO feature 21, task MC-T17): `/llms.txt` serves the text saved on SEO >
//! llms.txt, or, until one is saved, a default that names the site and lists its published
//! posts as Markdown links, as the llms.txt convention asks. The text is served as plain text.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
use mission_control_core::content::set_option;
use mission_control_core::seo::llms::OPTION;
use rocket::http::Status;
use seo_support::Site;
use serde_json::json;

#[rocket::async_test]
async fn the_default_names_the_site_and_lists_its_published_posts() {
    let site = Site::new().await;
    site.option("blogname", json!("Example Site")).await;
    site.option("blogdescription", json!("Notes on building sites"))
        .await;
    site.post("post", "Hello World", "hello-world", 1).await;
    let client = site.client(Vec::new()).await;

    let response = client.get("/llms.txt").dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    let kind = response
        .content_type()
        .map(|t| t.to_string())
        .unwrap_or_default();
    assert!(kind.starts_with("text/plain"), "{kind}");
    let text = response.into_string().await.unwrap();
    assert!(text.starts_with("# Example Site\n"), "{text}");
    assert!(text.contains("> Notes on building sites"), "{text}");
    assert!(text.contains("## Posts"), "{text}");
    assert!(
        text.contains("- [Hello World](https://example.test/hello-world/)"),
        "{text}"
    );
}

#[rocket::async_test]
async fn saved_text_is_served_exactly_as_written() {
    let site = Site::new().await;
    let saved =
        "# Custom\n\n> Written by hand.\n\n## Docs\n\n- [Guide](https://example.test/guide)\n";
    set_option(site.db(), OPTION, &json!({"text": saved}))
        .await
        .unwrap();
    let client = site.client(Vec::new()).await;
    let response = client.get("/llms.txt").dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(response.into_string().await.unwrap(), saved);
}

#[test]
fn the_screen_saves_the_text_that_the_file_serves() {
    run("seo_llms_screen", |client, db| async move {
        let (_, admin) = user(&db, "llmsscreen", "administrator").await;
        sign_in(&client, &admin).await;
        choose_theme(&client, "ignite").await;
        let (status, html) = admin_get(&client, "/mc-admin/seo-llms/1/edit").await;
        assert_eq!(status, Status::Ok, "{html}");
        for name in ["text", "preview"] {
            assert!(
                html.contains(&format!("data-ignite-field=\"{name}\"")),
                "{name}"
            );
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-llms/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("text", "# Screen\n\n> Saved on the screen.\n"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let served = client.get("/llms.txt").dispatch().await;
        assert_eq!(
            served.into_string().await.unwrap(),
            "# Screen\n\n> Saved on the screen.\n"
        );
    });
}
