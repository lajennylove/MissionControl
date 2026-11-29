//! Elastic Email's transactional API (MC-T49): `POST /v4/emails/transactional`, the key in the
//! `X-ElasticEmail-ApiKey` header. The message is a `Recipients` and a `Content` object.

use serde_json::{Map, Value, json};

use super::{displays, headers_object};
use crate::api::{call, check_status, id_text, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Elastic Email";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.elasticemail.com/v4/emails/transactional";

/// The settings this transport reads (the key from `ELASTICEMAIL_API_KEY`).
pub struct Config {
    /// The API key.
    pub api_key: String,
}

impl Config {
    /// Reads the key.
    ///
    /// # Errors
    ///
    /// `ELASTICEMAIL_API_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "ELASTICEMAIL_API_KEY", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

/// The request for `message`.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let mut content = Map::new();
    content.insert("From".into(), json!(message.from.display()));
    if let Some(reply) = &message.reply_to {
        content.insert("ReplyTo".into(), json!(reply.display()));
    }
    content.insert("Subject".into(), json!(message.subject));
    let mut parts = Vec::new();
    if let Some(text) = &message.text {
        parts.push(json!({"ContentType": "PlainText", "Content": text}));
    }
    if let Some(html) = &message.html {
        parts.push(json!({"ContentType": "HTML", "Content": html}));
    }
    content.insert("Body".into(), Value::Array(parts));
    if !message.headers.is_empty() {
        content.insert("Headers".into(), headers_object(&message.headers));
    }
    if !message.attachments.is_empty() {
        let files: Vec<Value> = message
            .attachments
            .iter()
            .map(
                |a| json!({"BinaryContent": a.data, "Name": a.name, "ContentType": a.content_type}),
            )
            .collect();
        content.insert("Attachments".into(), Value::Array(files));
    }
    let body = json!({
        "Recipients": {
            "To": displays(&message.to),
            "CC": displays(&message.cc),
            "BCC": displays(&message.bcc),
        },
        "Content": content,
    });
    json_post(
        ENDPOINT,
        vec![("X-ElasticEmail-ApiKey".into(), config.api_key.clone())],
        &body,
    )
}

/// The message id from the answer.
///
/// # Errors
///
/// The status is not 200, or the answer has no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    let json = response.json();
    json.get("MessageID")
        .or_else(|| json.get("TransactionID"))
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Elastic Email.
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

    const MESSAGE: &str = r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["cc@example.test"],"subject":"Hi","text":"Hello","html":"<p>Hello</p>","headers":[["Reply-To","help@example.test"],["X-Tag","49"]]}"#;

    #[test]
    fn the_request_maps_recipients_content_and_headers() {
        let message = Message::from_json(MESSAGE).unwrap();
        let config = Config {
            api_key: "key-test-49".into(),
        };
        let request = build(&message, &config);
        assert_eq!(request.url, ENDPOINT);
        assert!(
            request
                .headers
                .contains(&("X-ElasticEmail-ApiKey".to_owned(), "key-test-49".to_owned()))
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["Recipients"]["To"][0], "ada@example.test");
        assert_eq!(body["Recipients"]["CC"][0], "cc@example.test");
        assert_eq!(body["Content"]["ReplyTo"], "help@example.test");
        assert_eq!(body["Content"]["Headers"]["X-Tag"], "49");
        assert_eq!(body["Content"]["Body"][0]["ContentType"], "PlainText");
        assert_eq!(body["Content"]["Body"][1]["ContentType"], "HTML");
    }

    #[test]
    fn an_accepted_message_gives_its_id_and_a_refusal_hides_the_key() {
        let config = Config {
            api_key: "key-test-49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"MessageID":"em-49"}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "em-49");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"error":"bad key key-test-49"}"#.into(),
        };
        let why = read(&refused, &config).unwrap_err();
        assert!(!why.contains("key-test-49"), "{why}");
    }
}
