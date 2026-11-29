//! MailerSend's email API (MC-T49): `POST https://api.mailersend.com/v1/email`, bearer token.
//! The answer is `202` with the message id in the `X-Message-Id` header.

use serde_json::{Value, json};

use super::{headers_list, named, named_list};
use crate::api::{call, check_status, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "MailerSend";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.mailersend.com/v1/email";

/// The settings this transport reads (`MAILERSEND_API_KEY`).
pub struct Config {
    /// The API token.
    pub api_key: String,
}

impl Config {
    /// Reads the token.
    ///
    /// # Errors
    ///
    /// `MAILERSEND_API_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "MAILERSEND_API_KEY", PROVIDER)?,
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
        "from": named(&message.from),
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
        body["reply_to"] = named(reply);
    }
    if let Some(text) = &message.text {
        body["text"] = json!(text);
    }
    if let Some(html) = &message.html {
        body["html"] = json!(html);
    }
    if !message.headers.is_empty() {
        body["headers"] = Value::Array(headers_list(&message.headers));
    }
    if !message.attachments.is_empty() {
        body["attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(
                    |a| json!({"content": a.data, "filename": a.name, "disposition": "attachment"}),
                )
                .collect(),
        );
    }
    json_post(
        ENDPOINT,
        vec![("Authorization".into(), format!("Bearer {}", config.api_key))],
        &body,
    )
}

/// The message id, from the `X-Message-Id` header.
///
/// # Errors
///
/// The status is not 200 or 202.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200, 202], &config.secrets())?;
    Ok(response
        .header("X-Message-Id")
        .unwrap_or("accepted")
        .to_owned())
}

/// Sends `message_json` through MailerSend.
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
    fn the_body_maps_names_reply_to_and_headers_as_list() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["c@example.test"],"subject":"Hi","html":"<p>x</p>","headers":[["Reply-To","help@example.test"],["X-Tag","49"]]}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "mlsn-test-49".into(),
        };
        let request = build(&message, &config);
        assert_eq!(request.url, ENDPOINT);
        assert!(
            request
                .headers
                .contains(&("Authorization".to_owned(), "Bearer mlsn-test-49".to_owned()))
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["from"]["name"], "Mission Control");
        assert_eq!(body["to"][0]["email"], "ada@example.test");
        assert_eq!(body["cc"][0]["email"], "c@example.test");
        assert_eq!(body["reply_to"]["email"], "help@example.test");
        assert_eq!(body["headers"][0]["name"], "X-Tag");
        assert!(body.get("text").is_none());
    }

    #[test]
    fn the_id_comes_from_the_header_and_a_refusal_has_no_key() {
        let config = Config {
            api_key: "mlsn-test-49".into(),
        };
        let ok = HttpResponse {
            status: 202,
            headers: vec![("X-Message-Id".into(), "ms-49".into())],
            body: String::new(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "ms-49");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Unauthenticated mlsn-test-49"}"#.into(),
        };
        assert!(
            !read(&refused, &config)
                .unwrap_err()
                .contains("mlsn-test-49")
        );
    }
}
