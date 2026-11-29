//! The mail transport filter, `mc_mail_transport` (MC-T34, MC-T49). The value is the
//! `MailTransport` the core passes: `{"message": {...}, "id": null, "error": null}`. A transport
//! sends the message and returns the same value with `id` set to the provider's id, or with
//! `error` set to why it failed (never a secret). A value that already has `id` or `error` is
//! another plugin's answer and is returned as it was, and so is the value when no mailer is set
//! (the core then reports "No mail transport is active").

use serde_json::{Value, json};

use crate::emailit::{self, HttpRequest, HttpResponse};
use crate::services;
use crate::settings::{Mailer, Settings};
use crate::smtp::{self, Call};

/// The filter this plugin answers.
pub const FILTER: &str = "mc_mail_transport";

/// The host's imports the transport uses, as closures (the glue passes the WIT calls).
pub struct Io<'a> {
    /// `env-get`.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// `http-request`, for Emailit.
    pub http: &'a dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
    /// `smtp-send`: the call and the server's reply (its queue id, usually).
    pub smtp: &'a dyn Fn(Call) -> Result<String, String>,
}

/// Applies the filter `name` to `value_json`. Any other filter's value is returned unchanged.
///
/// # Errors
///
/// The value is not JSON. Anything else (settings, the transport) is reported in the value's
/// `error` field, so the core shows the owner why the mail was not sent.
pub fn apply_filter(name: &str, value_json: &str, io: &Io<'_>) -> Result<String, String> {
    if name != FILTER {
        return Ok(value_json.to_owned());
    }
    let mut value: Value = serde_json::from_str(value_json)
        .map_err(|_| "the transport value is not JSON".to_owned())?;
    let answered = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    if answered("id") || answered("error") {
        return Ok(value_json.to_owned());
    }
    let mailer = match crate::settings::mailer(io.env) {
        Ok(None) => return Ok(value_json.to_owned()),
        Ok(Some(mailer)) => mailer,
        Err(why) => return Ok(with_error(value, why)),
    };
    let outcome = send(mailer, &mut value, io);
    Ok(match outcome {
        Ok(id) => {
            value["id"] = json!(id);
            value.to_string()
        }
        Err(why) => with_error(value, why),
    })
}

fn with_error(mut value: Value, why: String) -> String {
    value["error"] = json!(why);
    value.to_string()
}

