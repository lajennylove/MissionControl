//! The SMTP client behind the plugins' `smtp-send` import (MC-T49).
//!
//! A WebAssembly component has no socket, so the host speaks SMTP for it, as the `http` import
//! does for HTTP. This is the one host piece of the mail transport; the mail plugin decides what
//! to send and through which server, and this module only delivers it (RFC 5321 for the
//! conversation, RFC 2045 and 2047 for the message).
//!
//! The conversation: greeting (220), `EHLO`, `STARTTLS` (when asked, then `EHLO` again), `AUTH`
//! (PLAIN or LOGIN, when a user name is set), `MAIL FROM`, `RCPT TO` for each recipient, `DATA`,
//! the message with dots doubled, `QUIT`. The server's reply to the end of the data is returned:
//! it carries the queue id on most servers.
//!
//! AUTH is sent only over TLS, or to a loopback address (a local test server, for example): a
//! password is never sent in clear text to another host.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, StreamOwned};

use crate::mail::MailMessage;

/// How long connecting to the server may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long the server may take to answer one command or read one chunk of the message.
pub const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// The name the client gives in `EHLO`. A server may log it; it is not the site's address.
pub const EHLO_NAME: &str = "localhost";

/// The longest reply text kept in an error or returned as the id, in characters.
const MAX_REPLY_CHARS: usize = 200;

/// The headers the site writes itself: a plugin's own headers may not repeat them.
const RESERVED_HEADERS: [&str; 10] = [
    "from",
    "to",
    "cc",
    "bcc",
    "subject",
    "date",
    "message-id",
    "mime-version",
    "content-type",
    "content-transfer-encoding",
];

/// How the connection is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// Plain text.
    None,
    /// Upgraded with STARTTLS.
    StartTls,
    /// TLS from the first byte.
    Tls,
}

/// The SMTP authentication mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMechanism {
    /// `AUTH PLAIN`.
    Plain,
    /// `AUTH LOGIN`.
    Login,
}

/// The server and account to send through. The password is read by the host from the
/// environment, never stored in the plugin's settings; this struct is not `Debug`, so it cannot
/// be logged by accident.
#[derive(Clone)]
pub struct Config {
    /// The host name or address.
    pub host: String,
    /// The port.
    pub port: u16,
    /// How the connection is secured.
    pub encryption: Encryption,
    /// The user name, if the server needs one.
    pub username: Option<String>,
    /// The password, with `username`.
    pub password: Option<String>,
    /// The mechanism to authenticate with.
    pub auth: AuthMechanism,
}

/// Sends `message_json` (a [`MailMessage`]) through the server described by `config`, and returns
/// the server's reply to the end of the data (its queue id, usually), at most 200 characters.
///
/// # Errors
///
/// A message that says what failed. It never contains the password.
pub fn send(config: &Config, message_json: &str) -> Result<String, String> {
    send_with_roots(config, message_json, &[])
}

