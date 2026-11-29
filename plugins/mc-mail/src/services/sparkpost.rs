//! SparkPost's transmissions API (MC-T49): `POST https://api.sparkpost.com/api/v1/transmissions`
//! (`api.eu.sparkpost.com` for `SPARKPOST_REGION=eu`), the key as the `Authorization` value. Each
//! recipient gets its own entry; the To header lists everyone who is on To, and the CC header
//! lists the copies, so the recipients see the same header lines as the other transports.
//! Settings: `SPARKPOST_API_KEY`, `SPARKPOST_REGION` (`us` or `eu`).

use serde_json::{Value, json};

use super::{displays, emails, headers_object, named};
use crate::api::{call, check_status, env_value, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "SparkPost";

/// The settings this transport reads.
pub struct Config {
    /// The API key.
    pub api_key: String,
    /// The API host.
    pub host: &'static str,
}

impl Config {
    /// Reads the key and the region.
    ///
    /// # Errors
    ///
    /// `SPARKPOST_API_KEY` is not set, or `SPARKPOST_REGION` is not `us` or `eu`.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let host = match env_value(env, "SPARKPOST_REGION").map(|r| r.to_ascii_lowercase()) {
            None => "api.sparkpost.com",
            Some(r) if r == "us" => "api.sparkpost.com",
            Some(r) if r == "eu" => "api.eu.sparkpost.com",
            Some(_) => return Err("SPARKPOST_REGION must be us or eu".to_owned()),
        };
        Ok(Self {
            api_key: required(env, "SPARKPOST_API_KEY", PROVIDER)?,
            host,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

/// The request for `message`.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let to_header = displays(&message.to).join(", ");
    let mut recipients = Vec::new();
    for address in message.recipients() {
        recipients.push(json!({
            "address": {"email": address.email, "header_to": to_header}
        }));
    }
    let mut headers = message.headers.clone();
    if !message.cc.is_empty() {
        headers.push(("CC".into(), emails(&message.cc).join(", ")));
    }
    let mut content = json!({
        "from": named(&message.from),
        "subject": message.subject,
    });
    if let Some(text) = &message.text {
        content["text"] = json!(text);
    }
    if let Some(html) = &message.html {
        content["html"] = json!(html);
    }
    if let Some(reply) = &message.reply_to {
        content["reply_to"] = json!(reply.display());
    }
    if !headers.is_empty() {
        content["headers"] = headers_object(&headers);
    }
    if !message.attachments.is_empty() {
        content["attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(|a| json!({"type": a.content_type, "name": a.name, "data": a.data}))
                .collect(),
        );
    }
    json_post(
        &format!("https://{}/api/v1/transmissions", config.host),
        vec![("Authorization".into(), config.api_key.clone())],
        &json!({"content": content, "recipients": recipients}),
    )
}

/// The transmission id (`results.id`).
///
/// # Errors
///
/// The status is not 200, or the answer has no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200], &config.secrets())?;
    response
        .json()
        .get("results")
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through SparkPost.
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

    #[test]
    fn every_recipient_is_listed_and_cc_has_its_header() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["c@example.test"],"bcc":["h@example.test"],"subject":"Hi","text":"t"}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "sp-key-49".into(),
            host: "api.sparkpost.com",
        };
        let request = build(&message, &config);
        assert_eq!(
            request.url,
            "https://api.sparkpost.com/api/v1/transmissions"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["recipients"].as_array().unwrap().len(), 3);
        assert_eq!(
            body["recipients"][0]["address"]["header_to"],
            "ada@example.test"
        );
        assert_eq!(body["content"]["headers"]["CC"], "c@example.test");
        assert_eq!(body["content"]["from"]["email"], "noreply@example.test");
    }

    #[test]
    fn the_region_picks_the_host_and_the_id_is_read() {
        let env = |name: &str| match name {
            "SPARKPOST_API_KEY" => Some("sp-key-49".into()),
            "SPARKPOST_REGION" => Some("EU".into()),
            _ => None,
        };
        assert_eq!(Config::from_env(&env).unwrap().host, "api.eu.sparkpost.com");
        let config = Config {
            api_key: "sp-key-49".into(),
            host: "api.sparkpost.com",
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"results":{"total_rejected_recipients":0,"id":"100049"}}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "100049");
        let refused = HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: r#"{"errors":[{"message":"bad sp-key-49"}]}"#.into(),
        };
        assert!(!read(&refused, &config).unwrap_err().contains("sp-key-49"));
    }
}
