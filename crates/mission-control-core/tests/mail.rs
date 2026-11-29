//! MC-T34: `mc_send_mail`, the one function every app mail goes through. The transport is a
//! plugin on the filter `mc_mail_transport`: the samples in `tests/plugins/` are WebAssembly
//! components, and a Rust callback stands in where the test needs to see the message.

use std::sync::{Arc, Mutex};

use mission_control_core::hooks::{DEFAULT_PRIORITY, Hooks, Owner};
use mission_control_core::mail::{
    MAIL, MAIL_TRANSPORT, MC_MAIL_TRANSPORT, MailError, MailMessage, NO_TRANSPORT, mc_send_mail,
};
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{Manifest, PluginHost};
use mission_control_testing::{create_users_table, database};

/// A migrated test database: `mc_send_mail` writes its log there.
async fn with_log() -> mission_control_testing::TestDatabase {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.unwrap();
    test
}

fn message() -> MailMessage {
    MailMessage::text("ann@example.test", "Hello", "Hi Ann.")
}

#[tokio::test]
async fn with_no_transport_the_mail_is_refused_with_a_clear_message() {
    let db = with_log().await;
    let hooks = Hooks::new();
    let error = mc_send_mail(db.db(), &hooks, message()).await.unwrap_err();
    assert_eq!(error, MailError::NoTransport);
    assert_eq!(
        error.to_string(),
        "No mail transport is active. Activate a mail plugin."
    );
    assert_eq!(NO_TRANSPORT, error.to_string());
}

#[tokio::test]
async fn a_transport_that_answers_with_an_id_has_sent_the_mail() {
    let db = with_log().await;
    let hooks = Hooks::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            log.lock().unwrap().push(t.message.clone());
            t.id = Some("fake-1".to_owned());
            t
        },
    );
    let id = mc_send_mail(db.db(), &hooks, message())
        .await
        .expect("sent");
    assert_eq!(id, "fake-1");
    assert_eq!(seen.lock().unwrap().as_slice(), [message()]);
}

#[tokio::test]
async fn a_transport_that_fails_gives_its_message() {
    let db = with_log().await;
    let hooks = Hooks::new();
    hooks.add_filter(MAIL_TRANSPORT, DEFAULT_PRIORITY, Owner::Core, |mut t| {
        t.error = Some("The mail service is down.".to_owned());
        t
    });
    assert_eq!(
        mc_send_mail(db.db(), &hooks, message()).await.unwrap_err(),
        MailError::Failed("The mail service is down.".to_owned())
    );
}

#[tokio::test]
async fn a_message_that_cannot_be_sent_is_refused_before_any_transport() {
    let db = with_log().await;
    let hooks = Hooks::new();
    let called = Arc::new(Mutex::new(0));
    let count = Arc::clone(&called);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            *count.lock().unwrap() += 1;
            t.id = Some("x".to_owned());
            t
        },
    );
    let mut no_recipient = message();
    no_recipient.to.clear();
    let mut injected = message();
    injected.subject = "Hi\r\nBcc: spy@example.test".to_owned();
    let mut no_body = message();
    no_body.text = None;
    let mut bad_address = message();
    bad_address.to = vec!["not-an-address".to_owned()];
    for bad in [no_recipient, injected, no_body, bad_address] {
        assert!(matches!(
            mc_send_mail(db.db(), &hooks, bad).await,
            Err(MailError::Invalid(_))
        ));
    }
    assert_eq!(*called.lock().unwrap(), 0);
}

#[tokio::test]
async fn the_mc_mail_filter_may_change_the_message_first() {
    let db = with_log().await;
    let hooks = Hooks::new();
    hooks.add_filter(MAIL, DEFAULT_PRIORITY, Owner::Core, |mut m| {
        m.subject = format!("[Site] {}", m.subject);
        m
    });
    let subject = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&subject);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            *seen.lock().unwrap() = t.message.subject.clone();
            t.id = Some("1".to_owned());
            t
        },
    );
    mc_send_mail(db.db(), &hooks, message()).await.unwrap();
    assert_eq!(*subject.lock().unwrap(), "[Site] Hello");
}

fn sample(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/plugins/{name}", env!("CARGO_MANIFEST_DIR"));
    wat::parse_file(&path).unwrap_or_else(|e| panic!("compiles {path}: {e}"))
}

fn manifest(slug: &str) -> Manifest {
    Manifest::parse(&format!(
        "slug = \"{slug}\"\nname = \"Mail\"\nversion = \"1.0.0\"\n\
         license = \"GPL-2.0-or-later\"\nrequires = \"0.1\"\npermissions = [\"hooks\"]\n"
    ))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wasm_plugin_on_the_filter_is_the_mail_transport() {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.unwrap();
    let hooks = Arc::new(Hooks::new());
    let host = PluginHost::new(Arc::clone(&hooks), test.shared()).unwrap();

    let ok = host
        .load(manifest("mail-ok"), &sample("mail_transport.wat"))
        .unwrap();
    ok.init().unwrap();
    assert_eq!(MC_MAIL_TRANSPORT, MAIL_TRANSPORT.name());
    assert_eq!(
        mc_send_mail(test.db(), &hooks, message()).await.unwrap(),
        "wat-mail-1"
    );

    // Deactivated, the plugin no longer answers: the mail is refused again.
    ok.remove_hooks();
    assert_eq!(
        mc_send_mail(test.db(), &hooks, message())
            .await
            .unwrap_err(),
        MailError::NoTransport
    );

    let failing = host
        .load(
            manifest("mail-failing"),
            &sample("mail_transport_failing.wat"),
        )
        .unwrap();
    failing.init().unwrap();
    assert_eq!(
        mc_send_mail(test.db(), &hooks, message())
            .await
            .unwrap_err(),
        MailError::Failed("The mail service refused the key.".to_owned())
    );
}

#[tokio::test]
async fn every_attempt_is_logged_sent_or_failed() {
    use mission_control_core::mail_log::recent;
    let db = with_log().await;
    // No transport: the attempt is refused and logged as failed.
    let hooks = Hooks::new();
    let _ = mc_send_mail(db.db(), &hooks, message()).await;
    let rows = recent(db.db(), 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[0].recipients, "ann@example.test");
    assert!(
        rows[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("No mail transport")
    );
    // A transport that answers with an id: the attempt is logged as sent with that id.
    let hooks = Hooks::new();
    hooks.add_filter(MAIL_TRANSPORT, DEFAULT_PRIORITY, Owner::Core, |mut t| {
        t.id = Some("provider-49".into());
        t
    });
    let id = mc_send_mail(db.db(), &hooks, message()).await.unwrap();
    assert_eq!(id, "provider-49");
    let rows = recent(db.db(), 10).await.unwrap();
    assert_eq!(rows[0].status, "sent");
    assert_eq!(rows[0].provider_id.as_deref(), Some("provider-49"));
    assert_eq!(rows.len(), 2);
}