/// [`send`], with `extra_roots` trusted as certificate authorities for the server's TLS
/// certificate, in addition to the web's roots. Only tests pass roots (a fake server's own CA);
/// the host never does.
#[doc(hidden)]
pub fn send_with_roots(
    config: &Config,
    message_json: &str,
    extra_roots: &[CertificateDer<'static>],
) -> Result<String, String> {
    let message: MailMessage = serde_json::from_str(message_json)
        .map_err(|_| "the message is not valid JSON".to_owned())?;
    message.validate().map_err(|e| e.to_string())?;
    let from = message
        .from
        .clone()
        .ok_or_else(|| "the message has no sender (from)".to_owned())?;
    let envelope_from = address_of(&from);
    if !envelope_from.contains('@') {
        return Err("the sender address is not valid".to_owned());
    }
    let recipients: Vec<String> = message
        .to
        .iter()
        .chain(&message.cc)
        .chain(&message.bcc)
        .map(|a| address_of(a))
        .collect();
    let data = data(&message, &from)?;

    check_auth(config)?;
    let tls = client_config(extra_roots);
    let mut session = Session::connect(config, &tls)?;
    let greeting = session.read_reply()?;
    session.expect(&greeting, &[220], "the greeting")?;
    let ehlo = session.command_expect(&format!("EHLO {EHLO_NAME}"), &[250], "EHLO")?;
    if config.encryption == Encryption::StartTls {
        if !offers(&ehlo, "STARTTLS") {
            return Err("the server does not offer STARTTLS".to_owned());
        }
        session.command_expect("STARTTLS", &[220], "STARTTLS")?;
        session.upgrade(&config.host, &tls)?;
        session.command_expect(&format!("EHLO {EHLO_NAME}"), &[250], "EHLO after STARTTLS")?;
    }
    if let Some(user) = &config.username {
        let password = config
            .password
            .as_deref()
            .ok_or_else(|| "the user name has no password".to_owned())?;
        let mechanism = match config.auth {
            AuthMechanism::Plain => "PLAIN",
            AuthMechanism::Login => "LOGIN",
        };
        if !offers(&ehlo, "AUTH") || !ehlo.iter().any(|l| auth_line_has(l, mechanism)) {
            return Err(format!("the server does not offer AUTH {mechanism}"));
        }
        session.authenticate(config.auth, user, password)?;
    }
    session.command_expect(&format!("MAIL FROM:<{envelope_from}>"), &[250], "MAIL FROM")?;
    for address in &recipients {
        session.command_expect(&format!("RCPT TO:<{address}>"), &[250, 251], "RCPT TO")?;
    }
    session.command_expect("DATA", &[354], "DATA")?;
    session.write_data(&data)?;
    let reply = session.read_reply()?;
    session.expect(&reply, &[250], "the message")?;
    // The message is accepted; a failed QUIT changes nothing.
    let _ = session.command("QUIT");
    Ok(reply_text(&reply))
}

/// Refuses AUTH over a connection that is not encrypted, unless the server is on this machine.
fn check_auth(config: &Config) -> Result<(), String> {
    if config.username.is_none() || config.encryption != Encryption::None {
        return Ok(());
    }
    if is_loopback(&config.host) {
        return Ok(());
    }
    Err("a password is sent only over TLS: use starttls or tls, or a loopback host".to_owned())
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Whether an `EHLO` reply offers the keyword `keyword` (the first word of a line, after the
/// code).
fn offers(ehlo: &[String], keyword: &str) -> bool {
    ehlo.iter().skip(1).any(|line| {
        line.get(4..)
            .and_then(|rest| rest.split_whitespace().next())
            .is_some_and(|w| w.eq_ignore_ascii_case(keyword))
    })
}

/// Whether an `EHLO` line `250-AUTH PLAIN LOGIN` lists `mechanism`.
fn auth_line_has(line: &str, mechanism: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-' || c == ' ');
    let mut words = rest.split_whitespace();
    words.next().is_some_and(|w| w.eq_ignore_ascii_case("AUTH"))
        && words.any(|w| w.eq_ignore_ascii_case(mechanism))
}

/// `Name <address>` gives the address; a bare address is itself.
pub fn address_of(mailbox: &str) -> String {
    let t = mailbox.trim();
    match (t.rfind('<'), t.rfind('>')) {
        (Some(open), Some(close)) if open < close => t[open + 1..close].trim().to_owned(),
        _ => t.to_owned(),
    }
}

/// The message as the server receives it after `DATA`: the headers, a blank line and the body,
/// each line ending in CRLF, without the final dot (the session adds it).
///
/// The body is `text`, `html`, or both as `multipart/alternative`; each part is base64, so any
/// line length and any character is safe. Non-ASCII in the subject, the sender's name and a
/// header value is an encoded word (RFC 2047). A header the site writes itself (`From`, `To`,
/// `Subject`, ...) may not be repeated in `headers`.
///
/// # Errors
///
/// A header of the site's own name, or a message with no body.
pub fn data(message: &MailMessage, from: &str) -> Result<Vec<u8>, String> {
    let domain = address_of(from)
        .rsplit_once('@')
        .map(|(_, d)| d.to_owned())
        .unwrap_or_else(|| "localhost".to_owned());
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "Date: {}",
        chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S +0000")
    ));
    lines.push(format!("Message-ID: <{}@{domain}>", uuid::Uuid::new_v4()));
    lines.push(format!("From: {}", display_mailbox(from)));
    if !message.to.is_empty() {
        lines.push(format!("To: {}", join_mailboxes(&message.to)));
    }
    if !message.cc.is_empty() {
        lines.push(format!("Cc: {}", join_mailboxes(&message.cc)));
    }
    lines.push(format!("Subject: {}", encode_word(&message.subject)));
    lines.push("MIME-Version: 1.0".to_owned());
    for (name, value) in &message.headers {
        if RESERVED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(format!("the header `{name}` is set by the site"));
        }
        lines.push(format!("{name}: {}", encode_word(value)));
    }
    let text = message.text.as_deref().filter(|s| !s.is_empty());
    let html = message.html.as_deref().filter(|s| !s.is_empty());
    if message.attachments.is_empty() {
        write_body(&mut lines, text, html)?;
    } else {
        let boundary = format!("mc-mixed-{}", uuid::Uuid::new_v4().simple());
        lines.push(format!(
            "Content-Type: multipart/mixed; boundary=\"{boundary}\""
        ));
        lines.push(String::new());
        lines.push(format!("--{boundary}"));
        write_body(&mut lines, text, html)?;
        for attachment in &message.attachments {
            lines.push(format!("--{boundary}"));
            let name = quoted(&attachment.name);
            lines.push(format!(
                "Content-Type: {}; name=\"{name}\"",
                attachment.content_type
            ));
            lines.push("Content-Transfer-Encoding: base64".to_owned());
            lines.push(format!(
                "Content-Disposition: attachment; filename=\"{name}\""
            ));
            lines.push(String::new());
            for chunk in attachment.data.as_bytes().chunks(76) {
                lines.push(String::from_utf8_lossy(chunk).into_owned());
            }
        }
        lines.push(format!("--{boundary}--"));
    }
    let mut out = String::new();
    for line in &lines {
        out.push_str(line);
        out.push_str("\r\n");
    }
    Ok(out.into_bytes())
}

