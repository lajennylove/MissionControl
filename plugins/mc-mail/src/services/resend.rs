//! Resend's email API (MC-T49): `POST https://api.resend.com/emails`, bearer key. Settings follow
//! Laravel: `RESEND_KEY`.

use serde_json::{Value, json};

use super::{displays, headers_object};
use crate::api::{call, check_status, id_text, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Resend";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.resend.com/emails";

/// The settings this transport reads (`RESEND_KEY`).
pub struct Config {
    /// The API key.
    pub api_key: String,
}

impl Config {
    /// Reads the key.
    ///
    /// # Errors
    ///
    /// `RESEND_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "RESEND_KEY", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

/// The request for `message`.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let mut body = json!({
        "from": message.from.display(),
        "to": displays(&message.to),
        "subject": message.subject,
    });
    if !message.cc.is_empty() {
        body["cc"] = json!(displays(&message.cc));
    }
    if !message.bcc.is_empty() {
        body["bcc"] = json!(displays(&message.bcc));
    }
    if let Some(reply) = &message.reply_to {
        body["reply_to"] = json!(reply.display());
    }
    if let Some(text) = &message.text {
        body["text"] = json!(text);
    }
    if let Some(html) = &message.html {
        body["html"] = json!(html);
    }
    if !message.headers.is_empty() {
        body["headers"] = headers_object(&message.headers);
    }
    if !message.attachments.is_empty() {
        body["attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(|a| json!({"filename": a.name, "content": a.data}))
                .collect(),
        );
    }
    json_post(
        ENDPOINT,
        vec![("Authorization".into(), format!("Bearer {}", config.api_key))],
        &body,
    )
}

/// The message id (`id`).
///
/// # Errors
///
/// The status is not 200, or the answer has no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200], &config.secrets())?;
    response
        .json()
        .get("id")
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Resend.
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
    use serde_json::Value;

    #[test]
    fn the_body_maps_the_recipients_and_the_reply_address() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"bcc":["h@example.test"],"subject":"Hi","html":"<p>h</p>","headers":[["Reply-To","help@example.test"]]}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "re_key_49".into(),
        };
        let request = build(&message, &config);
        assert!(
            request
                .headers
                .contains(&("Authorization".into(), "Bearer re_key_49".into()))
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["from"], "Mission Control <noreply@example.test>");
        assert_eq!(body["to"][0], "ada@example.test");
        assert_eq!(body["bcc"][0], "h@example.test");
        assert_eq!(body["reply_to"], "help@example.test");
        assert_eq!(body["html"], "<p>h</p>");
    }

    #[test]
    fn the_id_is_read_and_a_refusal_hides_the_key() {
        let config = Config {
            api_key: "re_key_49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"id":"re-49"}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "re-49");
        let refused = HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: r#"{"message":"key re_key_49 is restricted"}"#.into(),
        };
        assert!(!read(&refused, &config).unwrap_err().contains("re_key_49"));
    }
}
