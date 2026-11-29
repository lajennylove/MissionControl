//! The OAuth refresh of the Gmail and Outlook transports (MC-T49, phase c). The site keeps a
//! refresh token (an option the admin's connection saved); each send exchanges it for an access
//! token at the provider's token endpoint, with the client id and secret, and uses that. Nothing
//! is cached in the plugin: a refresh per send is simple and keeps no token in memory.

use crate::api::{call, check_status, form_post, id_text};
use crate::http::{HttpRequest, HttpResponse};

/// The settings the transports read through `config-get`.
pub struct Connection {
    /// The client id (a site setting).
    pub client_id: String,
    /// The client secret (`GMAIL_CLIENT_SECRET` or `OUTLOOK_CLIENT_SECRET`).
    pub client_secret: String,
    /// The refresh token the connection saved.
    pub refresh_token: String,
}

impl Connection {
    /// Reads the three values, naming each variable in the error when it is missing.
    ///
    /// # Errors
    ///
    /// A value is not set.
    pub fn from_config(
        provider: &str,
        config: &dyn Fn(&str) -> Option<String>,
        client_id_name: &str,
        secret_name: &str,
        refresh_name: &str,
    ) -> Result<Self, String> {
        let need = |name: &str| {
            crate::api::env_value(config, name).ok_or_else(|| {
                format!("{provider} is not connected: set {name}, or connect the account in the Mail settings")
            })
        };
        Ok(Self {
            client_id: need(client_id_name)?,
            client_secret: need(secret_name)?,
            refresh_token: need(refresh_name)?,
        })
    }

    /// The values that must never be shown.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.client_secret.clone(), self.refresh_token.clone()]
    }
}

/// The token request: a refresh with the refresh token, and the scope for Microsoft.
pub fn refresh_request(
    token_url: &str,
    connection: &Connection,
    scope: Option<&str>,
) -> HttpRequest {
    let mut fields = vec![
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("refresh_token".to_owned(), connection.refresh_token.clone()),
        ("client_id".to_owned(), connection.client_id.clone()),
        ("client_secret".to_owned(), connection.client_secret.clone()),
    ];
    if let Some(scope) = scope {
        fields.push(("scope".to_owned(), scope.to_owned()));
    }
    form_post(token_url, Vec::new(), &fields)
}

/// The access token from the refresh's answer.
///
/// # Errors
///
/// The provider refused the refresh, or the answer has no access token.
pub fn read_access_token(
    provider: &str,
    response: &HttpResponse,
    connection: &Connection,
) -> Result<String, String> {
    check_status(provider, response, &[200], &connection.secrets())?;
    response
        .json()
        .get("access_token")
        .and_then(id_text)
        .ok_or_else(|| format!("{provider} gave no access token: connect the account again"))
}

/// Refreshes the access token: one request, then the token.
///
/// # Errors
///
/// The request failed, or the refresh was refused.
pub fn access_token(
    provider: &str,
    token_url: &str,
    connection: &Connection,
    scope: Option<&str>,
    http: &dyn Fn(HttpRequest) -> Result<HttpResponse, String>,
) -> Result<String, String> {
    let response = call(
        http,
        refresh_request(token_url, connection, scope),
        &connection.secrets(),
    )?;
    read_access_token(provider, &response, connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn connection() -> Connection {
        Connection {
            client_id: "cid-49".into(),
            client_secret: "csec-49".into(),
            refresh_token: "rt-49".into(),
        }
    }

    #[test]
    fn the_refresh_sends_the_refresh_grant_and_reads_the_access_token() {
        let seen: RefCell<Vec<HttpRequest>> = RefCell::new(Vec::new());
        let http = |req: HttpRequest| {
            seen.borrow_mut().push(req);
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: r#"{"access_token":"at-49","expires_in":3599}"#.into(),
            })
        };
        let token =
            access_token("Gmail", "https://token.test/t", &connection(), None, &http).unwrap();
        assert_eq!(token, "at-49");
        let sent = seen.borrow()[0].body_text();
        assert!(sent.contains("grant_type=refresh_token"));
        assert!(sent.contains("refresh_token=rt-49"));
        assert!(sent.contains("client_secret=csec-49"));
        assert!(!sent.contains("scope="));
    }

    #[test]
    fn a_refused_refresh_is_an_error_without_the_secrets() {
        let refused = HttpResponse {
            status: 400,
            headers: Vec::new(),
            body: r#"{"error":"invalid_grant","error_description":"rt-49 expired"}"#.into(),
        };
        let why = read_access_token("Gmail", &refused, &connection()).unwrap_err();
        assert!(!why.contains("rt-49") && !why.contains("csec-49"), "{why}");
        assert!(why.contains("400"));
    }

    #[test]
    fn a_missing_connection_value_is_named_without_its_value() {
        let env = |name: &str| match name {
            "GMAIL_CLIENT_ID" => Some("cid-49".into()),
            _ => None,
        };
        let why = Connection::from_config(
            "Gmail",
            &env,
            "GMAIL_CLIENT_ID",
            "GMAIL_CLIENT_SECRET",
            "GMAIL_REFRESH_TOKEN",
        )
        .err()
        .unwrap();
        assert!(why.contains("GMAIL_CLIENT_SECRET"), "{why}");
    }
}
