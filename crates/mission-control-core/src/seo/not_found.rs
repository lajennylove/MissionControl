//! 404 monitoring and automatic redirects (SEOPress PRO's feature 7): the addresses that answer
//! 404 are logged, one row per address with a counter ([`record`]); a reviewer sees them on the
//! SEO > 404 errors screen, turns one into a redirect with one click ([`make_redirect`]), and may
//! be told by email when a new address shows up. An optional automatic redirect sends every 404
//! to the home page or to an address the site chooses.
//!
//! It runs on `mc_template_redirect` at priority [`PRIORITY`], after the redirect rules (a
//! request a rule already answered is no 404). The settings are the option [`OPTION`]
//! ([`Settings`]); the log is the `not_found_logs` table.
//!
//! The email goes through a [`Notifier`], which the app gives the front end
//! ([`Frontend::with_notifier`](crate::front::Frontend::with_notifier)): the admin panel's mailer
//! in the real app. It is sent from a background task, so a slow mail provider never holds a
//! visitor's page, and at most one email is sent per [`NOTICE_INTERVAL_SECONDS`]: a bot that asks
//! for a thousand addresses fills the log, not a mailbox.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{NaiveDateTime, SubsecRound, Utc};
use orbit_orm::{Database, Error, Value, raw};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use super::redirects::{self, NewRedirect};
use crate::content::{MetaError, get_option, set_option};
use crate::front::{TemplateRedirect, Visitor};
use crate::hooks::names::MC_TEMPLATE_REDIRECT;
use crate::hooks::{Hooks, Owner};

/// The option that holds the settings.
pub const OPTION: &str = "mc_seo_404";

/// The option that holds when the last email was sent (Unix seconds).
const LAST_NOTICE_OPTION: &str = "mc_seo_404_last_notice";

/// The priority of the callback: after the redirect rules ([`redirects::PRIORITY`]).
pub const PRIORITY: i32 = 9;

/// The least time between two emails.
pub const NOTICE_INTERVAL_SECONDS: i64 = 600;

/// How many addresses the log keeps when the settings do not say.
pub const DEFAULT_MAX_LOGS: i64 = 10_000;

/// What the automatic redirect does with a 404.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoRedirect {
    /// Nothing: the 404 page is shown.
    Off,
    /// Redirect to the home page.
    Home,
    /// Redirect to [`Settings::auto_target`].
    Custom,
}

impl AutoRedirect {
    /// The value stored.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Home => "home",
            Self::Custom => "custom",
        }
    }

    fn parse(slug: &str) -> Self {
        match slug {
            "home" => Self::Home,
            "custom" => Self::Custom,
            _ => Self::Off,
        }
    }
}

/// The settings of the 404 monitoring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether 404 addresses are logged.
    pub log: bool,
    /// How many addresses the log keeps; the least recently asked for go first.
    pub max_logs: i64,
    /// The automatic redirect.
    pub auto_redirect: AutoRedirect,
    /// Where [`AutoRedirect::Custom`] sends the visitor.
    pub auto_target: String,
    /// 301 or 302.
    pub auto_status: u16,
    /// Whether a new address is emailed.
    pub notify: bool,
    /// Who is emailed; empty is the site's `admin_email`.
    pub notify_email: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            log: true,
            max_logs: DEFAULT_MAX_LOGS,
            auto_redirect: AutoRedirect::Off,
            auto_target: String::new(),
            auto_status: 301,
            notify: false,
            notify_email: String::new(),
        }
    }
}

impl Settings {
    /// The settings stored in `value`; what it lacks is the default.
    pub fn from_value(value: &Json) -> Self {
        let default = Self::default();
        let flag =
            |key: &str, fallback: bool| value.get(key).and_then(Json::as_bool).unwrap_or(fallback);
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Json::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        Self {
            log: flag("log", default.log),
            max_logs: value
                .get("max_logs")
                .and_then(Json::as_i64)
                .filter(|n| *n > 0)
                .unwrap_or(default.max_logs),
            auto_redirect: AutoRedirect::parse(&text("auto_redirect")),
            auto_target: text("auto_target"),
            auto_status: if value.get("auto_status").and_then(Json::as_u64) == Some(302) {
                302
            } else {
                301
            },
            notify: flag("notify", default.notify),
            notify_email: text("notify_email"),
        }
    }

    /// The value to store.
    pub fn to_value(&self) -> Json {
        json!({
            "log": self.log,
            "max_logs": self.max_logs,
            "auto_redirect": self.auto_redirect.slug(),
            "auto_target": self.auto_target,
            "auto_status": self.auto_status,
            "notify": self.notify,
            "notify_email": self.notify_email,
        })
    }

