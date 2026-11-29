//! Postmark's email API (MC-T49): `POST https://api.postmarkapp.com/email`, the server token in
//! `X-Postmark-Server-Token`. Settings follow Laravel: `POSTMARK_TOKEN`.

use serde_json::{Value, json};

use super::displays;
use crate::api::{call, check_status, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Postmark";
/// The endpoint.
pub const ENDPOINT: &str = "https://api.postmarkapp.com/email";

/// The settings this transport reads (`POSTMARK_TOKEN`).
pub struct Config {
    /// The server token.
    pub token: String,
}

impl Config {
    /// Reads the token.
    ///
    /// # Errors
    ///
    /// `POSTMARK_TOKEN` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            token: required(env, "POSTMARK_TOKEN", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.token.clone()]
    }
}

/// The request for `message`. Postmark's fields are the capitalised names; Cc and Bcc are
/// comma-separated lists, and the Reply-To is a field of its own.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let join = |list: &[crate::message::Address]| displays(list).join(",");
    let mut body = json!({
        "From": message.from.display(),
        "To": join(&message.to),
        "Subject": message.subject,
        "MessageStream": "outbound",
    });
    if !message.cc.is_empty() {
        body["Cc"] = json!(join(&message.cc));
    }
    if !message.bcc.is_empty() {
        body["Bcc"] = json!(join(&message.bcc));
    }
    if let Some(text) = &message.text {
        body["TextBody"] = json!(text);
    }
    if let Some(html) = &message.html {
        body["HtmlBody"] = json!(html);
    }
    if let Some(reply) = &message.reply_to {
        body["ReplyTo"] = json!(reply.display());
    }
    if !message.headers.is_empty() {
        body["Headers"] = Value::Array(
            message
                .headers
                .iter()
                .map(|(n, v)| json!({"Name": n, "Value": v}))
                .collect(),
        );
    }
    if !message.attachments.is_empty() {
        body["Attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(|a| json!({"Name": a.name, "Content": a.data, "ContentType": a.content_type}))
                .collect(),
        );
    }
    json_post(
        ENDPOINT,
        vec![("X-Postmark-Server-Token".into(), config.token.clone())],
        &body,
    )
}

/// The message id (`MessageID`), when Postmark's `ErrorCode` is 0.
///
/// # Errors
///
/// The status is not 200, the error code is not 0, or there is no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    let json = response.json();
    if json.get("ErrorCode").and_then(Value::as_i64).unwrap_or(0) != 0 {
        return Err(crate::api::refusal(PROVIDER, response, &secrets));
    }
    json.get("MessageID")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Postmark.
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
    fn the_fields_are_capitalised_and_the_list_is_comma_separated() {
        let message = Message::from_json(
            r#"{"from":"noreply@example.test","to":["a@x.test","b@x.test"],"subject":"Hi","text":"t","headers":[["Reply-To","h@x.test"],["X-Tag","49"]]}"#,
        )
        .unwrap();
        let config = Config {
            token: "pm-token-49".into(),
        };
        let request = build(&message, &config);
        assert_eq!(
            request.headers[0],
            ("X-Postmark-Server-Token".into(), "pm-token-49".into())
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["To"], "a@x.test,b@x.test");
        assert_eq!(body["ReplyTo"], "h@x.test");
        assert_eq!(body["Headers"][0]["Name"], "X-Tag");
        assert_eq!(body["MessageStream"], "outbound");
    }

    #[test]
    fn a_nonzero_error_code_is_a_refusal() {
        let config = Config {
            token: "pm-token-49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"ErrorCode":0,"MessageID":"pm-49"}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "pm-49");
        let bad = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"ErrorCode":300,"Message":"Invalid token pm-token-49"}"#.into(),
        };
        let why = read(&bad, &config).unwrap_err();
        assert!(why.contains("refused"), "{why}");
        assert!(!why.contains("pm-token-49"));
    }
}
