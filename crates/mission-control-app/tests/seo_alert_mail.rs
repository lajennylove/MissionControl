//! SEO alerts, reading (c) (decided for Mission Control; see the status doc): the new problems of
//! a site audit, and the new problems a post's save would add, are mailed to the recipient set on
//! SEO > Site audit, through the mail transport (`mc_send_mail`). Nothing is sent without a
//! recipient. The transport here is a Rust callback on the `mc_mail_transport` filter, which is
//! where the Mail plugin's transport answers.

mod seo_support;

use std::sync::{Arc, Mutex};

use mission_control_core::content::set_post_meta;
use mission_control_core::hooks::{DEFAULT_PRIORITY, Hooks, Owner};
use mission_control_core::mail::MAIL_TRANSPORT;
use mission_control_core::seo::alerts;
use mission_control_core::seo::audit;
use mission_control_core::seo::meta;
use seo_support::Site;
use serde_json::json;

/// (to, subject, text) of each mail the fake transport accepted.
type Sent = Arc<Mutex<Vec<(String, String, String)>>>;

fn fake_transport() -> (Arc<Hooks>, Sent) {
    let hooks = Arc::new(Hooks::new());
    let sent: Sent = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&sent);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            seen.lock().unwrap().push((
                t.message.to.join(","),
                t.message.subject.clone(),
                t.message.text.clone().unwrap_or_default(),
            ));
            t.id = Some("mail-1".to_owned());
            t
        },
    );
    (hooks, sent)
}

#[rocket::async_test]
async fn new_problems_of_a_scan_and_of_a_save_are_mailed_to_the_recipient() {
    let site = Site::new().await;
    let db = site.db();
    let (hooks, sent) = fake_transport();
    let alpha = site.post("post", "Alpha", "alpha", 1).await;
    let first = audit::scan(db).await.unwrap();

    site.post("post", "Beta", "beta", 2).await;
    let second = audit::scan(db).await.unwrap();
    // No recipient yet: nothing is sent.
    assert!(!alerts::send_scan_alert(db, &hooks, second).await.unwrap());
    assert!(sent.lock().unwrap().is_empty());

    alerts::save_recipient(db, "ops@example.test")
        .await
        .unwrap();
    assert!(alerts::send_scan_alert(db, &hooks, second).await.unwrap());
    let mails = sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].0, "ops@example.test");
    assert!(mails[0].1.starts_with("SEO alert"), "{mails:?}");
    assert!(
        mails[0].2.contains("Beta") && mails[0].2.contains("The page has no meta description."),
        "{mails:?}"
    );

    // The first scan has no earlier scan to compare with: nothing is sent for it.
    assert!(!alerts::send_scan_alert(db, &hooks, first).await.unwrap());
    assert_eq!(sent.lock().unwrap().len(), 1);

    // Saves go through the post save action, as the admin's save does. The first save of a
    // post only records what its problems are; a later save that adds one is mailed.
    alerts::register(Arc::clone(&hooks), site.shared_db());
    save(&hooks, alpha.id).await;
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "the first save mails nothing"
    );
    set_post_meta(
        db,
        alpha.id,
        meta::DESCRIPTION,
        &json!("Saved with the post."),
    )
    .await
    .unwrap();
    save(&hooks, alpha.id).await;
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "a description that is there adds nothing"
    );
    set_post_meta(db, alpha.id, meta::DESCRIPTION, &json!(""))
        .await
        .unwrap();
    save(&hooks, alpha.id).await;
    let mails = sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 2, "{mails:?}");
    assert!(
        mails[1].2.contains("The page has no meta description."),
        "{mails:?}"
    );
}

/// The post save action, as the admin's save runs it after the write.
async fn save(hooks: &Hooks, post_id: i64) {
    hooks
        .mc_do_action(
            mission_control_core::hooks::names::MC_SAVE_POST,
            mission_control_core::hooks::payloads::SavePost {
                post_id,
                post_type: "post".to_owned(),
                update: true,
            },
        )
        .await;
}
