//! AI SEO (SEOPress PRO's AI features, feature 1): titles and meta descriptions for posts, written
//! by one of five providers (OpenAI, Google Gemini, Anthropic Claude, MistralAI, DeepSeek).
//!
//! Each provider has its own request and answer shape, read here from its documented chat API:
//! OpenAI, MistralAI and DeepSeek share the chat-completions shape (`Authorization: Bearer`),
//! Anthropic has `/v1/messages` (`x-api-key`), and Gemini has `generateContent` (`x-goog-api-key`).
//! The key of each provider is sealed in the database with the site secret ([`crate::secrets`]),
//! as the Mail plugin seals its keys, and is read only to make a request. An error keeps no
//! address and no key.
//!
//! The answer is asked for as two lines, `TITLE:` and `DESCRIPTION:`, which [`parse_answer`]
//! reads. The bulk fill writes a post's SEO title and description only where they are empty, so
//! a hand-written one is never replaced.

use std::time::Duration;

use orbit_orm::{Database, Error, Model};
use serde_json::{Value as Json, json};

use crate::content::{MetaError, Post, get_option, get_post_meta, set_option, set_post_meta};
use crate::secrets;
use crate::seo::meta;
use crate::text::strip_all_tags;

/// The provider of the AI features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// OpenAI (chat completions).
    OpenAi,
    /// Google Gemini (generateContent).
    Gemini,
    /// Anthropic Claude (messages).
    Claude,
    /// MistralAI (chat completions).
    Mistral,
    /// DeepSeek (chat completions).
    DeepSeek,
}

impl Provider {
    /// Every provider, in the order the screen lists them.
    pub const ALL: [Self; 5] = [
        Self::OpenAi,
        Self::Gemini,
        Self::Claude,
        Self::Mistral,
        Self::DeepSeek,
    ];

    /// The value stored for the provider.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Gemini => "gemini",
            Self::Claude => "claude",
            Self::Mistral => "mistral",
            Self::DeepSeek => "deepseek",
        }
    }

    /// The provider's name, as the screen shows it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Google Gemini",
            Self::Claude => "Anthropic Claude",
            Self::Mistral => "MistralAI",
            Self::DeepSeek => "DeepSeek",
        }
    }

    /// The provider with `slug`.
    pub fn parse(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.slug() == slug.trim())
    }

    /// The API's address, without a path.
    pub const fn default_endpoint(self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com",
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Claude => "https://api.anthropic.com",
            Self::Mistral => "https://api.mistral.ai",
            Self::DeepSeek => "https://api.deepseek.com",
        }
    }

    /// The model used when none is chosen.
    pub const fn default_model(self) -> &'static str {
        match self {
            Self::OpenAi => "gpt-4o-mini",
            Self::Gemini => "gemini-2.0-flash",
            Self::Claude => "claude-3-5-haiku-latest",
            Self::Mistral => "mistral-small-latest",
            Self::DeepSeek => "deepseek-chat",
        }
    }
}

/// The option that holds a provider's sealed key.
pub fn key_option(provider: Provider) -> String {
    format!("mc_seo_ai_key_{}", provider.slug())
}

/// A request to a provider: the address, the headers and the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The full address of the request.
    pub url: String,
    /// The headers, with the key in its provider's header.
    pub headers: Vec<(&'static str, String)>,
    /// The JSON body.
    pub body: Json,
}

/// The request `provider` takes for `prompt`.
pub fn request_for(
    provider: Provider,
    base: &str,
    model: &str,
    key: &str,
    prompt: &str,
) -> Request {
    let base = base.trim_end_matches('/');
    match provider {
        Provider::OpenAi | Provider::Mistral => Request {
            url: format!("{base}/v1/chat/completions"),
            headers: vec![("Authorization", format!("Bearer {key}"))],
            body: json!({"model": model, "messages": [{"role": "user", "content": prompt}]}),
        },
        Provider::DeepSeek => Request {
            url: format!("{base}/chat/completions"),
            headers: vec![("Authorization", format!("Bearer {key}"))],
            body: json!({"model": model, "messages": [{"role": "user", "content": prompt}]}),
        },
        Provider::Claude => Request {
            url: format!("{base}/v1/messages"),
            headers: vec![
                ("x-api-key", key.to_owned()),
                ("anthropic-version", "2023-06-01".to_owned()),
            ],
            body: json!({"model": model, "max_tokens": 400, "messages": [{"role": "user", "content": prompt}]}),
        },
        Provider::Gemini => Request {
            url: format!("{base}/v1beta/models/{model}:generateContent"),
            headers: vec![("x-goog-api-key", key.to_owned())],
            body: json!({"contents": [{"parts": [{"text": prompt}]}]}),
        },
    }
}

