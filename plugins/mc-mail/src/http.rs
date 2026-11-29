//! The request and answer shapes of the host's `http-request` import (MC-T49). The API
//! transports and Emailit build an [`HttpRequest`] and read an [`HttpResponse`].

use serde_json::Value;

/// The request the host's `http-request` import is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method.
    pub method: &'static str,
    /// The full URL.
    pub url: String,
    /// The headers, in order.
    pub headers: Vec<(String, String)>,
    /// The body (empty for none), as bytes: a multipart body may carry binary attachments.
    pub body: Vec<u8>,
    /// The timeout, in milliseconds.
    pub timeout_ms: u32,
}

/// The answer of `http-request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// The response headers.
    pub headers: Vec<(String, String)>,
    /// The body, as text (lossy).
    pub body: String,
}

impl HttpRequest {
    /// The body as text (lossy), for reading a request in a test or a log.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

impl HttpResponse {
    /// A header's value, matched without regard to case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The body as JSON; `null` when it is not JSON.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}
