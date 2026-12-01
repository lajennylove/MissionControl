//! Emailit's send API: `POST https://api.emailit.com/v2/emails`, `Authorization: Bearer <key>`
//! (<https://emailit.com/docs>, <https://emailit.com/docs/api-reference/emails/send/>).

use serde_json::{Map, Value, json};

/// The environment variable that holds the API key.
pub const API_KEY_ENV: &str = "EMAILIT_API_KEY";
/// Emailit's send endpoint.
pub const ENDPOINT: &str = "https://api.emailit.com/v2/emails";
/// The request timeout, in milliseconds.
pub const TIMEOUT_MS: u32 = 10_000;
/// The filter the plugin subscribes to.
pub const FILTER: &str = "mc_mail_transport";

const MAX_ERROR_LEN: usize = 300;

/// The request the host's `http-request` import is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub timeout_ms: u32,
}

/// The answer of `http-request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// A list given as one string or an array of strings.
fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Maps the message (from, to, cc, bcc, subject, text, html, headers) to Emailit's JSON body.
/// `headers` is an object or an array of `[name, value]` pairs; a `Reply-To` header becomes
/// Emailit's `reply_to`.
pub fn request_body(message: &Value) -> Result<Value, String> {
    let from = text(message.get("from"))
        .ok_or_else(|| "Emailit: the message has no sender (from)".to_owned())?;
    let to = strings(message.get("to"));
    if to.is_empty() {
        return Err("Emailit: the message has no recipient".into());
    }
    let text_part = text(message.get("text"));
    let html_part = text(message.get("html"));
    if text_part.is_none() && html_part.is_none() {
        return Err("Emailit: the message has no text or html".into());
    }
    let mut body = Map::new();
    body.insert("from".into(), json!(from));
    body.insert("to".into(), json!(to));
    for field in ["cc", "bcc"] {
        let list = strings(message.get(field));
        if !list.is_empty() {
            body.insert(field.into(), json!(list));
        }
    }
    body.insert(
        "subject".into(),
        json!(text(message.get("subject")).unwrap_or_default()),
    );
    if let Some(t) = text_part {
        body.insert("text".into(), json!(t));
    }
    if let Some(h) = html_part {
        body.insert("html".into(), json!(h));
    }
    let pairs: Vec<(String, String)> = match message.get("headers") {
        Some(Value::Object(map)) => map
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
            .collect(),
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|pair| {
                let pair = pair.as_array()?;
                Some((
                    pair.first()?.as_str()?.to_owned(),
                    pair.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut headers = Map::new();
    let mut reply_to = Vec::new();
    for (name, value) in pairs {
        if name.eq_ignore_ascii_case("reply-to") {
            reply_to.push(value);
        } else {
            headers.insert(name, json!(value));
        }
    }
    if !reply_to.is_empty() {
        body.insert("reply_to".into(), json!(reply_to));
    }
    if !headers.is_empty() {
        body.insert("headers".into(), Value::Object(headers));
    }
    Ok(Value::Object(body))
}

/// Emailit's message from an answer: `message`, `error`, and the validation errors, shortened.
fn error_text(json: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    for field in ["message", "error"] {
        if let Some(t) = json.get(field).and_then(Value::as_str)
            && !parts.iter().any(|p| p == t)
        {
            parts.push(t.to_owned());
        }
    }
    if let Some(list) = json.get("validation_errors").and_then(Value::as_array) {
        parts.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    let t = if parts.is_empty() {
        "no message".to_owned()
    } else {
        parts.join("; ")
    };
    t.chars().take(MAX_ERROR_LEN).collect()
}

/// Reads Emailit's answer: the message id, or an error with Emailit's message. A 2xx whose
/// status is not accepted or scheduled (suppressed, rejected, ...) is an error too.
pub fn read_response(response: &HttpResponse) -> Result<String, String> {
    let json: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Emailit refused the message ({}): {}",
            response.status,
            error_text(&json)
        ));
    }
    let status = json.get("status").and_then(Value::as_str).unwrap_or("");
    if !matches!(
        status,
        "accepted" | "scheduled" | "pending" | "sent" | "delivered"
    ) {
        let shown = if status.is_empty() {
            "no status"
        } else {
            status
        };
        return Err(format!(
            "Emailit did not accept the message ({shown}): {}",
            error_text(&json)
        ));
    }
    json.get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Emailit accepted the message but gave no id".to_owned())
}

/// The handler of `mc_mail_transport`: `message_json` is the message, `env_get` is the host's
/// `env-get` import, `http` its `http-request` import. Returns Emailit's message id.
pub fn send_message(
    message_json: &str,
    env_get: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let key = env_get(API_KEY_ENV)
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("Emailit is not configured: set {API_KEY_ENV} in the .env file"))?;
    let message: Value = serde_json::from_str(message_json)
        .map_err(|_| "Emailit: the message is not valid JSON".to_owned())?;
    let body = request_body(&message)?;
    let request = HttpRequest {
        method: "POST",
        url: ENDPOINT.to_owned(),
        headers: vec![
            ("Authorization".into(), format!("Bearer {key}")),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: body.to_string(),
        timeout_ms: TIMEOUT_MS,
    };
    // The transport's own error text is not passed on as is: it could carry the request.
    let response = http(request).map_err(|_| "Emailit could not be reached".to_owned())?;
    read_response(&response)
}

/// The filter's handler, as the glue calls it: a message for `FILTER` is sent and its Emailit id
/// is returned as JSON text; any other filter's value is returned unchanged. The value is
/// `value_json` (the message object). An error keeps the value as it was, the site's rule.
pub fn apply_filter(
    name: &str,
    value_json: &str,
    env_get: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    if name != FILTER {
        return Ok(value_json.to_owned());
    }
    let id = send_message(value_json, env_get, http)?;
    Ok(json!(id).to_string())
}

/// The settings description the plugin gives: whether the key is set, never its value.
pub fn settings_description(env_get: &dyn Fn(&str) -> Option<String>) -> String {
    let set = env_get(API_KEY_ENV).is_some_and(|k| !k.trim().is_empty());
    format!(
        "Emailit API key ({API_KEY_ENV} in the .env file): {}",
        if set { "configured" } else { "not configured" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const KEY: &str = "secret_test_key_123456";

    fn env(name: &str) -> Option<String> {
        (name == API_KEY_ENV).then(|| KEY.to_owned())
    }

    fn message() -> String {
        json!({
            "from": "Mission Control <noreply@example.com>",
            "to": ["ada@example.com", "grace@example.com"],
            "cc": ["cc@example.com"],
            "bcc": "bcc@example.com",
            "subject": "Hello",
            "text": "plain",
            "html": "<p>html</p>",
            "headers": {"X-Custom": "1", "Reply-To": "help@example.com"}
        })
        .to_string()
    }

    fn answer(status: u16, body: Value) -> impl Fn(HttpRequest) -> Result<HttpResponse, String> {
        move |_| {
            Ok(HttpResponse {
                status,
                body: body.to_string(),
            })
        }
    }

    #[test]
    fn sends_with_the_bearer_key_and_maps_every_field() {
        let seen = RefCell::new(None);
        let id = send_message(&message(), &env, &|r| {
            *seen.borrow_mut() = Some(r);
            Ok(HttpResponse {
                status: 200,
                body: json!({"id": "em_1", "status": "accepted"}).to_string(),
            })
        })
        .unwrap();
        assert_eq!(id, "em_1");
        let r = seen.into_inner().unwrap();
        assert_eq!(
            (r.method, r.url.as_str()),
            ("POST", "https://api.emailit.com/v2/emails")
        );
        assert!(
            r.headers
                .contains(&("Authorization".into(), format!("Bearer {KEY}")))
        );
        assert!(
            r.headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        assert_eq!(r.timeout_ms, 10_000);
        let body: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(
            body,
            json!({
                "from": "Mission Control <noreply@example.com>",
                "to": ["ada@example.com", "grace@example.com"],
                "cc": ["cc@example.com"],
                "bcc": ["bcc@example.com"],
                "subject": "Hello",
                "text": "plain",
                "html": "<p>html</p>",
                "reply_to": ["help@example.com"],
                "headers": {"X-Custom": "1"}
            })
        );
    }

    #[test]
    fn headers_may_be_pairs() {
        let m =
            json!({"from":"a@b.co","to":"c@d.co","subject":"s","text":"t","headers":[["X-A","1"]]});
        assert_eq!(request_body(&m).unwrap()["headers"], json!({"X-A": "1"}));
    }

    #[test]
    fn a_401_is_an_error_with_emailits_message_and_no_key() {
        let e = send_message(
            &message(),
            &env,
            &answer(
                401,
                json!({"error": "Unauthorized", "message": "Invalid API key"}),
            ),
        )
        .unwrap_err();
        assert!(e.contains("401") && e.contains("Invalid API key"), "{e}");
        assert!(!e.contains(KEY));
    }

    #[test]
    fn a_validation_failure_lists_the_errors() {
        let e = send_message(
            &message(),
            &env,
            &answer(
                400,
                json!({"error": "Validation failed", "validation_errors": ["to is invalid"]}),
            ),
        )
        .unwrap_err();
        assert!(
            e.contains("Validation failed") && e.contains("to is invalid"),
            "{e}"
        );
    }

    #[test]
    fn a_suppressed_result_is_an_error() {
        let e = send_message(&message(), &env, &answer(200, json!({"id": "em_3", "status": "suppressed", "message": "Recipient is on the suppression list"}))).unwrap_err();
        assert!(
            e.contains("suppressed") && e.contains("suppression list"),
            "{e}"
        );
    }

    #[test]
    fn without_a_key_nothing_is_sent() {
        let called = RefCell::new(false);
        let e = send_message(&message(), &|_| None, &|_| {
            *called.borrow_mut() = true;
            Err("x".into())
        })
        .unwrap_err();
        assert!(e.contains("EMAILIT_API_KEY") && !called.into_inner());
    }

    #[test]
    fn a_transport_error_does_not_leak_the_key() {
        let e = send_message(&message(), &env, &|r| {
            Err(format!("failed {}", r.headers[0].1))
        })
        .unwrap_err();
        assert!(!e.contains(KEY), "{e}");
    }

    #[test]
    fn bad_messages_are_refused() {
        for m in [
            json!({"to":"a@b.co","subject":"s","text":"t"}),
            json!({"from":"a@b.co","subject":"s","text":"t"}),
            json!({"from":"a@b.co","to":"c@d.co","subject":"s"}),
        ] {
            assert!(request_body(&m).is_err(), "{m}");
        }
    }

    #[test]
    fn the_filter_returns_the_emailit_id_as_json_and_passes_other_filters_through() {
        let id = apply_filter(
            FILTER,
            &message(),
            &env,
            &answer(200, json!({"id": "em_9", "status": "accepted"})),
        )
        .unwrap();
        assert_eq!(id, "\"em_9\"");
        let other = apply_filter("the_content", "\"x\"", &env, &|_| panic!("no send")).unwrap();
        assert_eq!(other, "\"x\"");
    }

    #[test]
    fn a_failed_filter_send_is_an_error_for_the_host() {
        let e = apply_filter(
            FILTER,
            &message(),
            &env,
            &answer(500, json!({"message": "Server error"})),
        )
        .unwrap_err();
        assert!(e.contains("500") && e.contains("Server error"), "{e}");
    }

    #[test]
    fn the_settings_description_never_shows_the_key() {
        let on = settings_description(&env);
        assert!(on.contains("configured") && !on.contains("not configured") && !on.contains(KEY));
        assert!(settings_description(&|_| None).contains("not configured"));
        assert!(settings_description(&|_| Some("  ".into())).contains("not configured"));
    }
}