    /// The problems with the settings, as `(field, message)` pairs.
    pub fn problems(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.auto_redirect == AutoRedirect::Custom {
            let target = self.auto_target.trim();
            let lower = target.to_ascii_lowercase();
            let valid = !target.chars().any(|c| c.is_control() || c == ' ')
                && (lower.starts_with("http://")
                    || lower.starts_with("https://")
                    || (target.starts_with('/') && !target.starts_with("//")));
            if !valid {
                out.push((
                    "auto_target",
                    "The address is an http or https address, or a path that starts with a slash."
                        .to_owned(),
                ));
            }
        }
        if !self.notify_email.is_empty() && !crate::content::is_email(&self.notify_email) {
            out.push(("notify_email", "Enter a valid email address.".to_owned()));
        }
        out
    }

    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(value)) => Ok(Self::from_value(&value)),
            Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(Self::default()),
            Err(MetaError::Database(e)) => Err(e),
        }
    }

    /// Stores the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn save(&self, db: &Database) -> Result<(), Error> {
        match set_option(db, OPTION, &self.to_value()).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

/// A logged address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotFound {
    /// The row's id.
    pub id: i64,
    /// The path and query as asked.
    pub url: String,
    /// How many times it was asked for.
    pub hits: i64,
    /// The target typed for the one-click redirect.
    pub redirect_to: String,
    /// The first request (UTC).
    pub first_seen_at: NaiveDateTime,
    /// The last request (UTC).
    pub last_seen_at: NaiveDateTime,
    /// The `Referer` of the last request (empty when it had none).
    pub referrer: String,
    /// The `User-Agent` of the last request (empty when it had none).
    pub user_agent: String,
}

/// One logged address as a row: id, url, hits, redirect target, first and last request, the last
/// referrer and the last user agent.
type Row = (
    i64,
    String,
    i64,
    String,
    NaiveDateTime,
    NaiveDateTime,
    String,
    String,
);

const COLUMNS: &str = "id, url, hits, redirect_to, first_seen_at, last_seen_at, last_referrer, \
     last_user_agent";

fn of(row: Row) -> NotFound {
    let (id, url, hits, redirect_to, first_seen_at, last_seen_at, referrer, user_agent) = row;
    NotFound {
        id,
        url,
        hits,
        redirect_to,
        first_seen_at,
        last_seen_at,
        referrer,
        user_agent,
    }
}

fn now() -> Value {
    Utc::now().naive_utc().trunc_subsecs(0).into()
}

fn hash(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Logs a request for `url` that answered 404: a new row, or one more hit on the address's row.
/// True when the address is new. The log keeps at most `max_logs` addresses.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn record(
    db: &Database,
    url: &str,
    visitor: &Visitor,
    max_logs: i64,
) -> Result<bool, Error> {
    let url: String = url.chars().take(2000).collect();
    let key = hash(&url);
    let referrer: String = visitor.referrer.chars().take(2000).collect();
    let agent: String = visitor.user_agent.chars().take(255).collect();
    // A visit without a header keeps the one the last visit brought.
    let mut sets = String::from("hits = hits + 1, last_seen_at = ?");
    let mut params: Vec<Value> = vec![now()];
    if !referrer.is_empty() {
        sets.push_str(", last_referrer = ?");
        params.push(referrer.clone().into());
    }
    if !agent.is_empty() {
        sets.push_str(", last_user_agent = ?");
        params.push(agent.clone().into());
    }
    params.push(key.clone().into());
    let touched = raw::execute(
        db,
        &format!("UPDATE not_found_logs SET {sets} WHERE url_hash = ?"),
        &params,
    )
    .await?;
    if touched > 0 {
        return Ok(false);
    }
    raw::execute(
        db,
        "INSERT INTO not_found_logs (url, url_hash, hits, redirect_to, first_seen_at, \
         last_seen_at, last_referrer, last_user_agent) VALUES (?, ?, 1, '', ?, ?, ?, ?)",
        &[
            url.into(),
            key.into(),
            now(),
            now(),
            referrer.into(),
            agent.into(),
        ],
    )
    .await?;
    prune(db, max_logs).await?;
    Ok(true)
}

/// Drops the least recently asked for addresses beyond `max_logs`.
async fn prune(db: &Database, max_logs: i64) -> Result<(), Error> {
    let count: i64 = raw::fetch_scalar(db, "SELECT COUNT(*) FROM not_found_logs", &[]).await?;
    if count <= max_logs {
        return Ok(());
    }
    let old: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT id FROM not_found_logs ORDER BY last_seen_at, id LIMIT ?",
        &[(count - max_logs).into()],
    )
    .await?;
    for (id,) in old {
        raw::execute(db, "DELETE FROM not_found_logs WHERE id = ?", &[id.into()]).await?;
    }
    Ok(())
}

