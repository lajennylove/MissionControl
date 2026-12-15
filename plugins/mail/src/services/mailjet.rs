//! Mailjet's send API v3.1 (MC-T49): `POST https://api.mailjet.com/v3.1/send` with basic auth
//! (`MAILJET_API_KEY`:`MAILJET_SECRET_KEY`). The answer lists one status per message, and the
//! id of each recipient's copy.

use serde_json::{Value, json};

use super::headers_object;
use crate::api::{basic_auth, call, check_status, id_text, json_post, required};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Address;
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Mailjet";
/// The endpoint (API v3.1; Post SMTP's handler uses the older v3 path).
pub const ENDPOINT: &str = "https://api.mailjet.com/v3.1/send";

/// The settings this transport reads.
pub struct Config {
    /// The API key (public part).
    pub api_key: String,
    /// The secret key.
    pub secret_key: String,
}

impl Config {
    /// Reads both keys.
    ///
    /// # Errors
    ///
    /// `MAILJET_API_KEY` or `MAILJET_SECRET_KEY` is not set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Ok(Self {
            api_key: required(env, "MAILJET_API_KEY", PROVIDER)?,
            secret_key: required(env, "MAILJET_SECRET_KEY", PROVIDER)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone(), self.secret_key.clone()]
    }
}

/// An address as Mailjet takes it: `{"Email", "Name"}`.
fn mj(address: &Address) -> Value {
    match &address.name {
        Some(name) => json!({"Email": address.email, "Name": name}),
        None => json!({"Email": address.email}),
    }
}

fn mj_list(list: &[Address]) -> Vec<Value> {
    list.iter().map(mj).collect()
}

/// The request for `message`.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let mut item = json!({
        "From": mj(&message.from),
        "To": mj_list(&message.to),
        "Subject": message.subject,
    });
    if !message.cc.is_empty() {
        item["Cc"] = Value::Array(mj_list(&message.cc));
    }
    if !message.bcc.is_empty() {
        item["Bcc"] = Value::Array(mj_list(&message.bcc));
    }
    if let Some(reply) = &message.reply_to {
        item["ReplyTo"] = mj(reply);
    }
    if let Some(text) = &message.text {
        item["TextPart"] = json!(text);
    }
    if let Some(html) = &message.html {
        item["HTMLPart"] = json!(html);
    }
    if !message.headers.is_empty() {
        item["Headers"] = headers_object(&message.headers);
    }
    if !message.attachments.is_empty() {
        item["Attachments"] = Value::Array(message.attachments.iter().map(|a| json!({"ContentType": a.content_type, "Filename": a.name, "Base64Content": a.data})).collect());
    }
    json_post(
        ENDPOINT,
        vec![(
            "Authorization".into(),
            basic_auth(&config.api_key, &config.secret_key),
        )],
        &json!({ "Messages": [item] }),
    )
}

/// The recipient's message id from the first message's answer.
///
/// # Errors
///
/// The status is not 200, the message's status is not `success`, or there is no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    let json = response.json();
    let message = json
        .get("Messages")
        .and_then(|m| m.get(0))
        .ok_or_else(|| format!("{PROVIDER} gave no answer for the message"))?;
    if message.get("Status").and_then(Value::as_str) != Some("success") {
        return Err(format!("{PROVIDER} did not accept the message"));
    }
    message
        .get("To")
        .and_then(|t| t.get(0))
        .and_then(|t| t.get("MessageID"))
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Mailjet.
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
    fn the_body_is_one_message_with_its_parts() {
        let message = Message::from_json(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"bcc":["h@example.test"],"subject":"Hi","text":"t","html":"<p>h</p>"}"#,
        )
        .unwrap();
        let config = Config {
            api_key: "mj-key-49".into(),
            secret_key: "mj-secret-49".into(),
        };
        let request = build(&message, &config);
        assert_eq!(request.url, ENDPOINT);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let item = &body["Messages"][0];
        assert_eq!(item["From"]["Email"], "noreply@example.test");
        assert_eq!(item["To"][0]["Email"], "ada@example.test");
        assert_eq!(item["Bcc"][0]["Email"], "h@example.test");
        assert_eq!(item["TextPart"], "t");
        assert_eq!(item["HTMLPart"], "<p>h</p>");
    }

    #[test]
    fn a_success_gives_the_recipient_id_and_a_failure_is_an_error() {
        let config = Config {
            api_key: "mj-key-49".into(),
            secret_key: "mj-secret-49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"Messages":[{"Status":"success","To":[{"Email":"a@x.test","MessageID":490123}]}]}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "490123");
        let failed = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"Messages":[{"Status":"error"}]}"#.into(),
        };
        assert!(read(&failed, &config).is_err());
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"ErrorMessage":"bad mj-secret-49"}"#.into(),
        };
        assert!(
            !read(&refused, &config)
                .unwrap_err()
                .contains("mj-secret-49")
        );
    }
}
