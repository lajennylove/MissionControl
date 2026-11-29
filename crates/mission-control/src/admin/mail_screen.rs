//! The Mail screens of the site's admin (MC-T49). This file starts with the OAuth connections
//! for Gmail and Outlook: `GET /mc-admin/mail/oauth/<provider>/redirect` sends an admin with
//! `manage_options` to the provider, and `GET /mc-admin/mail/oauth/<provider>/callback` takes the
//! code back, exchanges it for a refresh token (core's `mail_oauth`) and saves that token as the
//! option the plugin reads. The state of a connection in progress is kept as an option, so a
//! callback that does not match it is refused.

use std::sync::Arc;

use ignite_panel::AdminUser;
use mission_control_core::admin::managers::MANAGE_OPTIONS;
use mission_control_core::content::{delete_option, get_option, set_option};
use mission_control_core::mail_oauth::{self, Provider};
use orbit_orm::Database;
use rocket::http::Status;
use rocket::response::Redirect;
use rocket::response::content::RawHtml;
use rocket::{Route, State};
use serde_json::{Value, json};

use super::{ADMIN_PATH, error_page};

/// The Mail settings screen's path, where the connection's outcome is shown.
const MAIL_PATH: &str = "/mail";

fn mail_url(notice: &str) -> String {
    format!("{ADMIN_PATH}{MAIL_PATH}?{notice}")
}

fn forbidden() -> (Status, RawHtml<String>) {
    (
        Status::Forbidden,
        error_page(
            "Error",
            None,
            "Sorry, you are not allowed to change the mail settings on this site.",
        ),
    )
}

fn unavailable(what: &str) -> (Status, RawHtml<String>) {
    (Status::InternalServerError, error_page("Error", None, what))
}

/// The site's address, without a trailing slash, from the `siteurl` option.
async fn site_url(db: &Database) -> Option<String> {
    match get_option(db, "siteurl").await {
        Ok(Some(Value::String(url))) if !url.trim().is_empty() => {
            Some(url.trim().trim_end_matches('/').to_owned())
        }
        _ => None,
    }
}

fn provider_or_404(slug: &str) -> Result<Provider, (Status, RawHtml<String>)> {
    mail_oauth::provider(slug).ok_or_else(|| {
        (
            Status::NotFound,
            error_page("Error", None, "There is no such mail connection."),
        )
    })
}

/// `GET /mc-admin/mail/oauth/<provider>/redirect`: sends the admin to the provider.
#[rocket::get("/mail/oauth/<provider>/redirect")]
async fn redirect(
    user: AdminUser,
    db: &State<Arc<Database>>,
    provider: &str,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let provider = provider_or_404(provider)?;
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let client_id = match get_option(db, provider.client_id_option).await {
        Ok(Some(Value::String(id))) if !id.trim().is_empty() => id.trim().to_owned(),
        _ => {
            return Err(unavailable(&format!(
                "Set {} in the Mail settings before you connect {}.",
                provider.client_id_option, provider.label
            )));
        }
    };
    let site = site_url(db)
        .await
        .ok_or_else(|| unavailable("The site address is not set."))?;
    let state = uuid::Uuid::new_v4().simple().to_string();
    set_option(db, provider.state_option, &json!({ "state": state }))
        .await
        .map_err(|_| unavailable("The connection could not be started."))?;
    let redirect_uri = format!("{site}{ADMIN_PATH}/mail/oauth/{}/callback", provider.slug);
    Ok(Redirect::to(mail_oauth::authorize_url(
        &provider,
        &client_id,
        &redirect_uri,
        &state,
    )))
}

/// `GET /mc-admin/mail/oauth/<provider>/callback`: exchanges the code and keeps the refresh token.
#[rocket::get("/mail/oauth/<provider>/callback?<code>&<state>&<error>")]
async fn callback(
    user: AdminUser,
    db: &State<Arc<Database>>,
    provider: &str,
    code: Option<&str>,
    state: Option<&str>,
    error: Option<&str>,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let provider = provider_or_404(provider)?;
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    if error.is_some() {
        return Ok(Redirect::to(mail_url(&format!(
            "oauth_error={}",
            provider.slug
        ))));
    }
    // The state must be the one this site sent, and it is used once.
    let expected = match get_option(db, provider.state_option).await {
        Ok(Some(value)) => value
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    };
    let _ = delete_option(db, provider.state_option).await;
    let (Some(expected), Some(state), Some(code)) = (expected, state, code) else {
        return Err(unavailable(
            "The connection is not valid. Start it again from the Mail settings.",
        ));
    };
    if expected != state {
        return Err(unavailable(
            "The connection is not valid. Start it again from the Mail settings.",
        ));
    }
    let client_id = match get_option(db, provider.client_id_option).await {
        Ok(Some(Value::String(id))) if !id.trim().is_empty() => id.trim().to_owned(),
        _ => {
            return Err(unavailable(
                "The client id is not set in the Mail settings.",
            ));
        }
    };
    let client_secret = std::env::var(provider.client_secret_env)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            unavailable(&format!(
                "Set {} in the .env file before you connect {}.",
                provider.client_secret_env, provider.label
            ))
        })?;
    let site = site_url(db)
        .await
        .ok_or_else(|| unavailable("The site address is not set."))?;
    let redirect_uri = format!("{site}{ADMIN_PATH}/mail/oauth/{}/callback", provider.slug);
    let (token_url, code, client_id) = (provider.token_url.to_owned(), code.to_owned(), client_id);
    // The exchange blocks on the network: it runs on a blocking thread, never on the async one.
    let refresh = tokio::task::spawn_blocking(move || {
        mail_oauth::exchange_code(&token_url, &client_id, &client_secret, &code, &redirect_uri)
    })
    .await
    .map_err(|_| unavailable("The connection could not be completed."))?;
    match refresh {
        Ok(token) => {
            set_option(db, provider.refresh_option, &json!(token))
                .await
                .map_err(|_| unavailable("The connection could not be saved."))?;
            Ok(Redirect::to(mail_url(&format!(
                "connected={}",
                provider.slug
            ))))
        }
        Err(why) => {
            log::warn!("mail connection for {} failed: {why}", provider.slug);
            Ok(Redirect::to(mail_url(&format!(
                "oauth_error={}",
                provider.slug
            ))))
        }
    }
}

/// The routes of the Mail screens.
pub(crate) fn routes() -> Vec<Route> {
    rocket::routes![redirect, callback]
}