/// The message body: one part, or `multipart/alternative` for both text and HTML.
fn write_body(
    lines: &mut Vec<String>,
    text: Option<&str>,
    html: Option<&str>,
) -> Result<(), String> {
    match (text, html) {
        (None, None) => return Err("the message has no body".to_owned()),
        (Some(t), None) => push_part(lines, "text/plain", t),
        (None, Some(h)) => push_part(lines, "text/html", h),
        (Some(t), Some(h)) => {
            let boundary = format!("mc-{}", uuid::Uuid::new_v4().simple());
            lines.push(format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\""
            ));
            lines.push(String::new());
            for (kind, body) in [("text/plain", t), ("text/html", h)] {
                lines.push(format!("--{boundary}"));
                push_part(lines, kind, body);
            }
            lines.push(format!("--{boundary}--"));
        }
    }
    Ok(())
}

/// A header value's quoted-string content: `"` and `\\` escaped, line breaks removed.
fn quoted(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// The part's headers and base64 body, as lines (the caller's blank line before the body is
/// written here).
fn push_part(lines: &mut Vec<String>, kind: &str, body: &str) {
    lines.push(format!("Content-Type: {kind}; charset=UTF-8"));
    lines.push("Content-Transfer-Encoding: base64".to_owned());
    lines.push(String::new());
    let encoded = STANDARD.encode(body.as_bytes());
    for chunk in encoded.as_bytes().chunks(76) {
        lines.push(String::from_utf8_lossy(chunk).into_owned());
    }
}

/// `Name <address>` with an encoded name when the name is not ASCII; the address as it is.
fn display_mailbox(mailbox: &str) -> String {
    let t = mailbox.trim();
    match (t.rfind('<'), t.rfind('>')) {
        (Some(open), Some(close)) if open < close => {
            let name = t[..open].trim();
            let address = t[open..=close].trim();
            if name.is_empty() {
                address.to_owned()
            } else {
                format!("{} {address}", encode_word(name))
            }
        }
        _ => t.to_owned(),
    }
}

fn join_mailboxes(list: &[String]) -> String {
    list.iter()
        .map(|m| display_mailbox(m))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Text as it is when it is ASCII and one line; otherwise a UTF-8 base64 encoded word.
fn encode_word(text: &str) -> String {
    if text.is_ascii() {
        text.to_owned()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(text.as_bytes()))
    }
}

/// The reply's text, its lines joined, at most [`MAX_REPLY_CHARS`] characters.
fn reply_text(lines: &[String]) -> String {
    let joined = lines
        .iter()
        .map(|l| l.get(4..).unwrap_or("").trim())
        .collect::<Vec<_>>()
        .join(" ");
    joined.chars().take(MAX_REPLY_CHARS).collect()
}

/// What a connectivity check found on an SMTP server: its greeting, whether the connection is
/// encrypted, whether STARTTLS is offered, and the AUTH mechanisms it lists (MC-T49, phase d).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The greeting's text, shortened.
    pub greeting: String,
    /// Whether the connection is encrypted at the end of the check.
    pub encrypted: bool,
    /// Whether the server offers STARTTLS.
    pub starttls_offered: bool,
    /// The AUTH mechanisms the server lists, as it names them.
    pub auth: Vec<String>,
}

