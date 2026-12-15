//! The message the core passes to a transport (`MailTransport.message`), read for the API
//! transports (MC-T49). Addresses are `Name <email>` or a bare email, as the core writes them.

use serde_json::Value;

/// One address: a name (optional) and the email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The display name, if any.
    pub name: Option<String>,
    /// The email address.
    pub email: String,
}

impl Address {
    /// Reads `Name <email>`, `"Quoted, Name" <email>` or `email`.
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        if let Some(open) = text.rfind('<')
            && text.ends_with('>')
        {
            let email = text[open + 1..text.len() - 1].trim().to_owned();
            let raw = text[..open].trim();
            let name = raw
                .strip_prefix('"')
                .and_then(|n| n.strip_suffix('"'))
                .map(|n| n.replace("\\\"", "\"").replace("\\\\", "\\"))
                .unwrap_or_else(|| raw.to_owned());
            return Self {
                name: (!name.is_empty()).then_some(name),
                email,
            };
        }
        Self {
            name: None,
            email: text.to_owned(),
        }
    }

    /// `Name <email>`, or the email alone.
    pub fn display(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} <{}>", self.email),
            None => self.email.clone(),
        }
    }
}

/// A file sent with the message: its name, media type, and bytes in base64 (as the core sends them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The file name.
    pub name: String,
    /// The media type.
    pub content_type: String,
    /// The bytes, base64.
    pub data: String,
}

/// A message, read from the transport's JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The sender (the transport fills it from the settings when the message has none).
    pub from: Address,
    /// The recipients.
    pub to: Vec<Address>,
    /// Copies.
    pub cc: Vec<Address>,
    /// Blind copies.
    pub bcc: Vec<Address>,
    /// The Reply-To address, from a `Reply-To` header.
    pub reply_to: Option<Address>,
    /// The subject.
    pub subject: String,
    /// The plain-text body.
    pub text: Option<String>,
    /// The HTML body.
    pub html: Option<String>,
    /// The other headers, `(name, value)`; Reply-To is not among them.
    pub headers: Vec<(String, String)>,
    /// The attachments, in order.
    pub attachments: Vec<Attachment>,
}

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

fn addresses(value: Option<&Value>) -> Vec<Address> {
    strings(value).iter().map(|s| Address::parse(s)).collect()
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl Message {
    /// Reads the message from the transport's JSON.
    ///
    /// # Errors
    ///
    /// Not JSON, no sender, no recipient, or no body.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(json).map_err(|_| "the message is not valid JSON".to_owned())?;
        let from = text(value.get("from"))
            .map(|f| Address::parse(&f))
            .ok_or_else(|| "the message has no sender (from)".to_owned())?;
        let to = addresses(value.get("to"));
        let cc = addresses(value.get("cc"));
        let bcc = addresses(value.get("bcc"));
        if to.is_empty() && cc.is_empty() && bcc.is_empty() {
            return Err("the message has no recipient".to_owned());
        }
        let text_part = text(value.get("text"));
        let html_part = text(value.get("html"));
        if text_part.is_none() && html_part.is_none() {
            return Err("the message has no text or html".to_owned());
        }
        let pairs: Vec<(String, String)> = match value.get("headers") {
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
        let mut reply_to = None;
        let mut headers = Vec::new();
        for (name, value) in pairs {
            if name.eq_ignore_ascii_case("reply-to") {
                reply_to = reply_to.or_else(|| Some(Address::parse(&value)));
            } else {
                headers.push((name, value));
            }
        }
        let mut attachments = Vec::new();
        for item in value
            .get("attachments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = |key: &str| item.get(key).and_then(Value::as_str).map(str::to_owned);
            match (field("name"), field("content_type"), field("data")) {
                (Some(name), Some(content_type), Some(data)) => attachments.push(Attachment {
                    name,
                    content_type,
                    data,
                }),
                _ => return Err("an attachment is not valid".to_owned()),
            }
        }
        Ok(Self {
            from,
            to,
            cc,
            bcc,
            reply_to,
            subject: text(value.get("subject")).unwrap_or_default(),
            text: text_part,
            html: html_part,
            headers,
            attachments,
        })
    }

    /// Every recipient: to, then cc, then bcc.
    pub fn recipients(&self) -> impl Iterator<Item = &Address> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_name_and_an_email_or_just_an_email() {
        let a = Address::parse("Ada Lovelace <ada@example.test>");
        assert_eq!(a.name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(a.email, "ada@example.test");
        let q = Address::parse(r#""Lovelace, Ada" <ada@example.test>"#);
        assert_eq!(q.name.as_deref(), Some("Lovelace, Ada"));
        let bare = Address::parse(" ada@example.test ");
        assert_eq!(bare.name, None);
        assert_eq!(bare.display(), "ada@example.test");
    }

    #[test]
    fn a_reply_to_header_becomes_the_reply_address() {
        let m = Message::from_json(
            r#"{"from":"a@example.test","to":["b@example.test"],"subject":"s","text":"t",
                "headers":[["Reply-To","Help <help@example.test>"],["X-Tag","49"]]}"#,
        )
        .unwrap();
        assert_eq!(m.reply_to.unwrap().email, "help@example.test");
        assert_eq!(m.headers, vec![("X-Tag".to_owned(), "49".to_owned())]);
    }

    #[test]
    fn a_message_without_recipients_or_body_is_refused() {
        let no_to = r#"{"from":"a@example.test","subject":"s","text":"t"}"#;
        assert!(Message::from_json(no_to).unwrap_err().contains("recipient"));
        let no_body = r#"{"from":"a@example.test","to":["b@example.test"],"subject":"s"}"#;
        assert!(
            Message::from_json(no_body)
                .unwrap_err()
                .contains("text or html")
        );
    }
}
