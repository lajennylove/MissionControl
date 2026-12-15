//! The app's mail: Ignite's [`Mailer`] over [`mc_send_mail`], so the admin panel's mail (the
//! password reset) and any other mail of the app, such as the 404 notice, go through the one
//! function and the one transport, the active mail plugin.
//!
//! The panel is given [`MailerBridge`] at mount. A site's code that needs to send mail calls
//! [`mc_send_mail`] with the app's hooks (`Arc<Hooks>`, managed by the app) or hands a
//! [`MailerBridge`] to a feature that takes Ignite's `Mailer`.
//!
//! With no mail plugin active, the send fails with "No mail transport is active. Activate a
//! mail plugin.", and the panel logs it, as it logs any mailer's failure; nothing is dropped
//! silently.

use std::sync::Arc;

use ignite_panel::{MailError, Mailer, Message};
use mission_control_core::hooks::Hooks;
pub use mission_control_core::mail::{MailMessage, mc_send_mail};
use orbit_orm::Database;
use rocket::async_trait;

/// Ignite's `Mailer` over [`mc_send_mail`].
#[derive(Clone)]
pub struct MailerBridge {
    hooks: Arc<Hooks>,
    db: Arc<Database>,
}

impl MailerBridge {
    /// A mailer that sends through the transport plugins subscribed on `hooks`.
    pub fn new(hooks: Arc<Hooks>, db: Arc<Database>) -> Self {
        Self { hooks, db }
    }
}

#[async_trait]
impl Mailer for MailerBridge {
    async fn send(&self, message: &Message) -> Result<(), MailError> {
        let mail = MailMessage {
            to: vec![message.to.clone()],
            subject: message.subject.clone(),
            text: Some(message.text.clone()).filter(|t| !t.is_empty()),
            html: Some(message.html.clone()).filter(|h| !h.is_empty()),
            ..MailMessage::default()
        };
        mc_send_mail(&self.db, &self.hooks, mail)
            .await
            .map(|_| ())
            .map_err(|e| MailError::Transport(e.to_string()))
    }
}
