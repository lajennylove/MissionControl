//! SMTP2GO's email API (MC-T49): `POST https://api.smtp2go.com/v3/email/send` with the key in
//! `X-Smtp2go-Api-Key`. Reply-To is a custom header, as SMTP2GO takes it. Settings:
//! `SMTP2GO_API_KEY`.

use serde_json::{Value, json};

use super::displays;
use crate::api::{call, check_status, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "SMTP2GO";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.smtp2go.com/v3/email/send";

/// The settings this transport reads (`SMTP2GO_API_KEY`).
pub struct Config {
    /// The API key.
    pub api_key: String,
}

impl Config {
    /// Reads the key.
    ///
    /// # Errors
    ///
    /// `SMTP2GO_API_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "SMTP2GO_API_KEY", PROVIDER)?,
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
        "sender": message.from.display(),
        "to": displays(&message.to),
        "subject": message.subject,
    });
    if !message.cc.is_empty() {
        body["cc"] = json!(displays(&message.cc));
    }
    if !message.bcc.is_empty() {
        body["bcc"] = json!(displays(&message.bcc));
    }
    if let Some(text) = &message.text {
        body["text_body"] = json!(text);
    }
    if let Some(html) = &message.html {
        body["html_body"] = json!(html);
    }
    let mut headers = message.headers.clone();
    if let Some(reply) = &message.reply_to {
        headers.push(("Reply-To".into(), reply.display()));
    }
    if !headers.is_empty() {
        body["custom_headers"] = Value::Array(
            headers
                .iter()
                .map(|(n, v)| json!({"header": n, "value": v}))
                .collect(),
        );
    }
    if !message.attachments.is_empty() {
        body["attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(
                    |a| json!({"filename": a.name, "fileblob": a.data, "mimetype": a.content_type}),
                )
                .collect(),
        );
    }
    json_post(
        ENDPOINT,
        vec![("X-Smtp2go-Api-Key".into(), config.api_key.clone())],
        &body,
    )
}

/// The email id (`data.email_id`), when SMTP2GO counts the message as succeeded.
///
/// # Errors
///
/// The status is not 200, nothing succeeded, or there is no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    let json = response.json();
    let data = json.get("data").cloned().unwrap_or(Value::Null);
    if data.get("succeeded").and_then(Value::as_u64).unwrap_or(0) == 0 {
        return Err(crate::api::refusal(PROVIDER, response, &secrets));
    }
    data.get("email_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through SMTP2GO.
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
    fn the_reply_address_is_a_custom_header() {
        let message = Message::from_json(
            r#"{"from":"noreply@example.test","to":["ada@example.test"],"subject":"Hi","text":"t","headers":[["Reply-To","help@example.test"]]}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "api-49".into(),
        };
        let body: Value = serde_json::from_slice(&build(&message, &config).body).unwrap();
        assert_eq!(body["custom_headers"][0]["header"], "Reply-To");
        assert_eq!(body["custom_headers"][0]["value"], "help@example.test");
        assert_eq!(body["sender"], "noreply@example.test");
    }

    #[test]
    fn a_succeeded_count_gives_the_id_and_none_is_a_refusal() {
        let config = Config {
            api_key: "api-49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"data":{"succeeded":1,"failed":0,"email_id":"s2g-49"}}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "s2g-49");
        let failed = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"data":{"succeeded":0,"error":"bad key api-49"}}"#.into(),
        };
        assert!(!read(&failed, &config).unwrap_err().contains("api-49"));
    }
}
