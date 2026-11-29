//! Mailgun's messages API (MC-T49): `POST https://<endpoint>/v3/<domain>/messages`, HTTP basic
//! auth (`api:<key>`), a form body. Settings follow Laravel's Mailgun names: `MAILGUN_SECRET`,
//! `MAILGUN_DOMAIN`, `MAILGUN_ENDPOINT` (`api.mailgun.net` or `api.eu.mailgun.net`). Attachments
//! are not sent: the core's message has none.

use super::displays;
use crate::api::{
    base64_decode, basic_auth, call, check_status, env_value, form_post, id_text, multipart_post,
    required,
};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Mailgun";
/// The endpoints Mailgun has (US and EU).
const ENDPOINTS: [&str; 2] = ["api.mailgun.net", "api.eu.mailgun.net"];

/// The settings this transport reads.
pub struct Config {
    /// The API key (`MAILGUN_SECRET`).
    pub api_key: String,
    /// The sending domain (`MAILGUN_DOMAIN`).
    pub domain: String,
    /// The API host (`MAILGUN_ENDPOINT`).
    pub endpoint: String,
}

impl Config {
    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// A setting is missing, or the endpoint is not one of Mailgun's.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let endpoint = env_value(env, "MAILGUN_ENDPOINT").unwrap_or_else(|| ENDPOINTS[0].into());
        if !ENDPOINTS.contains(&endpoint.as_str()) {
            return Err(format!(
                "MAILGUN_ENDPOINT must be {} or {}",
                ENDPOINTS[0], ENDPOINTS[1]
            ));
        }
        Ok(Self {
            api_key: required(env, "MAILGUN_SECRET", PROVIDER)?,
            domain: required(env, "MAILGUN_DOMAIN", PROVIDER)?,
            endpoint,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.api_key.clone()]
    }
}

/// The request for `message`.
pub fn build(message: &Message, config: &Config) -> HttpRequest {
    let url = format!("https://{}/v3/{}/messages", config.endpoint, config.domain);
    let mut fields = vec![("from".to_owned(), message.from.display())];
    let mut add = |key: &str, values: Vec<String>| {
        for value in values {
            fields.push((key.to_owned(), value));
        }
    };
    add("to", displays(&message.to));
    add("cc", displays(&message.cc));
    add("bcc", displays(&message.bcc));
    add("subject", vec![message.subject.clone()]);
    if let Some(text) = &message.text {
        add("text", vec![text.clone()]);
    }
    if let Some(html) = &message.html {
        add("html", vec![html.clone()]);
    }
    if let Some(reply) = &message.reply_to {
        add("h:Reply-To", vec![reply.display()]);
    }
    for (name, value) in &message.headers {
        add(&format!("h:{name}"), vec![value.clone()]);
    }
    let headers = vec![("Authorization".into(), basic_auth("api", &config.api_key))];
    if message.attachments.is_empty() {
        return form_post(&url, headers, &fields);
    }
    let files: Vec<(String, String, Vec<u8>)> = message
        .attachments
        .iter()
        .map(|a| {
            (
                a.name.clone(),
                a.content_type.clone(),
                base64_decode(&a.data).unwrap_or_default(),
            )
        })
        .collect();
    multipart_post(&url, headers, &fields, &files)
}

/// The message id from the answer (`id`).
///
/// # Errors
///
/// The status is not 200, or the answer has no id.
pub fn read(response: &HttpResponse, config: &Config) -> Result<String, String> {
    let secrets = config.secrets();
    check_status(PROVIDER, response, &[200], &secrets)?;
    response
        .json()
        .get("id")
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Mailgun.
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

    const MESSAGE: &str = r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test","Bob <bob@example.test>"],"bcc":["hidden@example.test"],"subject":"Hi there","text":"Hello & welcome","headers":[["Reply-To","help@example.test"]]}"#;

    #[test]
    fn the_form_has_one_field_per_recipient_and_the_reply_header() {
        let message = Message::from_json(MESSAGE).unwrap();
        let config = Config {
            api_key: "key-test-49".into(),
            domain: "mg.example.test".into(),
            endpoint: "api.eu.mailgun.net".into(),
        };
        let request = build(&message, &config);
        assert_eq!(
            request.url,
            "https://api.eu.mailgun.net/v3/mg.example.test/messages"
        );
        assert!(
            request
                .headers
                .contains(&("Authorization".to_owned(), basic_auth("api", "key-test-49")))
        );
        assert!(request.body_text().contains("to=ada%40example.test"));
        assert!(
            request
                .body_text()
                .contains("to=Bob%20%3Cbob%40example.test%3E")
        );
        assert!(request.body_text().contains("bcc=hidden%40example.test"));
        assert!(
            request
                .body_text()
                .contains("h%3AReply-To=help%40example.test")
        );
        assert!(request.body_text().contains("text=Hello%20%26%20welcome"));
    }

    #[test]
    fn an_endpoint_that_is_not_mailgun_is_refused() {
        let env = |name: &str| match name {
            "MAILGUN_SECRET" => Some("key-test-49".into()),
            "MAILGUN_DOMAIN" => Some("mg.example.test".into()),
            "MAILGUN_ENDPOINT" => Some("api.example.test".into()),
            _ => None,
        };
        assert!(matches!(Config::from_env(&env), Err(e) if e.contains("MAILGUN_ENDPOINT")));
    }

    #[test]
    fn the_answer_gives_the_id_and_a_refusal_hides_the_key() {
        let config = Config {
            api_key: "key-test-49".into(),
            domain: "mg.example.test".into(),
            endpoint: "api.mailgun.net".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"id":"<49@mg.example.test>","message":"Queued"}"#.into(),
        };
        assert_eq!(read(&ok, &config).unwrap(), "<49@mg.example.test>");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Forbidden for key-test-49"}"#.into(),
        };
        assert!(!read(&refused, &config).unwrap_err().contains("key-test-49"));
    }
}
