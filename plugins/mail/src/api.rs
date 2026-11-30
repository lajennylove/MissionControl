//! What the API transports share (MC-T49): the settings read from the environment, the JSON and
//! form requests, the provider's refusal as text with every secret removed, and base64 for HTTP
//! basic authentication. A secret is never printed: an error or a transcript that would carry
//! one has it replaced by `[redacted]`.

use serde_json::Value;

use crate::http::{HttpRequest, HttpResponse};

/// The request timeout of every API call, in milliseconds.
pub const TIMEOUT_MS: u32 = 10_000;
/// The longest error text kept for the owner.
const MAX_ERROR_LEN: usize = 300;
/// What a secret becomes in an error.
const REDACTED: &str = "[redacted]";

/// A setting from the environment: trimmed, and absent when empty.
pub fn env_value(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    env(name)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// A setting that must be set, named in the error when it is not.
///
/// # Errors
///
/// The variable is not set or is empty.
pub fn required(
    env: &dyn Fn(&str) -> Option<String>,
    name: &str,
    provider: &str,
) -> Result<String, String> {
    env_value(env, name)
        .ok_or_else(|| format!("{provider} is not configured: set {name} on the Mail settings screen"))
}

/// A `POST` with a JSON body.
pub fn json_post(url: &str, mut headers: Vec<(String, String)>, body: &Value) -> HttpRequest {
    headers.push(("Content-Type".into(), "application/json".into()));
    HttpRequest {
        method: "POST",
        url: url.to_owned(),
        headers,
        body: body.to_string().into_bytes(),
        timeout_ms: TIMEOUT_MS,
    }
}

/// A `POST` with a form body (`application/x-www-form-urlencoded`), fields in order.
pub fn form_post(
    url: &str,
    mut headers: Vec<(String, String)>,
    fields: &[(String, String)],
) -> HttpRequest {
    headers.push((
        "Content-Type".into(),
        "application/x-www-form-urlencoded".into(),
    ));
    let body = fields
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    HttpRequest {
        method: "POST",
        url: url.to_owned(),
        headers,
        body: body.into_bytes(),
        timeout_ms: TIMEOUT_MS,
    }
}

/// Percent-encodes a form field: unreserved characters stay, everything else is `%XX`.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes of standard base64 (padded or not); `None` when the text is not base64.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// A `POST` with a multipart form body: text fields, then files (`attachment` parts, each with
/// its file name and media type). The boundary is fixed; a field that holds it is refused by the
/// caller, which checks [`multipart_collides`].
pub fn multipart_post(
    url: &str,
    mut headers: Vec<(String, String)>,
    fields: &[(String, String)],
    files: &[(String, String, Vec<u8>)],
) -> HttpRequest {
    let boundary = MULTIPART_BOUNDARY;
    let mut body: Vec<u8> = Vec::new();
    for (name, value) in fields {
        body.extend(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        body.extend(value.as_bytes());
        body.extend(b"\r\n");
    }
    for (file_name, content_type, bytes) in files {
        let quoted = file_name.replace('\\', "\\\\").replace('"', "\\\"");
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"{quoted}\"\r\nContent-Type: {content_type}\r\n\r\n").as_bytes());
        body.extend(bytes);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    headers.push((
        "Content-Type".into(),
        format!("multipart/form-data; boundary={boundary}"),
    ));
    HttpRequest {
        method: "POST",
        url: url.to_owned(),
        headers,
        body,
        timeout_ms: TIMEOUT_MS,
    }
}

/// The boundary of [`multipart_post`].
pub const MULTIPART_BOUNDARY: &str = "mc-mail-boundary-49-7f3a9c21d0";

/// Whether any of `texts` contains the multipart boundary, which would end the body early.
pub fn multipart_collides(texts: &[&str]) -> bool {
    texts.iter().any(|t| t.contains(MULTIPART_BOUNDARY))
}

/// The value of an `Authorization: Basic` header.
pub fn basic_auth(user: &str, password: &str) -> String {
    format!("Basic {}", base64(format!("{user}:{password}").as_bytes()))
}

/// The text with each secret replaced by `[redacted]`. A secret shorter than four characters is
/// too short to find safely, and is not replaced (the keys the plugin reads are longer).
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(secret.as_str(), REDACTED);
    }
    out
}

/// Sends `request` with the host's `http`. A transport error is returned with the secrets
/// removed.
///
/// # Errors
///
/// The host could not send the request.
pub fn call(
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
    request: HttpRequest,
    secrets: &[String],
) -> Result<HttpResponse, String> {
    http(request).map_err(|why| redact(&why, secrets))
}

/// The provider's refusal as one line: its own message if it gives one, else its body, with
/// the secrets removed and the line shortened.
pub fn refusal(provider: &str, response: &HttpResponse, secrets: &[String]) -> String {
    let json = response.json();
    let detail = [
        "message",
        "Message",
        "ErrorMessage",
        "error",
        "detail",
        "reject_reason",
    ]
    .iter()
    .find_map(|key| json.get(key).and_then(Value::as_str))
    .map(str::to_owned)
    .unwrap_or_else(|| response.body.clone());
    let detail: String = redact(&detail, secrets)
        .chars()
        .take(MAX_ERROR_LEN)
        .collect();
    format!(
        "{provider} refused the message ({}): {detail}",
        response.status
    )
}

/// Ok when the status is one of `accepted`; else the refusal.
///
/// # Errors
///
/// The status is not in `accepted`.
pub fn check_status(
    provider: &str,
    response: &HttpResponse,
    accepted: &[u16],
    secrets: &[String],
) -> Result<(), String> {
    if accepted.contains(&response.status) {
        Ok(())
    } else {
        Err(refusal(provider, response, secrets))
    }
}

/// A JSON value's text, whether the value is a string or a number.
pub fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(basic_auth("api", "key-49"), "Basic YXBpOmtleS00OQ==");
    }

    #[test]
    fn form_fields_are_percent_encoded() {
        assert_eq!(
            percent_encode("Ada <ada@x.test>"),
            "Ada%20%3Cada%40x.test%3E"
        );
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn a_refusal_never_shows_the_key() {
        let key = "key-secret-49".to_owned();
        let response = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: format!(r#"{{"message":"bad key {key}"}}"#),
        };
        let text = refusal("Test", &response, std::slice::from_ref(&key));
        assert!(!text.contains(&key), "{text}");
        assert!(text.contains("[redacted]"));
        assert!(text.starts_with("Test refused the message (401)"));
    }

    #[test]
    fn a_non_json_refusal_is_shortened_and_redacted() {
        let key = "key-secret-49".to_owned();
        let response = HttpResponse {
            status: 500,
            headers: Vec::new(),
            body: format!("{key} {}", "x".repeat(1000)),
        };
        let text = refusal("Test", &response, std::slice::from_ref(&key));
        assert!(!text.contains(&key));
        assert!(text.len() < 400, "{}", text.len());
    }

    #[test]
    fn check_status_accepts_the_listed_codes_only() {
        let ok = HttpResponse {
            status: 202,
            headers: Vec::new(),
            body: String::new(),
        };
        assert!(check_status("T", &ok, &[200, 202], &[]).is_ok());
        assert!(check_status("T", &ok, &[200], &[]).is_err());
    }
}