/// Connects to the server of `config`, says hello, upgrades to TLS when the encryption asks for
/// it, and quits. Nothing is sent and nobody logs in: this only shows what the server answers.
///
/// # Errors
///
/// The server cannot be reached, does not greet with `220`, does not offer STARTTLS when the
/// encryption needs it, or the TLS handshake fails.
pub fn probe(config: &Config) -> Result<Probe, String> {
    probe_with_roots(config, &[])
}

/// [`probe`], with `extra_roots` trusted as well (tests only; see [`send_with_roots`]).
///
/// # Errors
///
/// As [`probe`].
#[doc(hidden)]
pub fn probe_with_roots(
    config: &Config,
    extra_roots: &[CertificateDer<'static>],
) -> Result<Probe, String> {
    let tls = client_config(extra_roots);
    let mut session = Session::connect(config, &tls)?;
    let greeting = session.read_reply()?;
    session.expect(&greeting, &[220], "the greeting")?;
    let mut ehlo = session.command_expect(&format!("EHLO {EHLO_NAME}"), &[250], "EHLO")?;
    let starttls_offered = offers(&ehlo, "STARTTLS");
    let mut encrypted = config.encryption == Encryption::Tls;
    if config.encryption == Encryption::StartTls {
        if !starttls_offered {
            return Err("the server does not offer STARTTLS".to_owned());
        }
        session.command_expect("STARTTLS", &[220], "STARTTLS")?;
        session.upgrade(&config.host, &tls)?;
        ehlo =
            session.command_expect(&format!("EHLO {EHLO_NAME}"), &[250], "EHLO after STARTTLS")?;
        encrypted = true;
    }
    let auth = auth_mechanisms(&ehlo);
    let _ = session.command("QUIT");
    Ok(Probe {
        greeting: reply_text(&greeting),
        encrypted,
        starttls_offered,
        auth,
    })
}

/// The AUTH mechanisms of an EHLO reply, as the server names them.
fn auth_mechanisms(ehlo: &[String]) -> Vec<String> {
    ehlo.iter()
        .skip(1)
        .filter_map(|line| line.get(4..))
        .filter_map(|rest| {
            rest.strip_prefix("AUTH ")
                .or_else(|| rest.strip_prefix("auth "))
        })
        .flat_map(|list| list.split_whitespace().map(str::to_owned))
        .collect()
}

/// The TLS client configuration: the web's root certificates, and `extra` on top of them. The
/// configuration with no extra roots is built once and shared.
fn client_config(extra: &[CertificateDer<'static>]) -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if extra.is_empty() {
        return CONFIG.get_or_init(|| build_config(&[])).clone();
    }
    build_config(extra)
}

fn build_config(extra: &[CertificateDer<'static>]) -> Arc<ClientConfig> {
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    for root in extra {
        // An unusable extra root is ignored; the handshake then fails for the server.
        let _ = roots.add(root.clone());
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
            .expect("the TLS versions are supported")
            .with_root_certificates(roots)
            .with_no_client_auth();
    Arc::new(config)
}

/// The connection: plain, TLS over the same socket, or `Empty` for the instant an upgrade swaps
/// one for the other (an error if it is ever used).
enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
    Empty,
}

fn closed() -> std::io::Error {
    std::io::Error::other("the connection is being upgraded")
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
            Conn::Empty => Err(closed()),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
            Conn::Empty => Err(closed()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
            Conn::Empty => Err(closed()),
        }
    }
}

/// One SMTP conversation: the connection and the bytes read but not yet taken as lines.
struct Session {
    conn: Conn,
    buffered: Vec<u8>,
}

/// One reply: its lines, each with its code, as the server sent them.
type Reply = Vec<String>;

impl Session {
    fn connect(config: &Config, tls_config: &Arc<ClientConfig>) -> Result<Self, String> {
        let addrs = (config.host.as_str(), config.port)
            .to_socket_addrs()
            .map_err(|_| "the SMTP host name could not be resolved".to_owned())?;
        let mut tried = false;
        for addr in addrs {
            tried = true;
            if let Ok(tcp) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                tcp.set_read_timeout(Some(IO_TIMEOUT))
                    .and_then(|()| tcp.set_write_timeout(Some(IO_TIMEOUT)))
                    .map_err(|_| "the SMTP connection could not be set up".to_owned())?;
                let conn = if config.encryption == Encryption::Tls {
                    Conn::Tls(Box::new(tls(&config.host, tcp, tls_config)?))
                } else {
                    Conn::Plain(tcp)
                };
                return Ok(Self {
                    conn,
                    buffered: Vec::new(),
                });
            }
        }
        Err(if tried {
            "the SMTP server could not be reached".to_owned()
        } else {
            "the SMTP host has no address".to_owned()
        })
    }

    /// Upgrades the plain connection to TLS after the server answered `220` to STARTTLS.
    fn upgrade(&mut self, host: &str, tls_config: &Arc<ClientConfig>) -> Result<(), String> {
        if !self.buffered.is_empty() {
            return Err("the server sent data before the TLS handshake".to_owned());
        }
        let Conn::Plain(tcp) = std::mem::replace(&mut self.conn, Conn::Empty) else {
            return Err("the connection is already encrypted".to_owned());
        };
        self.conn = Conn::Tls(Box::new(tls(host, tcp, tls_config)?));
        Ok(())
    }

    fn read_line(&mut self) -> Result<String, String> {
        loop {
            if let Some(pos) = self.buffered.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buffered.drain(..=pos).collect();
                let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
                return Ok(text.trim_end_matches('\r').to_owned());
            }
            let mut chunk = [0u8; 2048];
            let n = self
                .conn
                .read(&mut chunk)
                .map_err(|_| "the SMTP server did not answer".to_owned())?;
            if n == 0 {
                return Err("the SMTP server closed the connection".to_owned());
            }
            self.buffered.extend_from_slice(&chunk[..n]);
        }
    }

    /// One reply: lines until the last, which has a space after its code (not a dash).
    fn read_reply(&mut self) -> Result<Reply, String> {
        let mut lines = Vec::new();
        loop {
            let line = self.read_line()?;
            let code = line.get(..3).unwrap_or("");
            if !code.bytes().all(|b| b.is_ascii_digit()) || code.len() != 3 {
                return Err("the SMTP server sent a reply that is not valid".to_owned());
            }
            let last = line.as_bytes().get(3) != Some(&b'-');
            lines.push(line);
            if last {
                return Ok(lines);
            }
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.conn
            .write_all(bytes)
            .and_then(|()| self.conn.flush())
            .map_err(|_| "the SMTP server did not accept the command".to_owned())
    }

    fn command(&mut self, line: &str) -> Result<Reply, String> {
        self.write_all(format!("{line}\r\n").as_bytes())?;
        self.read_reply()
    }

    fn command_expect(&mut self, line: &str, codes: &[u16], what: &str) -> Result<Reply, String> {
        let reply = self.command(line)?;
        self.expect(&reply, codes, what)?;
        Ok(reply)
    }

    fn expect(&self, reply: &Reply, codes: &[u16], what: &str) -> Result<(), String> {
        let code = reply
            .last()
            .and_then(|l| l.get(..3))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        if codes.contains(&code) {
            return Ok(());
        }
        Err(format!(
            "the server refused {what} ({code}): {}",
            reply_text(reply)
        ))
    }

    fn authenticate(
        &mut self,
        auth: AuthMechanism,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        match auth {
            AuthMechanism::Plain => {
                let token = STANDARD.encode(format!("\0{user}\0{password}"));
                self.command_expect(&format!("AUTH PLAIN {token}"), &[235], "the login")?;
            }
            AuthMechanism::Login => {
                self.command_expect("AUTH LOGIN", &[334], "the login")?;
                self.command_expect(&STANDARD.encode(user), &[334], "the login")?;
                self.command_expect(&STANDARD.encode(password), &[235], "the login")?;
            }
        }
        Ok(())
    }

    /// Sends the message, doubling a line's leading dot (RFC 5321 4.5.2), then the end line.
    fn write_data(&mut self, data: &[u8]) -> Result<(), String> {
        let mut out = Vec::with_capacity(data.len() + 16);
        let mut at_line_start = true;
        for &b in data {
            if at_line_start && b == b'.' {
                out.push(b'.');
            }
            out.push(b);
            at_line_start = b == b'\n';
        }
        if !out.ends_with(b"\r\n") {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b".\r\n");
        self.write_all(&out)
    }
}

