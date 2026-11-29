//! The Mail plugin (`plugins/mc-mail`, MC-T49): one mail plugin with several transports, chosen
//! by `MAIL_MAILER` on the Mail settings screen. Phase 1: SMTP and Emailit.
//!
//! `settings` reads the mail settings from the environment; `transport` is the filter
//! `mc_mail_transport` (it sends through the chosen transport and returns the id or the error);
//! `smtp` builds the host's `smtp-send` call, and `emailit` is Emailit's request. `component` is
//! the glue to the host, built for `wasm32` only.

pub mod api;
pub mod emailit;
pub mod http;
pub mod message;
pub mod mime;
pub mod services;
pub mod settings;
pub mod smtp;
pub mod transport;

#[cfg(target_arch = "wasm32")]
mod component;
