//! MC-T49: the SMTP client behind `smtp-send`, against a fake server on this machine. Nothing
//! reaches a real server: every test listens on 127.0.0.1 and answers the conversation itself.
//! TLS tests use a test-only CA and certificate (tests/fixtures/smtp, not secrets).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mission_control_core::plugins::AuthMechanism;
use mission_control_core::plugins::{
    SmtpConfig, SmtpEncryption, smtp_probe, smtp_probe_with_roots, smtp_send, smtp_send_with_roots,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

const MESSAGE: &str = r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["cc@example.test"],"bcc":["hidden@example.test"],"subject":"Hi","text":"line one\n.a dot line","headers":[]}"#;

/// What the fake server saw, in order: each command line, then the message data.
struct Seen {
    commands: Vec<String>,
    data: String,
}

/// How the fake server secures the connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Plain text, no STARTTLS offered.
    Plain,
    /// Plain text, STARTTLS offered and then upgraded.
    StartTls,
    /// TLS from the first byte (port 465 style).
    Implicit,
}

/// The socket, plain until the server switches it to TLS. The client sends nothing between the
/// server's `220` to STARTTLS and the handshake, so no buffered bytes are lost in the switch.
struct Link {
    raw: TcpStream,
    tls: Option<StreamOwned<ServerConnection, TcpStream>>,
}

impl Link {
    fn start_tls(&mut self, config: Arc<ServerConfig>) -> std::io::Result<()> {
        let conn = ServerConnection::new(config).map_err(std::io::Error::other)?;
        self.tls = Some(StreamOwned::new(conn, self.raw.try_clone()?));
        Ok(())
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.tls {
            Some(t) => t.read(buf),
            None => self.raw.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match &mut self.tls {
            Some(t) => t.write(buf),
            None => self.raw.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.tls {
            Some(t) => t.flush(),
            None => self.raw.flush(),
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/smtp")
        .join(name)
}

/// The test CA's certificate: the client trusts it, and only it, in the TLS tests.
fn test_ca() -> CertificateDer<'static> {
    CertificateDer::from_pem_file(fixture("ca.pem")).expect("the test CA is readable")
}

fn server_tls() -> Arc<ServerConfig> {
    let certs = CertificateDer::pem_file_iter(fixture("server.pem"))
        .expect("the test certificate is readable")
        .map(|c| c.expect("a certificate in the test file"))
        .collect();
    let key =
        PrivateKeyDer::from_pem_file(fixture("server.key")).expect("the test key is readable");
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
            .expect("the TLS versions are supported")
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .expect("the test certificate and key match");
    Arc::new(config)
}

/// Serves one conversation on a random loopback port. `auth` is the mechanism the server offers
/// (`PLAIN`, `LOGIN` or none) and `accept_password` is the password it accepts.
fn fake_server(auth: &'static str, accept_password: &'static str) -> (u16, mpsc::Receiver<Seen>) {
    fake_server_mode(Mode::Plain, auth, accept_password)
}

fn fake_server_mode(
    mode: Mode,
    auth: &'static str,
    accept_password: &'static str,
) -> (u16, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut link = Link {
            raw: stream,
            tls: None,
        };
        if mode == Mode::Implicit {
            link.start_tls(server_tls()).unwrap();
        }
        let mut reader = BufReader::new(link);
        let mut encrypted = mode == Mode::Implicit;
        let mut commands = Vec::new();
        let mut captured = String::new();
        let mut line = String::new();
        let send = |w: &mut Link, s: &str| {
            w.write_all(format!("{s}\r\n").as_bytes()).unwrap();
        };
        send(reader.get_mut(), "220 fake.example ESMTP");
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let cmd = line.trim_end().to_owned();
            commands.push(cmd.clone());
            let upper = cmd.to_ascii_uppercase();
            if upper.starts_with("EHLO") {
                let w = reader.get_mut();
                send(w, "250-fake.example");
                if mode == Mode::StartTls && !encrypted {
                    send(w, "250-STARTTLS");
                }
                if auth != "none" {
                    send(w, &format!("250-AUTH {auth}"));
                }
                send(w, "250 SIZE 10485760");
            } else if upper == "STARTTLS" && mode == Mode::StartTls && !encrypted {
                send(reader.get_mut(), "220 2.0.0 Ready to start TLS");
                reader.get_mut().start_tls(server_tls()).unwrap();
                encrypted = true;
            } else if upper.starts_with("AUTH PLAIN") {
                let token = cmd.split_whitespace().nth(2).unwrap_or("");
                let decoded = STANDARD.decode(token).unwrap_or_default();
                let expected = format!("\0ada\0{accept_password}");
                let ok = decoded == expected.as_bytes();
                send(
                    reader.get_mut(),
                    if ok {
                        "235 2.7.0 Authentication successful"
                    } else {
                        "535 5.7.8 Authentication credentials invalid"
                    },
                );
            } else if upper == "AUTH LOGIN" {
                send(reader.get_mut(), "334 VXNlcm5hbWU6");
                line.clear();
                reader.read_line(&mut line).unwrap();
                commands.push("<user>".into());
                send(reader.get_mut(), "334 UGFzc3dvcmQ6");
                line.clear();
                reader.read_line(&mut line).unwrap();
                commands.push("<password>".into());
                let pass = STANDARD.decode(line.trim()).unwrap_or_default();
                let ok = pass == accept_password.as_bytes();
                send(
                    reader.get_mut(),
                    if ok {
                        "235 2.7.0 Authentication successful"
                    } else {
                        "535 5.7.8 Authentication credentials invalid"
                    },
                );
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                send(reader.get_mut(), "250 2.1.0 Ok");
            } else if upper == "DATA" {
                send(reader.get_mut(), "354 End data with <CR><LF>.<CR><LF>");
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == ".\r\n" {
                        break;
                    }
                    captured.push_str(&line);
                }
                send(reader.get_mut(), "250 2.0.0 Ok: queued as FAKE49");
            } else if upper == "QUIT" {
                send(reader.get_mut(), "221 2.0.0 Bye");
                break;
            } else {
                send(reader.get_mut(), "500 5.5.1 Unknown command");
            }
        }
        // Reported once the conversation is over, so QUIT is in the commands too.
        tx.send(Seen {
            commands,
            data: captured,
        })
        .unwrap();
    });
    (port, rx)
}

