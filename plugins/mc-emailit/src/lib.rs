//! The Emailit Mailer plugin (`plugins/mc-emailit`).
//!
//! `emailit` holds everything that does not need the host: reading the message, mapping it to
//! Emailit's request, reading the answer, and the settings text. `component` is the glue to the
//! host: the `handler` export of `wit/mission-control.wit` (`init` subscribes to the filter
//! `mc_mail_transport` with `hooks.add-filter`; `apply-filter` calls `emailit::apply_filter` with
//! the host's `env-get` and `http-request` imports). It is built for `wasm32-wasip2` only.

pub mod emailit;

#[cfg(target_arch = "wasm32")]
mod component;