/// The text of a provider's answer. A refusal the API gives is its message.
///
/// # Errors
///
/// The refusal, or that the answer has no text.
pub fn parse_response(provider: Provider, body: &str) -> Result<String, String> {
    let json: Json = serde_json::from_str(body)
        .map_err(|_| "the provider did not answer with JSON".to_owned())?;
    if let Some(message) = json.pointer("/error/message").and_then(Json::as_str) {
        return Err(format!("the provider refused the request: {message}"));
    }
    let text = match provider {
        Provider::OpenAi | Provider::Mistral | Provider::DeepSeek => json
            .pointer("/choices/0/message/content")
            .and_then(Json::as_str)
            .map(str::to_owned),
        Provider::Claude => json.get("content").and_then(Json::as_array).map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Json::as_str))
                .collect::<Vec<_>>()
                .join("")
        }),
        Provider::Gemini => json
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(Json::as_str)
            .map(str::to_owned),
    };
    text.filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "the provider's answer has no text".to_owned())
}

/// The prompt that asks for a title and a description of a page.
pub fn prompt_for(title: &str, text: &str) -> String {
    let text: String = text.chars().take(2000).collect();
    format!(
        "Write an SEO title (at most 60 characters) and a meta description (at most 160 characters) \
         for this page. Reply with exactly two lines: TITLE: ... and DESCRIPTION: ...\n\n\
         Page title: {title}\n\nPage text:\n{text}"
    )
}

/// A title and a description written for a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// The SEO title.
    pub title: String,
    /// The meta description.
    pub description: String,
}

/// Reads the `TITLE:` and `DESCRIPTION:` lines of an answer.
///
/// # Errors
///
/// The answer has no title or no description.
pub fn parse_answer(answer: &str) -> Result<Generated, String> {
    let mut title = None;
    let mut description = None;
    for line in answer.lines() {
        let line = line.trim().trim_start_matches(['*', '-', ' ']);
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("title:") {
            title = Some(
                line[line.len() - rest.len()..]
                    .trim_matches(['*', ' '])
                    .to_owned(),
            );
        } else if let Some(rest) = lower.strip_prefix("description:") {
            description = Some(
                line[line.len() - rest.len()..]
                    .trim_matches(['*', ' '])
                    .to_owned(),
            );
        }
    }
    match (title, description) {
        (Some(t), Some(d)) if !t.is_empty() && !d.is_empty() => Ok(Generated {
            title: t,
            description: d,
        }),
        _ => Err("the answer has no TITLE and DESCRIPTION lines".to_owned()),
    }
}

/// Sends `request` and returns the provider's answer text; the blocking request runs on a thread
/// of its own. Errors keep no address (the key may be in the request).
///
/// # Errors
///
/// The request failed or the answer is not valid.
pub async fn complete(
    provider: Provider,
    base: &str,
    model: &str,
    key: &str,
    prompt: &str,
) -> Result<String, String> {
    let request = request_for(provider, base, model, key, prompt);
    let answer = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| e.without_url().to_string())?;
        let mut builder = client
            .post(&request.url)
            .header("Content-Type", "application/json")
            .body(request.body.to_string());
        for (name, value) in &request.headers {
            builder = builder.header(*name, value.as_str());
        }
        let response = builder
            .send()
            .map_err(|e| format!("the provider could not be reached: {}", e.without_url()))?;
        response
            .text()
            .map_err(|e| format!("the provider did not answer: {}", e.without_url()))
    })
    .await
    .map_err(|e| e.to_string())??;
    parse_response(provider, &answer)
}

/// Writes a title and a description for post `post_id` with `provider`, and returns them. Nothing
/// is saved; the bulk fill saves.
///
/// # Errors
///
/// The post does not exist, the request failed, or the answer has no title and description.
pub async fn generate_for_post(
    db: &Database,
    provider: Provider,
    base: &str,
    model: &str,
    key: &str,
    post_id: i64,
) -> Result<Generated, String> {
    let post = Post::query()
        .where_in(Post::PRIMARY_KEY, vec![post_id])
        .get(db)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or_else(|| "the post does not exist".to_owned())?;
    let prompt = prompt_for(&post.title, &strip_all_tags(&post.content));
    let answer = complete(provider, base, model, key, &prompt).await?;
    parse_answer(&answer)
}

/// The result of a bulk fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BulkReport {
    /// Posts that got a title or a description.
    pub filled: usize,
    /// Posts that already had both, so were left as they are.
    pub skipped: usize,
    /// Posts the provider did not write for (their reason is in the log).
    pub failed: usize,
}

