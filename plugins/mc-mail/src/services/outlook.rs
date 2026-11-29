//! Outlook through Microsoft Graph (MC-T49, phase c): `POST https://graph.microsoft.com/v1.0/me/sendMail`
//! with an access token refreshed from the connection's refresh token. Graph answers `202` with
//! no body, so the id is `accepted`. Settings: `OUTLOOK_CLIENT_ID` (a site setting),
//! `OUTLOOK_CLIENT_SECRET` (environment), `OUTLOOK_REFRESH_TOKEN` (saved by the Connect button).

use serde_json::{Value, json};

use super::headers_list;
use super::oauth::{self, Connection};
use crate::api::{call, check_status, json_post};
use crate::http::{HttpRequest, HttpResponse};
use crate::message::Address;
use crate::message::Message;

/// The provider's name, for the owner's messages.
pub const PROVIDER: &str = "Outlook";
/// The token endpoint.
pub const TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
/// The send endpoint.
pub const SEND_URL: &str = "https://graph.microsoft.com/v1.0/me/sendMail";
/// The scope of the refresh.
pub const SCOPE: &str = "offline_access https://graph.microsoft.com/Mail.Send";

/// A Graph `emailAddress`: `{"address", "name"}`.
fn graph(address: &Address) -> Value {
    match &address.name {
        Some(name) => json!({"address": address.email, "name": name}),
        None => json!({"address": address.email}),
    }
}

/// The request that sends `message` with `access_token`. The HTML body is sent when there is one.
pub fn build(message: &Message, access_token: &str) -> HttpRequest {
    let (kind, content) = match (&message.html, &message.text) {
        (Some(html), _) if !html.is_empty() => ("HTML", html.clone()),
        (_, Some(text)) => ("Text", text.clone()),
        _ => ("Text", String::new()),
    };
    let mut item = json!({
        "subject": message.subject,
        "body": {"contentType": kind, "content": content},
        "toRecipients": message.to.iter().map(|a| json!({"emailAddress": graph(a)})).collect::<Vec<_>>(),
    });
    if !message.cc.is_empty() {
        item["ccRecipients"] = Value::Array(
            message
                .cc
                .iter()
                .map(|a| json!({"emailAddress": graph(a)}))
                .collect(),
        );
    }
    if !message.bcc.is_empty() {
        item["bccRecipients"] = Value::Array(
            message
                .bcc
                .iter()
                .map(|a| json!({"emailAddress": graph(a)}))
                .collect(),
        );
    }
    if let Some(reply) = &message.reply_to {
        item["replyTo"] = json!([{"emailAddress": graph(reply)}]);
    }
    if !message.headers.is_empty() {
        item["internetMessageHeaders"] = Value::Array(headers_list(&message.headers));
    }
    if !message.attachments.is_empty() {
        item["attachments"] = Value::Array(
            message
                .attachments
                .iter()
                .map(|a| {
                    json!({
                        "@odata.type": "#microsoft.graph.fileAttachment",
                        "name": a.name,
                        "contentType": a.content_type,
                        "contentBytes": a.data,
                    })
                })
                .collect(),
        );
    }
    json_post(
        SEND_URL,
        vec![("Authorization".into(), format!("Bearer {access_token}"))],
        &json!({"message": item, "saveToSentItems": false}),
    )
}

/// Accepted on `202`; the id is `accepted`, as Graph gives none.
///
/// # Errors
///
/// The status is not 202.
pub fn read(response: &HttpResponse, connection: &Connection) -> Result<String, String> {
    check_status(PROVIDER, response, &[202], &connection.secrets())?;
    Ok("accepted".to_owned())
}

/// Sends `message_json` through Microsoft Graph.
///
/// # Errors
///
/// See [`Connection::from_config`], the token refresh, the send and [`read`].
pub fn send(
    message_json: &str,
    env: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let message = Message::from_json(message_json)?;
    let connection = Connection::from_config(
        PROVIDER,
        env,
        "OUTLOOK_CLIENT_ID",
        "OUTLOOK_CLIENT_SECRET",
        "OUTLOOK_REFRESH_TOKEN",
    )?;
    let token = oauth::access_token(PROVIDER, TOKEN_URL, &connection, Some(SCOPE), http)?;
    let response = call(http, build(&message, &token), &connection.secrets())?;
    read(&response, &connection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_graph_message_maps_recipients_body_and_attachments() {
        let message = Message::from_json(
            r#"{"from":"noreply@example.test","to":["Ada <ada@example.test>"],"cc":["c@example.test"],"subject":"Hi","text":"t","html":"<p>h</p>","attachments":[{"name":"n.txt","content_type":"text/plain","data":"QVRUQUNI"}]}"#,
        )
        .unwrap();
        let request = build(&message, "at-49");
        assert_eq!(request.url, SEND_URL);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["message"]["body"]["contentType"], "HTML");
        assert_eq!(
            body["message"]["toRecipients"][0]["emailAddress"]["address"],
            "ada@example.test"
        );
        assert_eq!(
            body["message"]["toRecipients"][0]["emailAddress"]["name"],
            "Ada"
        );
        assert_eq!(
            body["message"]["ccRecipients"][0]["emailAddress"]["address"],
            "c@example.test"
        );
        assert_eq!(
            body["message"]["attachments"][0]["contentBytes"],
            "QVRUQUNI"
        );
        assert_eq!(body["saveToSentItems"], false);
    }

    #[test]
    fn a_202_is_accepted_and_a_refusal_has_no_token() {
        let connection = Connection {
            client_id: "cid-49".into(),
            client_secret: "csec-49".into(),
            refresh_token: "rt-49".into(),
        };
        let ok = HttpResponse {
            status: 202,
            headers: Vec::new(),
            body: String::new(),
        };
        assert_eq!(read(&ok, &connection).unwrap(), "accepted");
        let refused = HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: r#"{"error":{"message":"denied at-49 rt-49"}}"#.into(),
        };
        assert!(!read(&refused, &connection).unwrap_err().contains("rt-49"));
    }
}