/// Sends the message in `value` through `mailer`, filling its From from the settings when the
/// message has none. Returns the provider's id.
fn send(mailer: Mailer, value: &mut Value, io: &Io<'_>) -> Result<String, String> {
    let settings = Settings::from_env(io.env)?;
    if value["message"]["from"].is_null() {
        let from = settings.from_header().ok_or_else(|| {
            "the message has no sender: set MAIL_FROM_ADDRESS on the Mail settings screen".to_owned()
        })?;
        value["message"]["from"] = json!(from);
    }
    let message_json = value["message"].to_string();
    match mailer {
        Mailer::Smtp => (io.smtp)(smtp::call(&settings.smtp, &message_json)?),
        Mailer::Emailit => emailit::send_message(&message_json, io.env, io.http),
        api => services::send(api, &message_json, io.env, io.http),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const MESSAGE: &str = r#"{"message":{"from":null,"to":["ada@example.test"],"cc":[],"bcc":[],"subject":"Hi","text":"Hello","html":null,"headers":[]},"id":null,"error":null}"#;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    const SMTP_ENV: &[(&str, &str)] = &[
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "smtp.example.test"),
        ("MAIL_FROM_ADDRESS", "noreply@example.test"),
        ("MAIL_FROM_NAME", "Mission Control"),
        ("MAIL_USERNAME", "ada"),
    ];

    const EMAILIT_ENV: &[(&str, &str)] = &[
        ("MAIL_MAILER", "emailit"),
        ("MAIL_FROM_ADDRESS", "noreply@example.test"),
        ("EMAILIT_API_KEY", "secret_test_key_49"),
    ];

    fn no_http(_: HttpRequest) -> Result<HttpResponse, String> {
        panic!("no HTTP request expected")
    }

    fn no_smtp(_: Call) -> Result<String, String> {
        panic!("no SMTP call expected")
    }

    #[test]
    fn smtp_selected_sends_through_smtp_send_and_returns_the_id() {
        let env = env_of(SMTP_ENV);
        let seen = RefCell::new(None);
        let smtp = |call: Call| {
            *seen.borrow_mut() = Some(call);
            Ok("2.0.0 queued as X49".to_owned())
        };
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &smtp,
        };
        let out: Value =
            serde_json::from_str(&apply_filter(FILTER, MESSAGE, &io).unwrap()).unwrap();
        assert_eq!(out["id"], "2.0.0 queued as X49");
        assert!(out["error"].is_null());
        assert_eq!(
            out["message"]["from"],
            "Mission Control <noreply@example.test>"
        );
        let call = seen.into_inner().unwrap();
        assert_eq!(call.host, "smtp.example.test");
        assert_eq!(call.port, 587);
        assert_eq!(call.username.as_deref(), Some("ada"));
        assert_eq!(call.password_env.as_deref(), Some("MAIL_PASSWORD"));
        let sent: Value = serde_json::from_str(&call.message_json).unwrap();
        assert_eq!(sent["subject"], "Hi");
    }

    #[test]
    fn emailit_selected_uses_http_and_not_smtp() {
        let env = env_of(EMAILIT_ENV);
        let http = |req: HttpRequest| {
            assert_eq!(req.url, "https://api.emailit.com/v2/emails");
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: r#"{"id":"em_49","status":"accepted"}"#.to_owned(),
            })
        };
        let io = Io {
            env: &env,
            http: &http,
            smtp: &no_smtp,
        };
        let out: Value =
            serde_json::from_str(&apply_filter(FILTER, MESSAGE, &io).unwrap()).unwrap();
        assert_eq!(out["id"], "em_49");
    }

    #[test]
    fn no_mailer_leaves_the_value_for_the_core_to_refuse() {
        let env = env_of(&[]);
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &no_smtp,
        };
        assert_eq!(apply_filter(FILTER, MESSAGE, &io).unwrap(), MESSAGE);
    }

    #[test]
    fn an_answer_already_given_is_left_alone() {
        let env = env_of(SMTP_ENV);
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &no_smtp,
        };
        let answered = MESSAGE.replace("\"id\":null", "\"id\":\"other\"");
        assert_eq!(apply_filter(FILTER, &answered, &io).unwrap(), answered);
        let failed = MESSAGE.replace("\"error\":null", "\"error\":\"other\"");
        assert_eq!(apply_filter(FILTER, &failed, &io).unwrap(), failed);
    }

    #[test]
    fn a_failed_send_sets_the_error_for_the_owner() {
        let env = env_of(SMTP_ENV);
        let smtp = |_: Call| Err("the server refused the login (535)".to_owned());
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &smtp,
        };
        let out: Value =
            serde_json::from_str(&apply_filter(FILTER, MESSAGE, &io).unwrap()).unwrap();
        assert!(out["id"].is_null());
        assert!(out["error"].as_str().unwrap().contains("535"));
    }

    #[test]
    fn a_message_without_a_sender_and_no_address_is_an_error() {
        let env = env_of(&[("MAIL_MAILER", "smtp"), ("MAIL_HOST", "h.example.test")]);
        let smtp = |_: Call| Ok("x".to_owned());
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &smtp,
        };
        let out: Value =
            serde_json::from_str(&apply_filter(FILTER, MESSAGE, &io).unwrap()).unwrap();
        assert!(out["error"].as_str().unwrap().contains("MAIL_FROM_ADDRESS"));
    }

    #[test]
    fn a_message_with_its_own_sender_keeps_it() {
        let env = env_of(SMTP_ENV);
        let smtp = |_: Call| Ok("x".to_owned());
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &smtp,
        };
        let own = MESSAGE.replace("\"from\":null", "\"from\":\"Ann <ann@example.test>\"");
        let out: Value = serde_json::from_str(&apply_filter(FILTER, &own, &io).unwrap()).unwrap();
        assert_eq!(out["message"]["from"], "Ann <ann@example.test>");
    }

    #[test]
    fn another_filter_passes_through() {
        let env = env_of(SMTP_ENV);
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &no_smtp,
        };
        assert_eq!(apply_filter("the_content", "\"x\"", &io).unwrap(), "\"x\"");
    }

    #[test]
    fn a_bad_mailer_is_reported_in_the_error_field() {
        let env = env_of(&[("MAIL_MAILER", "carrier-pigeon")]);
        let io = Io {
            env: &env,
            http: &no_http,
            smtp: &no_smtp,
        };
        let out: Value =
            serde_json::from_str(&apply_filter(FILTER, MESSAGE, &io).unwrap()).unwrap();
        assert!(out["error"].as_str().unwrap().contains("MAIL_MAILER"));
    }
}
