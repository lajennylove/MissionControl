//! Brevo's SMTP API (MC-T49; Post SMTP calls it Sendinblue): `POST https://api.brevo.com/v3/smtp/email`
//! with the `api-key` header. The answer (`201`) has the message id. Settings: `BREVO_API_KEY`.

use serde_json::{Value, json};

use super::{headers_object, named, named_list};
use crate::api::{call, check_status, id_text, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Brevo";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.brevo.com/v3/smtp/email";

/// The settings this transport reads (`BREVO_API_KEY`).
pub struct Config {
    /// The API key.
    pub api_key: String,
}

impl Config {
    /// Reads the key.
    ///
    /// # Errors
    ///
    /// `BREVO_API_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "BREVO_API_KEY", PROVIDER)?,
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
        "sender": named(&message.from),
        "to": named_list(&message.to),
        "subject": message.subject,
    });
    if !message.cc.is_empty() {
        body["cc"] = Value::Array(named_list(&message.cc));
    }
    if !message.bcc.is_empty() {
        body["bcc"] = Value::Array(named_list(&message.bcc));
    }
    if let Some(reply) = &message.reply_to {
        body["replyTo"] = named(reply);
    }
    if let Some(text) = &message.text {
        body["textContent"] = json!(text);
    }
    if let Some(html) = &message.html {
        body["htmlContent"] = json!(html);
    }
    if !message.headers.is_empty() {
        body["headers"] = headers_object(&message.headers);
    }
    if !message.attachments.is_empty() {
        body["attachment"] = Value::Array(
            message
                .attachments
                .iter()
                .map(|a| json!({"content": a.data, "name": a.name}))
                .collect(),
        );
    }
    json_post(
        ENDPOINT,
        vec![("api-key".into(), config.api_key.clone())],
        &body,
    )
}

/// The message id (`messageId`).
///
/// # Errors
///
/// The status is not 200 or 201, or the answer has no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200, 201], &config.secrets())?;
    response
        .json()
        .get("messageId")
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Brevo.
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
    fn the_key_is_the_api_key_header_and_the_sender_is_named() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"subject":"Hi","text":"t"}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "xkeysib-49".into(),
        };
        let request = build(&message, &config);
        assert_eq!(request.headers[0], ("api-key".into(), "xkeysib-49".into()));
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["sender"]["name"], "Mission Control");
        assert_eq!(body["textContent"], "t");
    }

    #[test]
    fn the_id_is_read_and_a_refusal_hides_the_key() {
        let config = Config {
            api_key: "xkeysib-49".into(),
        };
        let ok = HttpResponse {
            status: 201,
            headers: Vec::new(),
            body: r#"{"messageId":"<49@smtp-relay>"}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "<49@smtp-relay>");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Key not found: xkeysib-49"}"#.into(),
        };
        assert!(!read(&refused, &config).unwrap_err().contains("xkeysib-49"));
    }
}