/// The logged address with `id`.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn find(db: &Database, id: i64) -> Result<Option<NotFound>, Error> {
    let row: Option<Row> = raw::fetch_optional(
        db,
        &format!("SELECT {COLUMNS} FROM not_found_logs WHERE id = ?"),
        &[id.into()],
    )
    .await?;
    Ok(row.map(of))
}

/// Every logged address, the most recently asked for first.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn all(db: &Database) -> Result<Vec<NotFound>, Error> {
    let rows: Vec<Row> = raw::fetch_all(
        db,
        &format!("SELECT {COLUMNS} FROM not_found_logs ORDER BY last_seen_at DESC, id DESC"),
        &[],
    )
    .await?;
    Ok(rows.into_iter().map(of).collect())
}

const SORTABLE: [&str; 5] = [
    "url",
    "hits",
    "redirect_to",
    "first_seen_at",
    "last_seen_at",
];

/// A page of the log: the rows and how many there are in all.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn list(
    db: &Database,
    offset: i64,
    limit: i64,
    search: Option<&str>,
    sort: Option<&str>,
    descending: bool,
) -> Result<(Vec<NotFound>, i64), Error> {
    let mut filter = String::new();
    let mut binds: Vec<Value> = Vec::new();
    if let Some(search) = search.filter(|s| !s.trim().is_empty()) {
        filter = " WHERE url LIKE ? ESCAPE '!'".to_owned();
        binds.push(format!("%{}%", crate::front::escape_like(search.trim())).into());
    }
    let total: i64 = raw::fetch_scalar(
        db,
        &format!("SELECT COUNT(*) FROM not_found_logs{filter}"),
        &binds,
    )
    .await?;
    let (column, direction) = match sort.and_then(|s| SORTABLE.iter().find(|c| **c == s)) {
        Some(column) => (*column, if descending { "DESC" } else { "ASC" }),
        None => ("last_seen_at", "DESC"),
    };
    binds.push(limit.max(1).into());
    binds.push(offset.max(0).into());
    let rows: Vec<Row> = raw::fetch_all(
        db,
        &format!(
            "SELECT {COLUMNS} FROM not_found_logs{filter} ORDER BY {column} {direction}, id DESC \
             LIMIT ? OFFSET ?"
        ),
        &binds,
    )
    .await?;
    Ok((rows.into_iter().map(of).collect(), total))
}

/// Keeps the target a reviewer typed for the address.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn set_target(db: &Database, id: i64, target: &str) -> Result<bool, Error> {
    Ok(raw::execute(
        db,
        "UPDATE not_found_logs SET redirect_to = ? WHERE id = ?",
        &[target.trim().into(), id.into()],
    )
    .await?
        > 0)
}

/// Deletes a logged address. True when it existed.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn delete(db: &Database, id: i64) -> Result<bool, Error> {
    Ok(raw::execute(db, "DELETE FROM not_found_logs WHERE id = ?", &[id.into()]).await? > 0)
}

/// Turns the logged address `id` into a 301 redirect to the target typed for it, else the
/// automatic redirect's target, else the home page, and takes it off the log. The redirect's id,
/// or the reason it was refused.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn make_redirect(db: &Database, id: i64) -> Result<Result<i64, String>, Error> {
    let Some(logged) = find(db, id).await? else {
        return Ok(Err("This address is no longer in the log.".to_owned()));
    };
    let settings = Settings::load(db).await?;
    let target = if !logged.redirect_to.trim().is_empty() {
        logged.redirect_to.trim().to_owned()
    } else if settings.auto_redirect == AutoRedirect::Custom && !settings.auto_target.is_empty() {
        settings.auto_target.clone()
    } else {
        "/".to_owned()
    };
    // The source is the path as asked, which the rules compare without the query unless the
    // source has one.
    let new = NewRedirect {
        category: "404".to_owned(),
        ..NewRedirect::permanent(logged.url.clone(), target)
    };
    if let Some((_, message)) = new.problems().into_iter().next() {
        return Ok(Err(message));
    }
    let made = redirects::insert(db, &new).await?;
    delete(db, id).await?;
    Ok(Ok(made))
}

