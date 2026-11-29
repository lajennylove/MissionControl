//! The Emailit Mailer plugin (`plugins/mc-emailit`).
//!
//! `emailit` holds everything that does not need the host: reading the message, mapping it to
//! Emailit's request, reading the answer, and the settings text. The glue to the host (the
//! `handler` export of `wit/mission-control.wit`: `init` subscribes to the filter
//! `mc_mail_transport` with `hooks.add-filter`; `apply-filter` calls
//! `emailit::send_message` with the host's `env-get` and `http-request` imports) is added once
//! MC-T34's WIT commit, with those imports, is available.

pub mod emailit;
