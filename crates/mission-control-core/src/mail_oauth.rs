//! OAuth for the mail plugin's Gmail and Outlook transports (MC-T49, phase c). The admin
//! connects an account once: the site sends the admin to the provider, the provider sends the
//! admin back with a code, and the code is exchanged for a refresh token. The refresh token is
//! kept as the site option named for it (`GMAIL_REFRESH_TOKEN`, `OUTLOOK_REFRESH_TOKEN`), which
//! the plugin reads through `config-get` and exchanges for an access token at each send. The
//! client id is a site option (`GMAIL_CLIENT_ID`); the client secret is an environment variable
//! (`GMAIL_CLIENT_SECRET`), and no value of any of them is ever printed.
//!
//! Note: the refresh token is stored as an option, not encrypted at rest (there is no encryption
//! helper in the core yet). The owner decides on that (see the report).

use std::time::Duration;

use serde_json::Value;

/// A provider's OAuth settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// The slug in URLs: `gmail` or `outlook`.
    pub slug: &'static str,
    /// The name the admin sees.
    pub label: &'static str,
    /// The authorization endpoint.
    pub auth_url: &'static str,
    /// The token endpoint.
    pub token_url: &'static str,
    /// The scope asked for.
    pub scope: &'static str,
    /// Extra authorization parameters.
    pub extra_params: &'static [(&'static str, &'static str)],
    /// The option that holds the client id.
    pub client_id_option: &'static str,
    /// The environment variable that holds the client secret.
    pub client_secret_option: &'static str,
    /// The option that holds the refresh token.
    pub refresh_option: &'static str,
    /// The option that holds the state of a connection in progress.
    pub state_option: &'static str,
}

/// Gmail (Google): the Gmail API's full access scope, offline, with consent every time so a
/// refresh token is given.
pub const GMAIL: Provider = Provider {
    slug: "gmail",
    label: "Gmail",
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    scope: "https://mail.google.com/",
    extra_params: &[("access_type", "offline"), ("prompt", "consent")],
    client_id_option: "GMAIL_CLIENT_ID",
    client_secret_option: "GMAIL_CLIENT_SECRET",
    refresh_option: "GMAIL_REFRESH_TOKEN",
    state_option: "MAIL_OAUTH_STATE_GMAIL",
};

/// Outlook (Microsoft): Microsoft Graph's `Mail.Send`, with `offline_access` for a refresh token.
pub const OUTLOOK: Provider = Provider {
    slug: "outlook",
    label: "Outlook",
    auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scope: "offline_access https://graph.microsoft.com/Mail.Send",
    extra_params: &[("prompt", "select_account")],
    client_id_option: "OUTLOOK_CLIENT_ID",
    client_secret_option: "OUTLOOK_CLIENT_SECRET",
    refresh_option: "OUTLOOK_REFRESH_TOKEN",
    state_option: "MAIL_OAUTH_STATE_OUTLOOK",
};

/// The provider with `slug`, if there is one.
pub fn provider(slug: &str) -> Option<Provider> {
    match slug {
        "gmail" => Some(GMAIL),
        "outlook" => Some(OUTLOOK),
        _ => None,
    }
}

/// Percent-encodes a query value (unreserved characters stay).
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The URL the admin is sent to for `provider`: the client id, the redirect back to
/// `redirect_uri`, the scope, the `state` that must come back, and the provider's extra
/// parameters.
pub fn authorize_url(
    provider: &Provider,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
) -> String {
    let mut params = vec![
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", provider.scope),
        ("state", state),
    ];
    params.extend(provider.extra_params.iter().copied());
    let query: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    format!("{}?{}", provider.auth_url, query.join("&"))
}

/// Exchanges the authorization `code` for a refresh token at `token_url` (the provider's token
/// endpoint; a test passes its own). Returns the refresh token only. The error never holds the
/// code, the secret or a token.
///
/// # Errors
///
/// The request could not be sent, the provider refused it, or it gave no refresh token.
pub fn exchange_code(
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "the token request could not be prepared".to_owned())?;
    let response = client
        .post(token_url)
        .header("Accept", "application/json")
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ])
        .send()
        .map_err(|_| "the provider could not be reached".to_owned())?;
    let status = response.status();
    let text = response.text().unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let reason = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        return Err(format!(
            "the provider refused the connection ({}): {}",
            status.as_u16(),
            reason.chars().take(200).collect::<String>()
        ));
    }
    body.get("refresh_token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            "the provider gave no refresh token: connect again and allow access".to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    /// A fake token endpoint: answers one request with `status` and `body`, and reports the
    /// request's body back.
    fn fake_token_endpoint(status: u16, body: &'static str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            // Read until the headers and the form body (Content-Length) have arrived.
            loop {
                let n = stream.read(&mut buf).unwrap();
                received.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&received).into_owned();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let length = text[..head_end]
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if text.len() >= head_end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            // A test that does not read the request has dropped the receiver: that is fine.
            let _ = tx.send(String::from_utf8_lossy(&received).into_owned());
            let reply = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });
        (url, rx)
    }

    #[test]
    fn the_authorize_url_asks_for_the_scope_offline_with_the_state() {
        let url = authorize_url(&GMAIL, "client-49.apps", "https://site.test/cb", "st-49");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(
            url.contains("client_id=client%2D49.apps") || url.contains("client_id=client-49.apps")
        );
        assert!(url.contains("redirect_uri=https%3A%2F%2Fsite.test%2Fcb"));
        assert!(url.contains("scope=https%3A%2F%2Fmail.google.com%2F"));
        assert!(url.contains("state=st-49"));
        assert!(url.contains("access_type=offline"));
        let outlook = authorize_url(&OUTLOOK, "id", "https://site.test/cb", "s");
        assert!(outlook.contains("offline_access"));
        assert!(outlook.contains("Mail.Send"));
    }

    #[test]
    fn the_code_is_exchanged_for_the_refresh_token_at_the_token_endpoint() {
        let (url, received) =
            fake_token_endpoint(200, r#"{"access_token":"at-49","refresh_token":"rt-49"}"#);
        let refresh = exchange_code(
            &url,
            "client-49",
            "secret-49",
            "code-49",
            "https://site.test/cb",
        )
        .unwrap();
        assert_eq!(refresh, "rt-49");
        let request = received.recv().unwrap();
        assert!(request.contains("grant_type=authorization_code"));
        assert!(request.contains("code=code-49"));
        assert!(request.contains("client_secret=secret-49"));
    }

    #[test]
    fn a_refused_exchange_says_why_and_shows_no_secret() {
        let (url, _) = fake_token_endpoint(
            400,
            r#"{"error":"invalid_grant","error_description":"Bad code"}"#,
        );
        let why = exchange_code(
            &url,
            "client-49",
            "secret-49",
            "code-49",
            "https://site.test/cb",
        )
        .unwrap_err();
        assert!(why.contains("400") && why.contains("Bad code"), "{why}");
        assert!(!why.contains("secret-49") && !why.contains("code-49"));
    }

    #[test]
    fn an_answer_without_a_refresh_token_is_an_error() {
        let (url, _) = fake_token_endpoint(200, r#"{"access_token":"at-49"}"#);
        let why = exchange_code(&url, "c", "s", "code", "https://site.test/cb").unwrap_err();
        assert!(why.contains("no refresh token"));
    }

    #[test]
    fn the_provider_slugs_are_gmail_and_outlook() {
        assert_eq!(provider("gmail"), Some(GMAIL));
        assert_eq!(provider("outlook"), Some(OUTLOOK));
        assert_eq!(provider("yahoo"), None);
    }
}
