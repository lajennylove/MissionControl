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

use base64::Engine;
use mission_control_core::hooks::Hooks;
use mission_control_core::mail::{MailMessage, mc_send_mail};
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{Manifest, PluginHost};
use mission_control_testing::{create_users_table, database};

/// A fake SMTP server with no AUTH: it answers one conversation and returns the data it got.
fn fake_server() -> (u16, thread::JoinHandle<(String, bool)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut data = String::new();
        let mut authed = false;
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
                say(&mut writer, "250-fake.example");
                say(&mut writer, "250 AUTH PLAIN");
            } else if cmd.starts_with("AUTH PLAIN ") {
                // The credentials the plugin sends: base64("\0ada\0pw-4444"), the password the
                // site saved sealed and the host opened for this send.
                // The token is base64, so it is read from the line as it came (the command in `cmd`
                // is uppercased for matching).
                let raw = line.trim_end();
                let token = raw.trim_start_matches("AUTH PLAIN ").trim();
                let expected = base64::engine::general_purpose::STANDARD.encode(b"\0ada\0pw-4444");
                if token == expected {
                    authed = true;
                    say(&mut writer, "235 2.7.0 Authentication successful");
                } else {
                    let got = base64::engine::general_purpose::STANDARD
                        .decode(token)
                        .unwrap_or_default();
                    say(
                        &mut writer,
                        &format!(
                            "535 5.7.8 Authentication credentials invalid (got {:?})",
                            String::from_utf8_lossy(&got)
                        ),
                    );
                }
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
        (data, authed)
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
        ("MAIL_USERNAME", "ada"),
    ] {
        mission_control_core::content::set_option(test.db(), name, &serde_json::json!(value))
            .await
            .expect("the setting is saved");
    }
    // The SMTP password is a Mail setting, saved sealed with the site secret. The host opens it for
    // this one send (config-get, through the password), so the server's AUTH must receive it.
    const SITE_SECRET: &str = "site-secret-for-component-test-49==";
    mission_control_core::mail_settings::save(
        test.db(),
        &[("MAIL_PASSWORD".to_owned(), "pw-4444".to_owned())],
        &[],
        SITE_SECRET,
    )
    .await
    .expect("the password is saved sealed");
    let stored = mission_control_core::content::get_option(test.db(), "MAIL_PASSWORD")
        .await
        .unwrap()
        .unwrap();
    assert!(
        stored.as_str().unwrap().starts_with("enc:v1:"),
        "stored sealed"
    );
    // SAFETY: this test is the only one in its process that reads the site secret.
    unsafe {
        std::env::set_var("IGNITE_SECRET_KEY", SITE_SECRET);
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

    let (data, authed) = server.join().unwrap();
    assert!(
        authed,
        "the API received the saved password, decrypted for this send"
    );
    assert!(data.contains("Subject: Hello from MC-T49\r\n"), "{data}");
    assert!(
        data.contains("From: Mission Control <noreply@example.test>\r\n"),
        "{data}"
    );
}
