//! MC-T49, end to end: the built Mail plugin component, loaded in the host, sends a mail through
//! the SMTP client to a fake server on this machine. Nothing else is reached.
//!
//! Ignored by default: it needs the built component. Build it first (see
//! `plugins/mc-mail` in the MC-T49 report), then:
//!
//! ```text
//! MC_MAIL_COMPONENT=/path/to/mc_mail.component.wasm cargo test -p mission-control-core \
//!     --test plugin_mail_component -- --ignored
//! ```

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use mission_control_core::hooks::Hooks;
use mission_control_core::mail::{MailMessage, mc_send_mail};
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{Manifest, PluginHost};
use mission_control_testing::{create_users_table, database};

/// A fake SMTP server with no AUTH: it answers one conversation and returns the data it got.
fn fake_server() -> (u16, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut data = String::new();
        let mut line = String::new();
        let say = |w: &mut std::net::TcpStream, s: &str| {
            w.write_all(format!("{s}\r\n").as_bytes()).unwrap()
        };
        say(&mut writer, "220 fake.example ESMTP");
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let cmd = line.trim_end().to_ascii_uppercase();
            if cmd.starts_with("EHLO") {
                say(&mut writer, "250 fake.example");
            } else if cmd.starts_with("MAIL FROM") || cmd.starts_with("RCPT TO") {
                say(&mut writer, "250 2.1.0 Ok");
            } else if cmd == "DATA" {
                say(&mut writer, "354 go ahead");
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == ".\r\n" {
                        break;
                    }
                    data.push_str(&line);
                }
                say(&mut writer, "250 2.0.0 Ok: queued as MCMAIL49");
            } else if cmd == "QUIT" {
                say(&mut writer, "221 bye");
                break;
            } else {
                say(&mut writer, "500 unknown");
            }
        }
        data
    });
    (port, handle)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MC_MAIL_COMPONENT: the built mc_mail.component.wasm"]
async fn the_mail_plugin_sends_through_smtp_to_a_fake_server() {
    let component = std::env::var("MC_MAIL_COMPONENT")
        .expect("set MC_MAIL_COMPONENT to the built mc_mail.component.wasm");
    let wasm = std::fs::read(&component).expect("reads the component");
    let manifest_text = std::fs::read_to_string(format!(
        "{}/../../plugins/mc-mail/plugin.toml",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("reads plugin.toml");
    let manifest = Manifest::parse(&manifest_text).expect("the plugin's manifest parses");

    let (port, server) = fake_server();
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.expect("migrates");
    // The plugin reads its settings through config-get, from the site's options (the Mail
    // settings screen saves them there). Only the secrets come from the environment.
    for (name, value) in [
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port.to_string()),
        ("MAIL_ENCRYPTION", "none"),
        ("MAIL_FROM_ADDRESS", "noreply@example.test"),
        ("MAIL_FROM_NAME", "Mission Control"),
    ] {
        mission_control_core::content::set_option(test.db(), name, &serde_json::json!(value))
            .await
            .expect("the setting is saved");
    }
    let hooks = Arc::new(Hooks::new());
    let host = PluginHost::new(Arc::clone(&hooks), test.shared()).expect("starts the host");
    let plugin = host.load(manifest, &wasm).expect("the plugin loads");
    plugin
        .init()
        .expect("it subscribes to the transport filter");

    let id = mc_send_mail(
        test.db(),
        &hooks,
        MailMessage::text("ada@example.test", "Hello from MC-T49", "Plain body."),
    )
    .await
    .expect("the plugin sends the mail");
    assert_eq!(id, "2.0.0 Ok: queued as MCMAIL49");

    let data = server.join().unwrap();
    assert!(data.contains("Subject: Hello from MC-T49\r\n"), "{data}");
    assert!(
        data.contains("From: Mission Control <noreply@example.test>\r\n"),
        "{data}"
    );
}
