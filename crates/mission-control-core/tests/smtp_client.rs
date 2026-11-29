//! MC-T49: the SMTP client behind `smtp-send`, against a fake server on this machine. Nothing
//! reaches a real server: every test listens on 127.0.0.1 and answers the conversation itself.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mission_control_core::plugins::AuthMechanism;
use mission_control_core::plugins::{SmtpConfig, SmtpEncryption, smtp_send};

const MESSAGE: &str = r#"{"from":"Mission Control <noreply@example.test>","to":["ada@example.test"],"cc":["cc@example.test"],"bcc":["hidden@example.test"],"subject":"Hi","text":"line one\n.a dot line","headers":[]}"#;

/// What the fake server saw, in order: each command line, then the message data.
struct Seen {
    commands: Vec<String>,
    data: String,
}

/// Serves one conversation on a random loopback port. `auth` is the mechanism the server offers
/// (`PLAIN`, `LOGIN` or none) and `accept_password` is the password it accepts.
fn fake_server(auth: &'static str, accept_password: &'static str) -> (u16, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut commands = Vec::new();
        let mut captured = String::new();
        let mut line = String::new();
        let send = |w: &mut std::net::TcpStream, s: &str| {
            w.write_all(format!("{s}\r\n").as_bytes()).unwrap();
        };
        send(&mut writer, "220 fake.example ESMTP");
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let cmd = line.trim_end().to_owned();
            commands.push(cmd.clone());
            let upper = cmd.to_ascii_uppercase();
            if upper.starts_with("EHLO") {
                send(&mut writer, "250-fake.example");
                if auth != "none" {
                    send(&mut writer, &format!("250-AUTH {auth}"));
                }
                send(&mut writer, "250 SIZE 10485760");
            } else if upper.starts_with("AUTH PLAIN") {
                let token = cmd.split_whitespace().nth(2).unwrap_or("");
                let decoded = STANDARD.decode(token).unwrap_or_default();
                let expected = format!("\0ada\0{accept_password}");
                if decoded == expected.as_bytes() {
                    send(&mut writer, "235 2.7.0 Authentication successful");
                } else {
                    send(&mut writer, "535 5.7.8 Authentication credentials invalid");
                }
            } else if upper == "AUTH LOGIN" {
                send(&mut writer, "334 VXNlcm5hbWU6");
                line.clear();
                reader.read_line(&mut line).unwrap();
                commands.push("<user>".into());
                send(&mut writer, "334 UGFzc3dvcmQ6");
                line.clear();
                reader.read_line(&mut line).unwrap();
                commands.push("<password>".into());
                let pass = STANDARD.decode(line.trim()).unwrap_or_default();
                if pass == accept_password.as_bytes() {
                    send(&mut writer, "235 2.7.0 Authentication successful");
                } else {
                    send(&mut writer, "535 5.7.8 Authentication credentials invalid");
                }
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                send(&mut writer, "250 2.1.0 Ok");
            } else if upper == "DATA" {
                send(&mut writer, "354 End data with <CR><LF>.<CR><LF>");
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == ".\r\n" {
                        break;
                    }
                    captured.push_str(&line);
                }
                send(&mut writer, "250 2.0.0 Ok: queued as FAKE49");
            } else if upper == "QUIT" {
                send(&mut writer, "221 2.0.0 Bye");
                break;
            } else {
                send(&mut writer, "500 5.5.1 Unknown command");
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
