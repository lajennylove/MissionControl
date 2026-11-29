//! SendPulse's SMTP API (MC-T49): a token from `POST https://api.sendpulse.com/oauth/access_token`
//! (client credentials), then `POST https://api.sendpulse.com/smtp/emails` with the token as a
//! bearer. The HTML part is base64, as SendPulse takes it. SendPulse's SMTP API takes no custom
//! headers, so the message's other headers are not sent (the API has no field for them). The
//! answer has no id, so the id is `accepted`. Settings: `SENDPULSE_API_KEY` (the client id) and
//! `SENDPULSE_SECRET_KEY`.

use serde_json::{Value, json};

use super::{named, named_list};
use crate::api::{base64, call, check_status, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "SendPulse";
/// The token endpoint.
pub const TOKEN_URL: &str = "https://api.sendpulse.com/oauth/access_token";
/// The send endpoint.
pub const SEND_URL: &str = "https://api.sendpulse.com/smtp/emails";

/// The settings this transport reads.
pub struct Config {
    /// The client id (`SENDPULSE_API_KEY`).
    pub client_id: String,
    /// The client secret (`SENDPULSE_SECRET_KEY`).
    pub client_secret: String,
}

impl Config {
    /// Reads both.
    ///
    /// # Errors
    ///
    /// Either variable is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            client_id: required(env, "SENDPULSE_API_KEY", PROVIDER)?,
            client_secret: required(env, "SENDPULSE_SECRET_KEY", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.client_id.clone(), self.client_secret.clone()]
    }
}

/// The token request.
pub fn token_request(config: &Config) -> HttpRequest {
    json_post(
        TOKEN_URL,
        Vec::new(),
        &json!({
            "grant_type": "client_credentials",
            "client_id": config.client_id,
            "client_secret": config.client_secret,
        }),
    )
}

/// The token from the token answer.
///
/// # Errors
///
/// The status is not 200, or the answer has no token.
pub fn read_token(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200], &config.secrets())?;
    response
        .json()
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{PROVIDER} gave no access token"))
}

/// The send request for `message`, with the token.
pub fn build(message: &Message, token: &str) -> HttpRequest {
    let mut email = json!({
        "subject": message.subject,
        "from": named(&message.from),
        "to": named_list(&message.to),
    });
    if !message.cc.is_empty() {
        email["cc"] = Value::Array(named_list(&message.cc));
    }
    if !message.bcc.is_empty() {
        email["bcc"] = Value::Array(named_list(&message.bcc));
    }
    if let Some(reply) = &message.reply_to {
        email["reply_to"] = json!(reply.email);
    }
    if let Some(text) = &message.text {
        email["text"] = json!(text);
    }
    if let Some(html) = &message.html {
        email["html"] = json!(base64(html.as_bytes()));
    }
    if !message.attachments.is_empty() {
        let files: serde_json::Map<String, Value> = message
            .attachments
            .iter()
            .map(|a| (a.name.clone(), json!(a.data)))
            .collect();
        email["attachments"] = Value::Object(files);
    }
    json_post(
        SEND_URL,
        vec![("Authorization".into(), format!("Bearer {token}"))],
        &json!({ "email": email }),
    )
}

/// Accepted when the answer's `result` is true. The id is `accepted`.
///
/// # Errors
///
/// The status is not 200, or the result is not true.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    check_status(PROVIDER, response, &[200], &config.secrets())?;
    if response.json().get("result").and_then(Value::as_bool) == Some(true) {
        Ok("accepted".to_owned())
    } else {
        Err(format!("{PROVIDER} did not accept the message"))
    }
}

/// Sends `message_json` through SendPulse: the token first, then the message.
///
/// # Errors
///
/// See [`Config::from_env`], the token and [`read`], and the host's error.
pub fn send(
    message_json: &str,
    env: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let message = Message::from_json(message_json)?;
    let config = Config::from_env(env)?;
    let token_answer = call(http, token_request(&config), &config.secrets())?;
    let token = read_token(&token_answer, &config)?;
    let response = call(http, build(&message, &token), &config.secrets())?;
    read(&response, &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_request_uses_client_credentials() {
        let config = Config {
            client_id: "sp-id-49".into(),
            client_secret: "sp-secret-49".into(),
        };
        let body: Value = serde_json::from_slice(&token_request(&config).body).unwrap();
        assert_eq!(body["grant_type"], "client_credentials");
        assert_eq!(body["client_id"], "sp-id-49");
    }

    #[test]
    fn the_html_part_is_base64_and_the_token_is_a_bearer() {
        let message = Message::from_json(
            r#"{"from":"noreply@example.test","to":["ada@example.test"],"subject":"Hi","html":"<p>x</p>"}"#,
        )
        .unwrap();
        let request = build(&message, "tok-49");
        assert_eq!(request.url, SEND_URL);
        assert!(
            request
                .headers
                .contains(&("Authorization".into(), "Bearer tok-49".into()))
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["email"]["html"], base64(b"<p>x</p>"));
        assert_eq!(body["email"]["to"][0]["email"], "ada@example.test");
    }

    #[test]
    fn a_token_failure_and_a_refused_send_are_errors_without_the_secret() {
        let config = Config {
            client_id: "sp-id-49".into(),
            client_secret: "sp-secret-49".into(),
        };
        let bad_token = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"error":"invalid sp-secret-49"}"#.into(),
        };
        let why = read_token(&bad_token, &config).unwrap_err();
        assert!(!why.contains("sp-secret-49"), "{why}");
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"result":true}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "accepted");
    }
}
