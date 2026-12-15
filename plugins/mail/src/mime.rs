//! The RFC 5322 message the Gmail transport sends as its `raw` (MC-T49, phase c). The core
//! writes its own MIME for SMTP; the plugin cannot call it, so this is the same shape for the
//! Gmail API: headers, one body or `multipart/alternative`, and `multipart/mixed` with the
//! attachments, base64 bodies, and encoded words for a non-ASCII subject or name.

use crate::api::base64;
use crate::message::{Address, Message};

/// The boundary of the parts. A body that holds it is refused (checked by [`build`]).
const BOUNDARY: &str = "mc-mail-part-49-boundary";

/// An RFC 2047 encoded word when `text` is not ASCII; the text as it is otherwise.
pub fn encode_word(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    format!("=?UTF-8?B?{}?=", base64(text.as_bytes()))
}

/// Writes a base64 body in lines of 76 characters.
fn push_base64(out: &mut String, data: &[u8]) {
    let encoded = base64(data);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push_str("\r\n");
    }
}

fn join(list: &[Address]) -> String {
    list.iter()
        .map(encode_display)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `Name <email>` with the name encoded when it is not ASCII.
fn encode_display(address: &Address) -> String {
    match &address.name {
        None => address.email.clone(),
        Some(name) => {
            let special = name.chars().any(|c| "()<>[]:;@\\,.\"".contains(c));
            let shown = encode_word(name);
            if special && name.is_ascii() {
                let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{escaped}\" <{}>", address.email)
            } else {
                format!("{shown} <{}>", address.email)
            }
        }
    }
}

/// The message as RFC 5322 text, with `\r\n` line ends. `date` and `message_id` are written when
/// not empty: the plugin has no clock, so the caller may leave them to the provider.
///
/// # Errors
///
/// The message has no body; the boundary is found in a body or attachment.
pub fn build(message: &Message, date: &str, message_id: &str) -> Result<Vec<u8>, String> {
    let text = message.text.as_deref().filter(|s| !s.is_empty());
    let html = message.html.as_deref().filter(|s| !s.is_empty());
    if text.is_none() && html.is_none() {
        return Err("the message has no body".to_owned());
    }
    let boundary = BOUNDARY;
    let bodies: Vec<&str> = [text, html].into_iter().flatten().collect();
    if bodies.iter().any(|b| b.contains(boundary)) {
        return Err("the message body clashes with the MIME boundary".to_owned());
    }
    let mut out = String::new();
    let mut header = |name: &str, value: &str| {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    };
    if !date.is_empty() {
        header("Date", date);
    }
    if !message_id.is_empty() {
        header("Message-ID", message_id);
    }
    header("From", &encode_display(&message.from));
    if !message.to.is_empty() {
        header("To", &join(&message.to));
    }
    if !message.cc.is_empty() {
        header("Cc", &join(&message.cc));
    }
    if !message.bcc.is_empty() {
        header("Bcc", &join(&message.bcc));
    }
    if let Some(reply) = &message.reply_to {
        header("Reply-To", &encode_display(reply));
    }
    header("Subject", &encode_word(&message.subject));
    header("MIME-Version", "1.0");
    for (name, value) in &message.headers {
        header(name, &encode_word(value));
    }
    let alternative = text.is_some() && html.is_some();
    if message.attachments.is_empty() {
        write_body(
            text,
            html,
            &format!("{boundary}-alt"),
            alternative,
            &mut out,
        );
    } else {
        out.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
        ));
        out.push_str(&format!("--{boundary}\r\n"));
        write_body(
            text,
            html,
            &format!("{boundary}-alt"),
            alternative,
            &mut out,
        );
        for attachment in &message.attachments {
            let bytes = crate::api::base64_decode(&attachment.data)
                .ok_or_else(|| "an attachment's data is not base64".to_owned())?;
            let name = attachment.name.replace('\\', "\\\\").replace('"', "\\\"");
            out.push_str(&format!("--{boundary}\r\n"));
            out.push_str(&format!(
                "Content-Type: {}; name=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n",
                attachment.content_type
            ));
            push_base64(&mut out, &bytes);
        }
        out.push_str(&format!("--{boundary}--\r\n"));
    }
    Ok(out.into_bytes())
}

/// The body: one part, or `multipart/alternative` (text then HTML). Writes into `out`.
fn write_body(
    text: Option<&str>,
    html: Option<&str>,
    boundary: &str,
    alternative: bool,
    out: &mut String,
) {
    let part = |out: &mut String, kind: &str, body: &str| {
        out.push_str(&format!(
            "Content-Type: {kind}; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
        ));
        push_base64(out, body.as_bytes());
    };
    if alternative {
        out.push_str(&format!(
            "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
        ));
        for (kind, body) in [
            ("text/plain", text.unwrap_or("")),
            ("text/html", html.unwrap_or("")),
        ] {
            out.push_str(&format!("--{boundary}\r\n"));
            part(out, kind, body);
        }
        out.push_str(&format!("--{boundary}--\r\n"));
    } else if let Some(t) = text {
        part(out, "text/plain", t);
    } else if let Some(h) = html {
        part(out, "text/html", h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(json: &str) -> Message {
        Message::from_json(json).unwrap()
    }

    #[test]
    fn a_plain_message_has_its_headers_and_an_encoded_subject() {
        let m = msg(
            r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"subject":"Señal","text":"hello"}"#,
        );
        let text =
            String::from_utf8(build(&m, "Mon, 1 Jan 2026 00:00:00 +0000", "<m49@x>").unwrap())
                .unwrap();
        assert!(text.contains("From: Mission Control <noreply@example.test>\r\n"));
        assert!(text.contains("To: ada@example.test\r\n"));
        assert!(text.contains("Subject: =?UTF-8?B?"));
        assert!(text.contains("Content-Type: text/plain; charset=UTF-8"));
    }

    #[test]
    fn attachments_make_a_mixed_message_with_the_body_first() {
        let m = msg(
            r#"{"from":"a@example.test","to":["b@example.test"],"subject":"s","text":"t","html":"<p>t</p>","attachments":[{"name":"n.txt","content_type":"text/plain","data":"QVRUQUNI"}]}"#,
        );
        let text = String::from_utf8(build(&m, "d", "<id>").unwrap()).unwrap();
        assert!(text.contains("multipart/mixed"));
        assert!(text.contains("multipart/alternative"));
        assert!(text.contains("filename=\"n.txt\""));
        assert!(text.find("multipart/alternative").unwrap() < text.find("filename=").unwrap());
        assert!(text.contains("QVRUQUNI"));
    }

    #[test]
    fn a_body_with_no_text_or_html_is_refused() {
        let m =
            msg(r#"{"from":"a@example.test","to":["b@example.test"],"subject":"s","text":"t"}"#);
        let mut no_body = m.clone();
        no_body.text = None;
        assert!(build(&no_body, "d", "<id>").is_err());
    }
}
