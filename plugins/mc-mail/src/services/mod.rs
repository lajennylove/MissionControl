//! The API transports (MC-T49, phase b): one module per provider. Each maps the message to the
//! provider's API, sends it through the host's `http-request`, and reads the provider's answer
//! into the id (or an error with no secret in it). Request shapes follow Post SMTP's handlers
//! (`Services/*`) and each provider's documented API; none is sent in tests (no network).

pub mod brevo;
pub mod elasticemail;
pub mod mailersend;
pub mod mailgun;
pub mod mailjet;
pub mod mandrill;
pub mod postmark;
pub mod resend;
pub mod sendgrid;
pub mod sendpulse;
pub mod smtp2go;
pub mod sparkpost;

use serde_json::{Value, json};

use crate::http::{HttpRequest, HttpResponse};
use crate::message::Address;
use crate::settings::Mailer;

/// Sends `message_json` through the API `mailer` names. `Smtp` and `Emailit` are not here.
///
/// # Errors
///
/// Settings missing or wrong, the message not valid, the host unable to send, or the provider
/// refusing the message.
pub fn send(
    mailer: Mailer,
    message_json: &str,
    env: &dyn Fn(&str) -> Option<String>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    match mailer {
        Mailer::ElasticEmail => elasticemail::send(message_json, env, http),
        Mailer::Mailgun => mailgun::send(message_json, env, http),
        Mailer::MailerSend => mailersend::send(message_json, env, http),
        Mailer::Mailjet => mailjet::send(message_json, env, http),
        Mailer::Mandrill => mandrill::send(message_json, env, http),
        Mailer::Postmark => postmark::send(message_json, env, http),
        Mailer::Resend => resend::send(message_json, env, http),
        Mailer::SendGrid => sendgrid::send(message_json, env, http),
        Mailer::SendPulse => sendpulse::send(message_json, env, http),
        Mailer::Brevo => brevo::send(message_json, env, http),
        Mailer::Smtp2Go => smtp2go::send(message_json, env, http),
        Mailer::SparkPost => sparkpost::send(message_json, env, http),
        Mailer::Smtp | Mailer::Emailit => Err("this mailer is not an API transport".to_owned()),
    }
}

/// Each address as `Name <email>` (or the email alone).
pub fn displays(list: &[Address]) -> Vec<String> {
    list.iter().map(Address::display).collect()
}

/// Each address's email, without the name.
pub fn emails(list: &[Address]) -> Vec<String> {
    list.iter().map(|a| a.email.clone()).collect()
}

/// An address as `{"email": ..., "name": ...}`, the name only when there is one.
pub fn named(address: &Address) -> Value {
    match &address.name {
        Some(name) => json!({"email": address.email, "name": name}),
        None => json!({"email": address.email}),
    }
}

/// A list of addresses as `{"email", "name"}` objects.
pub fn named_list(list: &[Address]) -> Vec<Value> {
    list.iter().map(named).collect()
}

/// Headers as a JSON object `{name: value}`.
pub fn headers_object(headers: &[(String, String)]) -> Value {
    Value::Object(
        headers
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect(),
    )
}

/// Headers as `[{"name": ..., "value": ...}]`.
pub fn headers_list(headers: &[(String, String)]) -> Vec<Value> {
    headers
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
}
