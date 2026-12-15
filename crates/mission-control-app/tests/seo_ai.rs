//! AI SEO (SEOPress PRO feature 1, task MC-T17e): titles and descriptions for posts from one of
//! five providers (OpenAI, Google Gemini, Anthropic Claude, MistralAI, DeepSeek), the key of each
//! sealed in the database with the site secret, and the bulk fill that writes only empty SEO
//! fields. The providers answer from local fake endpoints here; the owner tests them with real
//! keys later.

mod admin_support;
mod seo_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use mission_control_core::content::{NewPost, Post, PostStatus, get_post_meta, set_post_meta};
use mission_control_core::seo::ai::{self, Provider};
use mission_control_core::seo::meta;
use seo_support::Site;
use serde_json::json;

/// A local server that answers every request with `body` and records each request's head and
/// body. Returns its base address and the records.
fn fake_provider(body: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut head = String::new();
            let mut length = 0_usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    head.push_str(&line);
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let mut payload = vec![0_u8; length];
            let _ = reader.read_exact(&mut payload);
            records
                .lock()
                .expect("records")
                .push(format!("{head}\n{}", String::from_utf8_lossy(&payload)));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://{address}"), seen)
}

const ANSWER: &str =
    "TITLE: Rust Toolchains Explained\nDESCRIPTION: A short guide to installing Rust toolchains.";

fn canned(provider: Provider) -> String {
    match provider {
        Provider::OpenAi | Provider::Mistral | Provider::DeepSeek => {
            json!({"choices": [{"message": {"role": "assistant", "content": ANSWER}}]}).to_string()
        }
        Provider::Claude => json!({"content": [{"type": "text", "text": ANSWER}]}).to_string(),
        Provider::Gemini => {
            json!({"candidates": [{"content": {"parts": [{"text": ANSWER}]}}]}).to_string()
        }
    }
}

#[rocket::async_test]
async fn each_provider_answers_with_a_title_and_a_description_and_gets_its_key() {
    let site = Site::new().await;
    let post = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "Rust Toolchains".to_owned(),
            slug: "rust-toolchains".to_owned(),
            content: "<p>Installing the rust toolchains is quick.</p>".to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    let key = "sk-test-key-9876";
    for provider in Provider::ALL {
        let (base, seen) = fake_provider(canned(provider));
        let generated = ai::generate_for_post(
            site.db(),
            provider,
            &base,
            provider.default_model(),
            key,
            post.id,
        )
        .await
        .unwrap_or_else(|e| panic!("{}: {e}", provider.slug()));
        assert_eq!(
            generated.title,
            "Rust Toolchains Explained",
            "{}",
            provider.slug()
        );
        assert_eq!(
            generated.description,
            "A short guide to installing Rust toolchains.",
            "{}",
            provider.slug()
        );
        let request = seen.lock().unwrap()[0].clone();
        assert!(
            request.contains(key),
            "{}: the key is sent",
            provider.slug()
        );
        assert!(
            request.contains(&provider.default_model().to_owned()),
            "{}: the model is named",
            provider.slug()
        );
    }
}

#[rocket::async_test]
async fn keys_are_sealed_and_open_only_with_the_site_secret() {
    let site = Site::new().await;
    ai::save_key(
        site.db(),
        Provider::Claude,
        "sk-ant-secret-5678",
        "test-only-site-secret",
    )
    .await
    .unwrap();
    let stored =
        mission_control_core::content::get_option(site.db(), &ai::key_option(Provider::Claude))
            .await
            .unwrap()
            .unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(stored.starts_with("enc:v1:") && !stored.contains("secret-5678"));
    assert_eq!(
        ai::read_key(site.db(), Provider::Claude, "test-only-site-secret")
            .await
            .unwrap(),
        Some("sk-ant-secret-5678".to_owned())
    );
    assert!(
        ai::save_key(site.db(), Provider::OpenAi, "sk-x", "")
            .await
            .is_err()
    );
}

#[rocket::async_test]
async fn the_bulk_fill_writes_only_the_empty_seo_fields() {
    let site = Site::new().await;
    let empty = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "Empty Fields".to_owned(),
            slug: "empty-fields".to_owned(),
            content: "<p>Body.</p>".to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    let set = Post::create(
        site.db(),
        NewPost {
            status: PostStatus::Publish,
            title: "Set Fields".to_owned(),
            slug: "set-fields".to_owned(),
            content: "<p>Body.</p>".to_owned(),
            ..NewPost::new(site.author, "post")
        },
    )
    .await
    .unwrap();
    set_post_meta(site.db(), set.id, meta::TITLE, &json!("Written By Hand"))
        .await
        .unwrap();
    set_post_meta(
        site.db(),
        set.id,
        meta::DESCRIPTION,
        &json!("Also by hand."),
    )
    .await
    .unwrap();
    let (base, _seen) = fake_provider(canned(Provider::OpenAi));
    let report = ai::bulk_fill(
        site.db(),
        Provider::OpenAi,
        &base,
        Provider::OpenAi.default_model(),
        "sk-test-key-1111",
        &[empty.id, set.id],
    )
    .await
    .unwrap();
    assert_eq!((report.filled, report.skipped), (1, 1));
    let title = get_post_meta(site.db(), empty.id, meta::TITLE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(title.as_str(), Some("Rust Toolchains Explained"));
    let kept = get_post_meta(site.db(), set.id, meta::TITLE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.as_str(), Some("Written By Hand"));
    let kept = get_post_meta(site.db(), set.id, meta::DESCRIPTION)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.as_str(), Some("Also by hand."));
}

// Release builds of Ignite refuse to start without IGNITE_SECRET_KEY, and this test needs the key
// unset. The debug run covers it, so release skips it.
#[cfg_attr(
    not(debug_assertions),
    ignore = "Ignite panics without IGNITE_SECRET_KEY in release builds; the debug run covers this"
)]
#[test]
fn the_screen_lists_the_providers_and_refuses_a_key_without_a_site_secret() {
    admin_support::run_without_site_secret("seo_ai_screen", |client, db| async move {
        let (_, admin) = admin_support::user(&db, "aiscreen", "administrator").await;
        admin_support::sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            admin_support::choose_theme(&client, theme).await;
            let (status, html) = admin_support::get(&client, "/mc-admin/seo-ai/1/edit").await;
            assert_eq!(status, rocket::http::Status::Ok, "{theme}: {html}");
            for name in [
                "provider", "model", "endpoint", "api_key", "keys", "post_ids", "run",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            for provider in Provider::ALL {
                assert!(
                    html.contains(provider.label()),
                    "{theme}: {}",
                    provider.label()
                );
            }
        }
        let csrf = admin_support::token(&client).await;
        let response = admin_support::post(
            &client,
            "/mc-admin/seo-ai/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("provider", "claude"),
                ("api_key", "sk-ant-unsealed-1234"),
            ],
        )
        .await;
        assert_ne!(
            response.status(),
            rocket::http::Status::SeeOther,
            "no key without a secret"
        );
    });
}
