//! SendGrid's mail API v3 (MC-T49): `POST https://api.sendgrid.com/v3/mail/send`, bearer key.
//! The EU region uses `api.eu.sendgrid.com` (`SENDGRID_REGION=eu`). The answer is `202` with the
//! id in `X-Message-Id`.

use serde_json::{Value, json};

use super::{headers_object, named, named_list};
use crate::api::{call, check_status, env_value, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "SendGrid";

/// The settings this transport reads.
pub struct Config {
    /// The API key (`SENDGRID_API_KEY`).
    pub api_key: String,
    /// The API host: `api.sendgrid.com`, or `api.eu.sendgrid.com` for `SENDGRID_REGION=eu`.
    pub host: &'static str,
}

impl Config {
    /// Reads the key and the region.
    ///
    /// # Errors
    ///
    /// `SENDGRID_API_KEY` is not set, or `SENDGRID_REGION` is not `us` or `eu`.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let host = match env_value(env, "SENDGRID_REGION").map(|r| r.to_ascii_lowercase()) {
            None => "api.sendgrid.com",
            Some(r) if r == "us" => "api.sendgrid.com",
            Some(r) if r == "eu" => "api.eu.sendgrid.com",
            Some(_) => return Err("SENDGRID_REGION must be us or eu".to_owned()),
        };
        Ok(Self {
            api_key: required(env, "SENDGRID_API_KEY", PROVIDER)?,
            host,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

/// The request for `message`. One personalization holds every recipient; the Reply-To is its own
/// field (SendGrid does not take it as a header); the text part comes before the HTML part.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let mut personalization = json!({"to": named_list(&message.to)});
    if !message.cc.is_empty() {
        personalization["cc"] = Value::Array(named_list(&message.cc));
    }
    if !message.bcc.is_empty() {
        personalization["bcc"] = Value::Array(named_list(&message.bcc));
    }
    let mut body = json!({
        "personalizations": [personalization],
        "from": named(&message.from),
        "subject": message.subject,
    });
    let mut content = Vec::new();
    if let Some(text) = &message.text {
        content.push(json!({"type": "text/plain", "value": text}));
    }
    if let Some(html) = &message.html {
        content.push(json!({"type": "text/html", "value": html}));
    }
    body["content"] = Value::Array(content);
    if let Some(reply) = &message.reply_to {
        body["reply_to"] = named(reply);
    }
    if !message.headers.is_empty() {
        body["headers"] = headers_object(&message.headers);
    }
    if !message.attachments.is_empty() {
        body["attachments"] = Value::Array(message.attachments.iter().map(|a| json!({"content": a.data, "filename": a.name, "type": a.content_type, "disposition": "attachment"})).collect());
    }
    json_post(
        &format!("https://{}/v3/mail/send", config.host),
        vec![("Authorization".into(), format!("Bearer {}", config.api_key))],
        &body,
    )
}

/// The message id from `X-Message-Id`, or `accepted` when the header is missing.
///
/// # Errors
///
/// The status is not 202.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[202], &config.secrets())?;
    Ok(response
        .header("X-Message-Id")
        .unwrap_or("accepted")
        .to_owned())
}

/// Sends `message_json` through SendGrid.
///
/// # Errors
///
/// See [`Config::from_env`], [`read`], and the host's error.
pub fn send(
    message_json: &str,
    env: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let message = Message::from_json(message_json)?;
    let config = Config::from_env(env)?;
    let response = call(http, build(&message, &config), &config.secrets())?;
    read(&response, &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(region: &str) -> Config {
        Config {
            api_key: "SG.key-49".into(),
            host: if region == "eu" {
                "api.eu.sendgrid.com"
            } else {
                "api.sendgrid.com"
            },
        }
    }

    #[test]
    fn the_eu_region_has_its_own_host_and_the_text_comes_first() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"subject":"Hi","text":"t","html":"<p>h</p>","headers":[["Reply-To","help@example.test"]]}"#,
        )
        .unwrap();
        let request = build(&message, &config("eu"));
        assert_eq!(request.url, "https://api.eu.sendgrid.com/v3/mail/send");
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["content"][0]["type"], "text/plain");
        assert_eq!(body["content"][1]["type"], "text/html");
        assert_eq!(body["reply_to"]["email"], "help@example.test");
        assert_eq!(
            body["personalizations"][0]["to"][0]["email"],
            "ada@example.test"
        );
        assert!(body["headers"].get("Reply-To").is_none());
    }

    #[test]
    fn the_region_must_be_us_or_eu() {
        let env = |name: &str| match name {
            "SENDGRID_API_KEY" => Some("SG.key-49".into()),
            "SENDGRID_REGION" => Some("mars".into()),
            _ => None,
        };
        assert!(matches!(Config::from_env(&env), Err(e) if e.contains("SENDGRID_REGION")));
    }

    #[test]
    fn a_202_gives_the_message_id_and_a_refusal_hides_the_key() {
        let ok = HttpResponse {
            status: 202,
            headers: vec![("X-Message-Id".into(), "sg-49".into())],
            body: String::new(),
        };
        assert_eq!(read(&ok, &config("us")).unwrap(), "sg-49");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"errors":[{"message":"bad SG.key-49"}]}"#.into(),
        };
        assert!(
            !read(&refused, &config("us"))
                .unwrap_err()
                .contains("SG.key-49")
        );
    }
}
