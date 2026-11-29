//! Mandrill's API (MC-T49): `POST https://mandrillapp.com/api/1.0/messages/send.json`. The key
//! goes in the body (`key`), as Mandrill takes it. The answer is one status per recipient; the
//! message is accepted when it is `sent` or `queued`. Settings follow Laravel: `MANDRILL_SECRET`.

use serde_json::{Map, Value, json};

use super::{headers_object, named};
use crate::api::{call, check_status, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::{Address, Message};

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Mandrill";
/// The endpoint.
pub const ENDPOINT: &str = "https://mandrillapp.com/api/1.0/messages/send.json";

/// The settings this transport reads (`MANDRILL_SECRET`).
pub struct Config {
    /// The API key.
    pub api_key: String,
}

impl Config {
    /// Reads the key.
    ///
    /// # Errors
    ///
    /// `MANDRILL_SECRET` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "MANDRILL_SECRET", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

fn typed(list: &[Address], kind: &str) -> Vec<Value> {
    list.iter()
        .map(|a| {
            let mut v = named(a);
            v["type"] = json!(kind);
            v
        })
        .collect()
}

/// The request for `message`. Mandrill's Reply-To is a header, as Post SMTP writes it.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let mut inner = Map::new();
    inner.insert("from_email".into(), json!(message.from.email));
    if let Some(name) = &message.from.name {
        inner.insert("from_name".into(), json!(name));
    }
    let mut to = typed(&message.to, "to");
    to.extend(typed(&message.cc, "cc"));
    to.extend(typed(&message.bcc, "bcc"));
    inner.insert("to".into(), Value::Array(to));
    inner.insert("subject".into(), json!(message.subject));
    if let Some(text) = &message.text {
        inner.insert("text".into(), json!(text));
    }
    if let Some(html) = &message.html {
        inner.insert("html".into(), json!(html));
    }
    let mut headers = message.headers.clone();
    if let Some(reply) = &message.reply_to {
        headers.push(("Reply-To".into(), reply.display()));
    }
    if !headers.is_empty() {
        inner.insert("headers".into(), headers_object(&headers));
    }
    if !message.attachments.is_empty() {
        inner.insert(
            "attachments".into(),
            Value::Array(
                message
                    .attachments
                    .iter()
                    .map(|a| json!({"type": a.content_type, "name": a.name, "content": a.data}))
                    .collect(),
            ),
        );
    }
    json_post(
        ENDPOINT,
        Vec::new(),
        &json!({ "key": config.api_key, "message": Value::Object(inner) }),
    )
}

/// The message id, from the recipient's status: `sent` or `queued` is accepted.
///
/// # Errors
///
/// The status is not 200, the first recipient's status is not accepted, or there is no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    let json = response.json();
    let first = json
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| format!("{PROVIDER} gave no answer for the message"))?;
    let status = first.get("status").and_then(Value::as_str).unwrap_or("");
    if status != "sent" && status != "queued" {
        let reason = first
            .get("reject_reason")
            .and_then(Value::as_str)
            .unwrap_or(status);
        return Err(format!("{PROVIDER} did not accept the message: {reason}"));
    }
    first
        .get("_id")
        .and_then(crate::api::id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Mandrill.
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
    fn the_key_is_in_the_body_and_recipients_carry_their_type() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["c@example.test"],"subject":"Hi","text":"t","headers":[["Reply-To","help@example.test"]]}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "mand-key-49".into(),
        };
        let body: Value = serde_json::from_slice(&build(&message, &config).body).unwrap();
        assert_eq!(body["key"], "mand-key-49");
        assert_eq!(body["message"]["from_name"], "Mission Control");
        assert_eq!(body["message"]["to"][0]["type"], "to");
        assert_eq!(body["message"]["to"][1]["type"], "cc");
        assert_eq!(body["message"]["headers"]["Reply-To"], "help@example.test");
    }

    #[test]
    fn a_queued_recipient_gives_its_id_and_a_rejection_says_why() {
        let config = Config {
            api_key: "mand-key-49".into(),
        };
        let queued = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"[{"email":"a@x.test","status":"queued","_id":"m49"}]"#.into(),
        };
        assert_eq!(read(&queued, &config).unwrap(), "m49");
        let rejected = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"[{"email":"a@x.test","status":"rejected","reject_reason":"hard-bounce"}]"#
                .into(),
        };
        assert!(
            read(&rejected, &config)
                .unwrap_err()
                .contains("hard-bounce")
        );
        let refused = HttpResponse {
            status: 500,
            headers: Vec::new(),
            body: r#"{"status":"error","message":"Invalid API key mand-key-49"}"#.into(),
        };
        assert!(!read(&refused, &config).unwrap_err().contains("mand-key-49"));
    }
}