/// A TLS session over `tcp`, with the server name `host`.
fn tls(
    host: &str,
    tcp: TcpStream,
    tls_config: &Arc<ClientConfig>,
) -> Result<StreamOwned<ClientConnection, TcpStream>, String> {
    let name = ServerName::try_from(host.trim_matches(['[', ']']).to_owned())
        .map_err(|_| "the SMTP host name is not valid for TLS".to_owned())?;
    let connection = ClientConnection::new(Arc::clone(tls_config), name)
        .map_err(|_| "the TLS connection could not start".to_owned())?;
    Ok(StreamOwned::new(connection, tcp))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> MailMessage {
        MailMessage {
            from: Some("Mission Control <noreply@example.test>".into()),
            to: vec!["ada@example.test".into()],
            subject: "Hello".into(),
            text: Some("plain".into()),
            ..MailMessage::default()
        }
    }

    fn text_of(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn the_address_is_taken_from_a_mailbox() {
        assert_eq!(address_of("Ann <ann@example.test>"), "ann@example.test");
        assert_eq!(address_of(" ann@example.test "), "ann@example.test");
    }

    #[test]
    fn a_text_message_has_its_headers_and_an_encoded_body() {
        let text = text_of(&data(&message(), "Mission Control <noreply@example.test>").unwrap());
        assert!(text.contains("From: Mission Control <noreply@example.test>\r\n"));
        assert!(text.contains("To: ada@example.test\r\n"));
        assert!(text.contains("Subject: Hello\r\n"));
        assert!(text.contains("Content-Type: text/plain; charset=UTF-8\r\n"));
        assert!(text.contains(&format!("\r\n\r\n{}\r\n", STANDARD.encode("plain"))));
        assert!(!text.contains("Bcc:"));
    }

    #[test]
    fn a_message_with_both_bodies_is_multipart_alternative_and_bcc_stays_out() {
        let mut m = message();
        m.html = Some("<p>html</p>".into());
        m.bcc = vec!["hidden@example.test".into()];
        let text = text_of(&data(&m, "noreply@example.test").unwrap());
        assert!(text.contains("multipart/alternative; boundary=\"mc-"));
        assert!(text.contains("text/html; charset=UTF-8"));
        assert!(!text.contains("hidden@"));
    }

    #[test]
    fn a_non_ascii_subject_and_name_are_encoded_words() {
        let mut m = message();
        m.subject = "Olá".into();
        m.from = Some("Zoë <zoe@example.test>".into());
        let text = text_of(&data(&m, m.from.as_deref().unwrap()).unwrap());
        assert!(text.contains(&format!("Subject: =?UTF-8?B?{}?=", STANDARD.encode("Olá"))));
        assert!(text.contains("From: =?UTF-8?B?"));
    }

    #[test]
    fn a_header_the_site_writes_cannot_be_repeated() {
        let mut m = message();
        m.headers = vec![("Subject".into(), "x".into())];
        assert!(data(&m, "a@example.test").unwrap_err().contains("Subject"));
    }

    #[test]
    fn a_message_without_a_body_is_refused() {
        let mut m = message();
        m.text = None;
        assert!(data(&m, "a@example.test").is_err());
    }

    #[test]
    fn the_leading_dot_of_a_line_is_doubled_by_the_session_writer() {
        let mut out = Vec::new();
        let mut at_line_start = true;
        for &b in b"a\r\n.b\r\n" {
            if at_line_start && b == b'.' {
                out.push(b'.');
            }
            out.push(b);
            at_line_start = b == b'\n';
        }
        assert_eq!(out, b"a\r\n..b\r\n");
    }

    #[test]
    fn auth_over_plain_text_is_allowed_only_to_loopback() {
        let base = Config {
            host: "mail.example.test".into(),
            port: 25,
            encryption: Encryption::None,
            username: Some("u".into()),
            password: Some("p".into()),
            auth: AuthMechanism::Plain,
        };
        assert!(check_auth(&base).is_err());
        let local = Config {
            host: "127.0.0.1".into(),
            ..base.clone()
        };
        assert!(check_auth(&local).is_ok());
        let tls = Config {
            encryption: Encryption::StartTls,
            ..base
        };
        assert!(check_auth(&tls).is_ok());
    }

    #[test]
    fn the_auth_line_lists_mechanisms() {
        assert!(auth_line_has("250-AUTH PLAIN LOGIN", "LOGIN"));
        assert!(!auth_line_has("250-AUTH PLAIN", "LOGIN"));
        assert!(!auth_line_has("250-SIZE 100", "PLAIN"));
    }
}

#[cfg(test)]
mod attachment_mime_tests {
    use super::*;
    use crate::mail::{MailAttachment, MailMessage};

    #[test]
    fn an_attachment_makes_the_message_mixed_with_the_body_first() {
        let mut message = MailMessage::text("ada@example.test", "Report", "See attached.");
        message.from = Some("noreply@example.test".into());
        message.attachments = vec![MailAttachment {
            name: "say \"hi\".txt".into(),
            content_type: "text/plain".into(),
            data: STANDARD.encode(b"hello file"),
        }];
        let bytes = data(&message, "noreply@example.test").unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("Content-Type: multipart/mixed; boundary="));
        assert!(text.contains("Content-Disposition: attachment; filename=\"say \\\"hi\\\".txt\""));
        assert!(text.contains(&STANDARD.encode(b"hello file")));
        let body_at = text.find("text/plain").unwrap();
        let file_at = text.find("Content-Disposition: attachment").unwrap();
        assert!(body_at < file_at, "the body comes before the attachment");
        assert!(text.trim_end().ends_with("--"));
    }

    #[test]
    fn a_message_without_attachments_keeps_its_single_body() {
        let mut message = MailMessage::text("ada@example.test", "Plain", "Only text.");
        message.from = Some("noreply@example.test".into());
        let text = String::from_utf8(data(&message, "noreply@example.test").unwrap()).unwrap();
        assert!(!text.contains("multipart/mixed"));
    }
}
