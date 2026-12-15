//! Content, users, hooks, media, request routing, the scheduler, configuration, the
//! definitions of custom post types, taxonomies and field groups, plugin manifests, and the
//! admin's authorization rules: the core of Mission Control.

pub mod admin;
mod api_base64;
pub mod bundle;
pub mod comments;
pub mod config;
pub mod content;
pub mod dns;
pub mod front;
pub mod hooks;
pub mod mail;
pub mod mail_auth;
pub mod mail_log;
pub mod mail_oauth;
pub mod mail_settings;
pub mod media;
pub mod migrations;
pub mod plugins;
pub mod rest;
pub mod scheduler;
pub mod secrets;
pub mod seo;
mod text;
pub mod theme;
pub mod types;
pub mod users;

pub mod install;