/// Fills the empty SEO title and description of each post in `ids`. A post with both set is
/// skipped; a field that is set is never replaced.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn bulk_fill(
    db: &Database,
    provider: Provider,
    base: &str,
    model: &str,
    key: &str,
    ids: &[i64],
) -> Result<BulkReport, String> {
    let mut report = BulkReport::default();
    for &id in ids {
        let title = meta_text(db, id, meta::TITLE)
            .await
            .map_err(|e| e.to_string())?;
        let description = meta_text(db, id, meta::DESCRIPTION)
            .await
            .map_err(|e| e.to_string())?;
        if !title.is_empty() && !description.is_empty() {
            report.skipped += 1;
            continue;
        }
        let generated = match generate_for_post(db, provider, base, model, key, id).await {
            Ok(g) => g,
            Err(reason) => {
                log::error!("AI SEO could not write post {id}: {reason}");
                report.failed += 1;
                continue;
            }
        };
        if title.is_empty() {
            set_post_meta(db, id, meta::TITLE, &json!(generated.title))
                .await
                .map_err(|e| e.to_string())?;
        }
        if description.is_empty() {
            set_post_meta(db, id, meta::DESCRIPTION, &json!(generated.description))
                .await
                .map_err(|e| e.to_string())?;
        }
        report.filled += 1;
    }
    Ok(report)
}

async fn meta_text(db: &Database, post_id: i64, key: &str) -> Result<String, Error> {
    match get_post_meta(db, post_id, key).await {
        Ok(value) => Ok(value
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()),
        Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// Saves a provider's key, sealed with `site_secret`.
///
/// # Errors
///
/// No site secret is set, or the key cannot be sealed or stored.
pub async fn save_key(
    db: &Database,
    provider: Provider,
    key: &str,
    site_secret: &str,
) -> Result<(), String> {
    if site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the key cannot be saved".to_owned(),
        );
    }
    let sealed = secrets::seal(site_secret, key.trim())
        .map_err(|_| "the key could not be sealed".to_owned())?;
    set_option(db, &key_option(provider), &json!(sealed))
        .await
        .map_err(|_| "the key could not be stored".to_owned())
}

/// A provider's saved key, opened with `site_secret`; `None` when none is saved.
///
/// # Errors
///
/// The stored key does not open with the site secret.
pub async fn read_key(
    db: &Database,
    provider: Provider,
    site_secret: &str,
) -> Result<Option<String>, String> {
    let stored = match get_option(db, &key_option(provider)).await {
        Ok(Some(Json::String(stored))) if !stored.is_empty() => stored,
        _ => return Ok(None),
    };
    secrets::reveal(&stored, site_secret)
        .map(|plain| (!plain.is_empty()).then_some(plain))
        .map_err(|_| "the saved key does not open with the site secret".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_provider_has_its_own_auth_header_and_shape() {
        let key = "k-1";
        let openai = request_for(Provider::OpenAi, "https://x.test/", "m", key, "p");
        assert_eq!(openai.url, "https://x.test/v1/chat/completions");
        assert_eq!(
            openai.headers,
            vec![("Authorization", "Bearer k-1".to_owned())]
        );
        let claude = request_for(Provider::Claude, "https://x.test", "m", key, "p");
        assert!(claude.headers.contains(&("x-api-key", "k-1".to_owned())));
        assert_eq!(claude.body["max_tokens"], 400);
        let gemini = request_for(Provider::Gemini, "https://x.test", "gem", key, "p");
        assert_eq!(
            gemini.url,
            "https://x.test/v1beta/models/gem:generateContent"
        );
        assert!(
            gemini
                .headers
                .contains(&("x-goog-api-key", "k-1".to_owned()))
        );
        let deepseek = request_for(Provider::DeepSeek, "https://x.test", "m", key, "p");
        assert_eq!(deepseek.url, "https://x.test/chat/completions");
    }

    #[test]
    fn answers_are_read_per_provider_and_refusals_are_named() {
        assert_eq!(
            parse_response(
                Provider::Gemini,
                r#"{"candidates":[{"content":{"parts":[{"text":"hi"}]}}]}"#
            ),
            Ok("hi".to_owned())
        );
        assert_eq!(
            parse_response(
                Provider::Claude,
                r#"{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}"#
            ),
            Ok("ab".to_owned())
        );
        assert_eq!(
            parse_response(Provider::Mistral, r#"{"error":{"message":"Quota"}}"#),
            Err("the provider refused the request: Quota".to_owned())
        );
    }

    #[test]
    fn the_title_and_description_lines_are_read_whatever_the_case() {
        let got = parse_answer("**TITLE:** A Title\nDescription: A description.").unwrap();
        assert_eq!(got.title, "A Title");
        assert_eq!(got.description, "A description.");
        assert!(parse_answer("TITLE: only").is_err());
    }

    #[test]
    fn providers_parse_their_slugs() {
        assert_eq!(Provider::parse("deepseek"), Some(Provider::DeepSeek));
        assert_eq!(Provider::parse("cohere"), None);
    }
}
