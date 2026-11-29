//! The email of a new 404 address (see `mission_control_core::seo::not_found`), sent through the
//! panel's [`Mailer`] (Ignite's mail trait, as Laravel's `Mail` facade sits over its mailers).
//!
//! The app's mailer is the one [`AppOptions::mailer`](crate::AppOptions) gives, else Emailit when
//! `EMAILIT_API_KEY` and `IGNITE_MAIL_FROM` are both set (in the environment or `.env`), else
//! none: a notice then is logged as not sent, and the 404 is still logged.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ignite_panel::{EmailitMailer, Mailer, Message};
use mission_control_core::seo::not_found::Notifier;

/// A [`Notifier`] that sends through a [`Mailer`].
pub(crate) struct MailNotifier(pub(crate) Arc<dyn Mailer>);

impl Notifier for MailNotifier {
    fn send<'a>(
        &'a self,
        to: &'a str,
        subject: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let html = body
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\n', "<br>\n");
            self.0
                .send(&Message {
                    to: to.to_owned(),
                    subject: subject.to_owned(),
                    text: body.to_owned(),
                    html,
                    idempotency_key: None,
                })
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// The notifier of the app: `mailer`, else Emailit from the environment, else `None`.
pub(crate) fn notifier(mailer: Option<Arc<dyn Mailer>>) -> Option<Arc<dyn Notifier>> {
    let mailer = mailer.or_else(|| {
        ignite_panel::load_env();
        let key = std::env::var("EMAILIT_API_KEY").ok()?;
        let from = std::env::var("IGNITE_MAIL_FROM").ok()?;
        Some(Arc::new(EmailitMailer::new(key, from)) as Arc<dyn Mailer>)
    })?;
    Some(Arc::new(MailNotifier(mailer)))
}