fn config(port: u16, auth: AuthMechanism, password: Option<&str>) -> SmtpConfig {
    SmtpConfig {
        host: "127.0.0.1".into(),
        port,
        encryption: SmtpEncryption::None,
        username: Some("ada".into()),
        password: password.map(str::to_owned),
        auth,
    }
}

#[test]
fn sends_with_plain_auth_and_returns_the_queue_id() {
    let (port, seen) = fake_server("PLAIN LOGIN", "s3cret-49");
    let id = smtp_send(
        &config(port, AuthMechanism::Plain, Some("s3cret-49")),
        MESSAGE,
    )
    .expect("sent");
    assert_eq!(id, "2.0.0 Ok: queued as FAKE49");
    let seen = seen.recv().unwrap();
    assert!(seen.commands[0].starts_with("EHLO "));
    assert!(
        seen.commands
            .iter()
            .any(|c| c == "MAIL FROM:<noreply@example.test>")
    );
    assert!(
        seen.commands
            .iter()
            .any(|c| c == "RCPT TO:<ada@example.test>")
    );
    assert!(
        seen.commands
            .iter()
            .any(|c| c == "RCPT TO:<cc@example.test>")
    );
    assert!(
        seen.commands
            .iter()
            .any(|c| c == "RCPT TO:<hidden@example.test>")
    );
    assert_eq!(seen.commands.last().unwrap(), "QUIT");
    // Bcc is an envelope recipient only; the data has no Bcc header, and the lone dot is doubled.
    assert!(!seen.data.contains("hidden@"));
    assert!(seen.data.contains("Subject: Hi\r\n"));
    assert!(seen.data.contains("Cc: cc@example.test\r\n"));
}