/// Sends the email of a new 404 address.
pub trait Notifier: Send + Sync {
    /// Sends a plain-text email; the error is logged by the caller.
    fn send<'a>(
        &'a self,
        to: &'a str,
        subject: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Json::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// Whether the interval since the last email has passed; when it has, takes the slot.
async fn take_notice_slot(db: &Database) -> Result<bool, Error> {
    let now = Utc::now().timestamp();
    let last = match get_option(db, LAST_NOTICE_OPTION).await {
        Ok(Some(value)) => value.as_i64().unwrap_or(0),
        Ok(None) | Err(MetaError::InvalidJson(_)) => 0,
        Err(MetaError::Database(e)) => return Err(e),
    };
    if now - last < NOTICE_INTERVAL_SECONDS {
        return Ok(false);
    }
    match set_option(db, LAST_NOTICE_OPTION, &json!(now)).await {
        Ok(()) => Ok(true),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(_)) => Ok(false),
    }
}

async fn notify(db: &Arc<Database>, notifier: &Arc<dyn Notifier>, settings: &Settings, url: &str) {
    let attempt = async {
        if !take_notice_slot(db).await? {
            return Ok::<_, Error>(());
        }
        let to = if settings.notify_email.is_empty() {
            text_option(db, "admin_email").await?
        } else {
            settings.notify_email.clone()
        };
        if to.is_empty() {
            return Ok(());
        }
        let site = crate::text::decode_entities(&text_option(db, "blogname").await?);
        let home = text_option(db, "home").await?;
        let subject = format!("[{site}] A new 404 error: {url}");
        let body = format!(
            "A visitor asked {site} for an address that does not exist:\n\n{home}{url}\n\n\
             Review it, or turn it into a redirect, on the 404 errors screen of the admin.\n"
        );
        if let Err(e) = notifier.send(&to, &subject, &body).await {
            log::error!("The 404 notice could not be sent: {e}");
        }
        Ok(())
    };
    if let Err(e) = attempt.await {
        log::error!("The 404 notice could not be prepared: {e}");
    }
}

/// Registers the 404 monitoring as an `mc_template_redirect` callback ([`PRIORITY`]), owned by
/// [`Owner::Frontend`]. A database error is logged and the 404 page is served.
pub fn register(hooks: &Hooks, db: Arc<Database>, notifier: Option<Arc<dyn Notifier>>) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_TEMPLATE_REDIRECT,
        move |args: Arc<TemplateRedirect>| {
            let db = Arc::clone(&db);
            let notifier = notifier.clone();
            async move {
                if args.redirected() || !args.page.is.not_found {
                    return;
                }
                let settings = match Settings::load(&db).await {
                    Ok(settings) => settings,
                    Err(e) => {
                        log::error!("The 404 settings could not be read: {e}");
                        return;
                    }
                };
                let url = if args.page.query.is_empty() {
                    args.page.path.clone()
                } else {
                    format!("{}?{}", args.page.path, args.page.query)
                };
                if settings.log {
                    match record(&db, &url, &args.page.visitor, settings.max_logs).await {
                        Ok(true) if settings.notify => {
                            if let Some(notifier) = notifier.clone() {
                                let db = Arc::clone(&db);
                                let settings = settings.clone();
                                let url = url.clone();
                                tokio::spawn(async move {
                                    notify(&db, &notifier, &settings, &url).await;
                                });
                            } else {
                                log::warn!("A new 404 was not emailed: no mailer is configured");
                            }
                        }
                        Ok(_) => {}
                        Err(e) => log::error!("A 404 could not be logged: {e}"),
                    }
                }
                let target = match settings.auto_redirect {
                    AutoRedirect::Off => return,
                    AutoRedirect::Home => "/".to_owned(),
                    AutoRedirect::Custom => settings.auto_target.clone(),
                };
                // The home page itself is never sent to itself.
                if !target.is_empty() && target != args.page.path {
                    args.redirect(target, settings.auto_status);
                }
            }
        },
        PRIORITY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_validate() {
        let s = Settings::from_value(&json!({}));
        assert!(s.log && !s.notify && s.max_logs == DEFAULT_MAX_LOGS);
        assert_eq!(s.auto_redirect, AutoRedirect::Off);
        let custom = Settings {
            auto_redirect: AutoRedirect::Custom,
            auto_target: "javascript:x".to_owned(),
            ..s.clone()
        };
        assert_eq!(custom.problems()[0].0, "auto_target");
        let bad_mail = Settings {
            notify_email: "nope".to_owned(),
            ..s
        };
        assert_eq!(bad_mail.problems()[0].0, "notify_email");
        let back = Settings::from_value(&custom.to_value());
        assert_eq!(back, custom);
    }
}
