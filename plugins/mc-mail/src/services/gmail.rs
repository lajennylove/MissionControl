//! Gmail through the Gmail API (MC-T49, phase c): the message as RFC 5322 in `raw` (base64url),
//! `POST https://gmail.googleapis.com/gmail/v1/users/me/messages/send`, with an access token
//! refreshed from the connection's refresh token. The answer's `id` is the message id.
//! Settings: `GMAIL_CLIENT_ID` (a site setting), `GMAIL_CLIENT_SECRET` (environment),
//! `GMAIL_REFRESH_TOKEN` (saved by the Mail settings' Connect button).

use super::oauth::{self, Connection};
use crate::api::{call, check_status, id_text, json_post};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Gmail";
/// The token endpoint.
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// The send endpoint.
pub const SEND_URL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/messages/send";

/// The request that sends `message` with `access_token`.
///
/// # Errors
///
/// The message cannot be written as MIME.
pub fn build(message: &Message, access_token: &str) -> Result<HttpRequest, String> {
    let mime = crate::mime::build(message, "", "")?;
    let raw = crate::api::base64(&mime)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned();
    Ok(json_post(
        SEND_URL,
        vec![("Authorization".into(), format!("Bearer {access_token}"))],
        &serde_json::json!({ "raw": raw }),
    ))
}

/// The message id (`id`).
///
/// # Errors
///
/// The status is not 200, or the answer has no id.
pub fn read(response: &HttpResponse, connection: &Connection) -> Result<String, String> {
    check_status(PROVIDER, response, &[200], &connection.secrets())?;
    response
        .json()
        .get("id")
        .and_then(id_text)
        .ok_or_else(|| format!("{PROVIDER} accepted the message but gave no id"))
}

/// Sends `message_json` through Gmail.
///
/// # Errors
///
/// The connection is not set up, the token refresh or the send failed, or the message is not
/// valid.
pub fn send(
    message_json: &str,
    env: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let message = Message::from_json(message_json)?;
    let connection = Connection::from_config(
        PROVIDER,
        env,
        "GMAIL_CLIENT_ID",
        "GMAIL_CLIENT_SECRET",
        "GMAIL_REFRESH_TOKEN",
    )?;
    let token = oauth::access_token(PROVIDER, TOKEN_URL, &connection, None, http)?;
    let response = call(http, build(&message, &token)?, &connection.secrets())?;
    read(&response, &connection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_raw_message_is_base64url_and_carries_the_attachment() {
        let message = Message::from_json(
            r#"{"from":"noreply@example.test","to":["ada@example.test"],"subject":"Hi","text":"hello","attachments":[{"name":"n.txt","content_type":"text/plain","data":"QVRUQUNI"}]}"#,
        )
        .unwrap();
        let request = build(&message, "at-49").unwrap();
        assert_eq!(request.url, SEND_URL);
        assert!(
            request
                .headers
                .contains(&("Authorization".into(), "Bearer at-49".into()))
        );
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let raw = body["raw"].as_str().unwrap();
        assert!(!raw.contains('+') && !raw.contains('/') && !raw.contains('='));
        let decoded = String::from_utf8(
            crate::api::base64_decode(&raw.replace('-', "+").replace('_', "/")).unwrap(),
        )
        .unwrap();
        assert!(decoded.contains("To: ada@example.test"));
        assert!(decoded.contains("filename=\"n.txt\""));
    }

    #[test]
    fn a_send_answer_gives_the_id_and_a_refusal_hides_the_token() {
        let connection = Connection {
            client_id: "cid-49".into(),
            client_secret: "csec-49".into(),
            refresh_token: "rt-49".into(),
        };
        let ok = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: r#"{"id":"18a49","threadId":"t"}"#.into(),
        };
        assert_eq!(read(&ok, &connection).unwrap(), "18a49");
        let refused = HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"error":{"message":"Invalid Credentials rt-49"}}"#.into(),
        };
        assert!(!read(&refused, &connection).unwrap_err().contains("rt-49"));
    }
}