#[test]
fn the_message_body_is_base64_with_no_bare_lone_dot() {
    let (port, seen) = fake_server("PLAIN", "pw");
    smtp_send(&config(port, AuthMechanism::Plain, Some("pw")), MESSAGE).expect("sent");
    let seen = seen.recv().unwrap();
    // The body line "line one\n.a dot line" is base64 here, so the dot never starts a line.
    let body = seen.data.split("\r\n\r\n").nth(1).unwrap_or("");
    let decoded = String::from_utf8(
        STANDARD
            .decode(body.lines().filter(|l| !l.is_empty()).collect::<String>())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(decoded, "line one\n.a dot line");
}

#[test]
fn sends_with_login_auth() {
    let (port, seen) = fake_server("LOGIN", "pw49");
    let id = smtp_send(&config(port, AuthMechanism::Login, Some("pw49")), MESSAGE).expect("sent");
    assert_eq!(id, "2.0.0 Ok: queued as FAKE49");
    let seen = seen.recv().unwrap();
    assert!(seen.commands.iter().any(|c| c == "AUTH LOGIN"));
}

#[test]
fn a_refused_password_is_an_error_that_never_shows_it() {
    let (port, _seen) = fake_server("PLAIN", "right");
    let error = smtp_send(
        &config(port, AuthMechanism::Plain, Some("wrong-49")),
        MESSAGE,
    )
    .expect_err("refused");
    assert!(error.contains("535"), "{error}");
    assert!(!error.contains("wrong-49"), "{error}");
}

#[test]
fn a_server_that_does_not_offer_the_mechanism_is_refused_before_login() {
    let (port, _seen) = fake_server("LOGIN", "pw");
    let error =
        smtp_send(&config(port, AuthMechanism::Plain, Some("pw")), MESSAGE).expect_err("refused");
    assert!(error.contains("does not offer AUTH PLAIN"), "{error}");
}

#[test]
fn a_password_is_not_sent_over_plain_text_to_another_host() {
    let mut c = config(1, AuthMechanism::Plain, Some("pw"));
    c.host = "mail.example.test".into();
    let error = smtp_send(&c, MESSAGE).expect_err("refused");
    assert!(error.contains("only over TLS"), "{error}");
}

#[test]
fn a_message_without_a_sender_is_refused_before_connecting() {
    let (port, _seen) = fake_server("PLAIN", "pw");
    let mut c = config(port, AuthMechanism::Plain, Some("pw"));
    c.username = None;
    let error = smtp_send(&c, r#"{"to":["a@example.test"],"subject":"x","text":"t"}"#)
        .expect_err("refused");
    assert!(error.contains("no sender"), "{error}");
}

fn tls_config(port: u16, encryption: SmtpEncryption) -> SmtpConfig {
    SmtpConfig {
        host: "127.0.0.1".into(),
        port,
        encryption,
        username: Some("ada".into()),
        password: Some("s3cret-49".into()),
        auth: AuthMechanism::Plain,
    }
}

#[test]
fn starttls_upgrades_the_connection_before_it_authenticates() {
    let (port, seen) = fake_server_mode(Mode::StartTls, "PLAIN", "s3cret-49");
    let id = smtp_send_with_roots(
        &tls_config(port, SmtpEncryption::StartTls),
        MESSAGE,
        &[test_ca()],
    )
    .expect("the message is sent over STARTTLS");
    assert!(id.contains("FAKE49"), "{id}");
    let seen = seen.recv().unwrap();
    let starttls = seen
        .commands
        .iter()
        .position(|c| c == "STARTTLS")
        .expect("the client asked for STARTTLS");
    let auth = seen
        .commands
        .iter()
        .position(|c| c.starts_with("AUTH PLAIN"))
        .expect("the client authenticated");
    assert!(starttls < auth, "AUTH must come after the upgrade");
    let ehlos = seen
        .commands
        .iter()
        .filter(|c| c.starts_with("EHLO"))
        .count();
    assert_eq!(ehlos, 2, "EHLO again after STARTTLS");
    assert!(seen.data.contains("Subject: Hi"), "{}", seen.data);
}

#[test]
fn implicit_tls_sends_from_the_first_byte() {
    let (port, seen) = fake_server_mode(Mode::Implicit, "PLAIN", "s3cret-49");
    let id = smtp_send_with_roots(
        &tls_config(port, SmtpEncryption::Tls),
        MESSAGE,
        &[test_ca()],
    )
    .expect("the message is sent over implicit TLS");
    assert!(id.contains("FAKE49"), "{id}");
    let seen = seen.recv().unwrap();
    assert!(!seen.commands.iter().any(|c| c == "STARTTLS"));
    assert!(seen.commands.iter().any(|c| c.starts_with("AUTH PLAIN")));
}

#[test]
fn starttls_with_a_certificate_nobody_trusts_is_refused() {
    let (port, _seen) = fake_server_mode(Mode::StartTls, "PLAIN", "s3cret-49");
    let error = smtp_send_with_roots(&tls_config(port, SmtpEncryption::StartTls), MESSAGE, &[])
        .expect_err("an untrusted certificate is refused");
    assert!(!error.contains("s3cret-49"), "{error}");
}

#[test]
fn implicit_tls_with_a_certificate_nobody_trusts_is_refused() {
    let (port, _seen) = fake_server_mode(Mode::Implicit, "PLAIN", "s3cret-49");
    let error = smtp_send_with_roots(&tls_config(port, SmtpEncryption::Tls), MESSAGE, &[])
        .expect_err("an untrusted certificate is refused");
    assert!(!error.contains("s3cret-49"), "{error}");
}

#[test]
fn starttls_to_a_server_that_does_not_offer_it_is_refused_before_login() {
    let (port, _seen) = fake_server_mode(Mode::Plain, "PLAIN", "s3cret-49");
    let error = smtp_send_with_roots(
        &tls_config(port, SmtpEncryption::StartTls),
        MESSAGE,
        &[test_ca()],
    )
    .expect_err("the server does not offer STARTTLS");
    assert!(error.contains("STARTTLS"), "{error}");
    assert!(!error.contains("s3cret-49"));
}

#[test]
fn the_probe_reports_starttls_and_auth_without_logging_in() {
    let (port, seen) = fake_server_mode(Mode::StartTls, "PLAIN LOGIN", "s3cret-49");
    let probe = smtp_probe_with_roots(&tls_config(port, SmtpEncryption::StartTls), &[test_ca()])
        .expect("the probe reaches the server");
    assert!(probe.encrypted && probe.starttls_offered);
    assert_eq!(probe.auth, ["PLAIN", "LOGIN"]);
    assert!(
        probe.greeting.contains("fake.example"),
        "{}",
        probe.greeting
    );
    let seen = seen.recv().unwrap();
    assert!(seen.commands.iter().any(|c| c == "STARTTLS"));
    assert!(
        !seen.commands.iter().any(|c| c.starts_with("AUTH")),
        "no login in a probe"
    );
    assert!(!seen.data.contains("MAIL FROM"), "nothing is sent");
}

#[test]
fn the_probe_of_an_implicit_tls_server_is_encrypted_from_the_start() {
    let (port, _seen) = fake_server_mode(Mode::Implicit, "PLAIN", "s3cret-49");
    let probe = smtp_probe_with_roots(&tls_config(port, SmtpEncryption::Tls), &[test_ca()])
        .expect("the probe reaches the server");
    assert!(probe.encrypted);
    assert!(!probe.starttls_offered);
}

#[test]
fn the_probe_of_a_plain_server_is_not_encrypted() {
    let (port, _seen) = fake_server_mode(Mode::Plain, "PLAIN", "s3cret-49");
    let probe = smtp_probe(&config(
        port,
        mission_control_core::plugins::AuthMechanism::Plain,
        None,
    ))
    .expect("the probe reaches the server");
    assert!(!probe.encrypted);
    assert_eq!(probe.auth, ["PLAIN"]);
}
