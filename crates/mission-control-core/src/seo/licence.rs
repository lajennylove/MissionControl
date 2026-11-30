//! The PRO licence (SEOPress PRO feature 25, task MC-T25): a licence key, a status check against a
//! licence endpoint, and notices about the status and its expiry.
//!
//! The key is entered on SEO > PRO licence and sealed in the database with the site secret, as the
//! Mail plugin and the PageSpeed key are ([`crate::secrets`]); it is read only to make a request
//! and never shown or logged. The status check is a `GET` on the endpoint set in [`Settings`]
//! (there is no default: the licence server is not part of this repository), with the key and the
//! site's address as the `key` and `site` parameters. The answer is a JSON object,
//! `{"status": "valid" | "expired" | "invalid", "expires_on": "YYYY-MM-DD"}`, where `expires_on` is
//! optional. A failed request keeps the last stored status, so a server that is down does not lock
//! a licensed site.
//!
//! The gate: the gated features ([`GATED_FEATURE`], the Insights screens) are unlocked while the
//! stored status is valid and its date has not passed. A new key is unchecked until it is checked,
//! so saving a key locks the features again. A daily check runs while a key and an endpoint are
//! saved ([`register`], [`schedule`]).

use std::time::Duration;

use chrono::{NaiveDate, SubsecRound, Utc};
use orbit_orm::{Database, Error};
use serde_json::{Value as Json, json};

use crate::content::{MetaError, get_option, set_option};
use crate::secrets;

/// The option of the settings: the endpoint, the last answer and when it was checked.
pub const OPTION: &str = "mc_seo_licence";
/// The option of the sealed licence key.
pub const KEY_OPTION: &str = "mc_seo_licence_key";
/// The feature the licence unlocks (SEOPress Insights, feature 22).
pub const GATED_FEATURE: &str = "SEOPress Insights";
/// The notice shows an expiry this many days ahead.
pub const EXPIRY_NOTICE_DAYS: i64 = 30;
/// The action the scheduler runs for the daily check.
pub const CHECK: crate::hooks::Action<()> = crate::hooks::Action::new("mc_licence_check");
/// How often the scheduled check runs.
pub const CHECK_EVERY: Duration = Duration::from_secs(60 * 60 * 24);

/// What the licence server said about the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenceStatus {
    /// The key is licensed.
    Valid,
    /// The licence has ended.
    Expired,
    /// The server does not know the key.
    Invalid,
}

impl LicenceStatus {
    /// The word the server and the option use.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Expired => "expired",
            Self::Invalid => "invalid",
        }
    }

    fn parse(slug: &str) -> Option<Self> {
        match slug {
            "valid" => Some(Self::Valid),
            "expired" => Some(Self::Expired),
            "invalid" => Some(Self::Invalid),
            _ => None,
        }
    }
}

/// The licence settings: the endpoint, and the last answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The licence endpoint (an http or https address); empty until the owner sets it.
    pub endpoint: String,
    /// The last answer; `None` until the key is checked, and after a new key is saved.
    pub status: Option<LicenceStatus>,
    /// The date the licence ends, when the server gave one.
    pub expires_on: Option<NaiveDate>,
    /// When the answer was read, in UTC.
    pub checked_at: Option<String>,
}

/// The status as it is today: a valid licence whose date has passed is expired.
pub fn effective(settings: &Settings, today: NaiveDate) -> Option<LicenceStatus> {
    match settings.status {
        Some(LicenceStatus::Valid) if settings.expires_on.is_some_and(|e| e < today) => {
            Some(LicenceStatus::Expired)
        }
        other => other,
    }
}

/// Reads the settings.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn load_settings(db: &Database) -> Result<Settings, Error> {
    let value = match get_option(db, OPTION).await {
        Ok(Some(value)) => value,
        Ok(None) | Err(MetaError::InvalidJson(_)) => return Ok(Settings::default()),
        Err(MetaError::Database(e)) => return Err(e),
    };
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    Ok(Settings {
        endpoint: text("endpoint"),
        status: LicenceStatus::parse(&text("status")),
        expires_on: NaiveDate::parse_from_str(&text("expires_on"), "%Y-%m-%d").ok(),
        checked_at: Some(text("checked_at")).filter(|c| !c.is_empty()),
    })
}

/// Stores the settings.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save_settings(db: &Database, settings: &Settings) -> Result<(), Error> {
    let value = json!({
        "endpoint": settings.endpoint,
        "status": settings.status.map(LicenceStatus::slug).unwrap_or_default(),
        "expires_on": settings.expires_on.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        "checked_at": settings.checked_at.clone().unwrap_or_default(),
    });
    match set_option(db, OPTION, &value).await {
        Ok(()) => Ok(()),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(e)) => Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
            e.to_string(),
        ))),
    }
}

/// Saves the key, sealed with `site_secret`. A new key is unchecked: the stored status is cleared,
/// so the gated features stay locked until the key is checked.
///
/// # Errors
///
/// The key is empty, there is no site secret (a key cannot be sealed without one), or the
/// database refused the write.
pub async fn save_key(db: &Database, key: &str, site_secret: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("The licence key is empty.".to_owned());
    }
    if site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the key cannot be saved".to_owned(),
        );
    }
    let sealed =
        secrets::seal(site_secret, key).map_err(|_| "the key could not be sealed".to_owned())?;
    set_option(db, KEY_OPTION, &json!(sealed))
        .await
        .map_err(|_| "the key could not be stored".to_owned())?;
    let mut settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    settings.status = None;
    settings.expires_on = None;
    settings.checked_at = None;
    save_settings(db, &settings)
        .await
        .map_err(|_| "the settings could not be saved".to_owned())
}

/// The saved key, opened with `site_secret`; `None` when none is saved.
///
/// # Errors
///
/// The stored key does not open with the site secret.
pub async fn read_key(db: &Database, site_secret: &str) -> Result<Option<String>, String> {
    let stored = match get_option(db, KEY_OPTION).await {
        Ok(Some(Json::String(stored))) if !stored.is_empty() => stored,
        _ => return Ok(None),
    };
    secrets::reveal(&stored, site_secret)
        .map(|plain| (!plain.is_empty()).then_some(plain))
        .map_err(|_| "the saved key does not open with the site secret".to_owned())
}

/// Reads the server's answer: the status and the end date, when given.
///
/// # Errors
///
/// The body is not JSON, the status is none of the three, or the date is not `YYYY-MM-DD`.
pub fn parse_response(body: &str) -> Result<(LicenceStatus, Option<NaiveDate>), String> {
    let json: Json = serde_json::from_str(body)
        .map_err(|_| "the licence server did not return a licence answer".to_owned())?;
    let status = json
        .get("status")
        .and_then(Json::as_str)
        .and_then(LicenceStatus::parse)
        .ok_or_else(|| "the licence server's status is not valid, expired or invalid".to_owned())?;
    let expires_on = match json.get("expires_on").and_then(Json::as_str) {
        None => None,
        Some(date) => Some(
            NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .map_err(|_| "the licence server's end date is not YYYY-MM-DD".to_owned())?,
        ),
    };
    Ok((status, expires_on))
}

/// The blocking request. Its errors keep no address: the key is one of its parameters.
fn fetch(endpoint: &str, key: &str, site: &str) -> Result<String, String> {
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        return Err("the licence endpoint is an http or https address".to_owned());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let response = client
        .get(endpoint)
        .query(&[("key", key), ("site", site)])
        .send()
        .map_err(|e| {
            format!(
                "the licence server could not be reached: {}",
                e.without_url()
            )
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "the licence server answered {}",
            response.status().as_u16()
        ));
    }
    response
        .text()
        .map_err(|e| format!("the licence server did not answer: {}", e.without_url()))
}

/// Checks the saved key with the endpoint and stores the answer. A valid answer whose date has
/// passed is stored as expired. Returns the stored settings.
///
/// # Errors
///
/// No endpoint or no key is saved, the server could not be reached or refused, or its answer is
/// not a licence answer. Nothing is stored then: the last status stays.
pub async fn check(
    db: &Database,
    site_secret: &str,
    site: &str,
    today: NaiveDate,
) -> Result<Settings, String> {
    let mut settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    if settings.endpoint.trim().is_empty() {
        return Err("No licence endpoint is set: enter it on SEO > PRO licence.".to_owned());
    }
    let key = read_key(db, site_secret)
        .await?
        .ok_or_else(|| "No licence key is saved.".to_owned())?;
    let endpoint = settings.endpoint.clone();
    let site = site.to_owned();
    let body = tokio::task::spawn_blocking(move || fetch(&endpoint, &key, &site))
        .await
        .map_err(|e| e.to_string())??;
    let (status, expires_on) = parse_response(&body)?;
    settings.status = Some(status);
    settings.expires_on = expires_on;
    settings.checked_at = Some(
        Utc::now()
            .naive_utc()
            .trunc_subsecs(0)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
    );
    if effective(&settings, today) == Some(LicenceStatus::Expired) {
        settings.status = Some(LicenceStatus::Expired);
    }
    save_settings(db, &settings)
        .await
        .map_err(|_| "the answer could not be stored".to_owned())?;
    Ok(settings)
}

/// Whether the gated features are unlocked today: the stored status is valid and not past its
/// date.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn unlocked(db: &Database, today: NaiveDate) -> Result<bool, Error> {
    let settings = load_settings(db).await?;
    Ok(effective(&settings, today) == Some(LicenceStatus::Valid))
}

/// The notices about the licence: no key, not checked, invalid, expired, or expiring within
/// [`EXPIRY_NOTICE_DAYS`]. Empty when a valid licence has time left.
pub fn notices(settings: &Settings, has_key: bool, today: NaiveDate) -> Vec<String> {
    let locked = format!("the {GATED_FEATURE} features are locked");
    if !has_key {
        return vec![format!("No PRO licence key is saved: {locked}.")];
    }
    match effective(settings, today) {
        None => vec![format!(
            "The PRO licence has not been checked yet: {locked} until it is."
        )],
        Some(LicenceStatus::Invalid) => {
            vec![format!("The PRO licence key is not valid: {locked}.")]
        }
        Some(LicenceStatus::Expired) => vec![match settings.expires_on {
            Some(end) => format!("The PRO licence expired on {end}: {locked}."),
            None => format!("The PRO licence has expired: {locked}."),
        }],
        Some(LicenceStatus::Valid) => match settings.expires_on {
            Some(end) if (end - today).num_days() <= EXPIRY_NOTICE_DAYS => {
                let days = (end - today).num_days();
                let unit = if days == 1 { "day" } else { "days" };
                vec![format!("The PRO licence expires on {end} ({days} {unit}).")]
            }
            _ => Vec::new(),
        },
    }
}

/// The scheduled check: when a key and an endpoint are saved, checks them against the site's
/// address (the option `home`). Returns `None` when either is missing.
///
/// # Errors
///
/// The check failed (see [`check`]), or the database could not be read.
pub async fn scheduled_check(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<Option<Settings>, String> {
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    if settings.endpoint.trim().is_empty() || read_key(db, site_secret).await?.is_none() {
        return Ok(None);
    }
    let site = site_address(db).await;
    check(db, site_secret, &site, today).await.map(Some)
}

/// The site's address (the option `home`), sent to the licence server; empty when it is not set.
pub async fn site_address(db: &Database) -> String {
    match get_option(db, "home").await {
        Ok(Some(Json::String(home))) => home,
        _ => String::new(),
    }
}

/// Registers the daily check (see [`scheduled_check`]), with the site secret that seals the key.
pub fn register(scheduler: &crate::scheduler::Scheduler, site_secret: String) {
    let db = std::sync::Arc::clone(scheduler.database());
    scheduler.hooks().add_action(
        CHECK,
        crate::hooks::DEFAULT_PRIORITY,
        crate::hooks::Owner::Core,
        move |(): &()| {
            let today = Utc::now().date_naive();
            let outcome = tokio::runtime::Handle::current().block_on(scheduled_check(
                &db,
                &site_secret,
                today,
            ));
            match outcome {
                Ok(Some(settings)) => log::info!(
                    "The scheduled PRO licence check stored {}",
                    effective(&settings, today).map_or("no status", LicenceStatus::slug)
                ),
                Ok(None) => {}
                Err(e) => log::error!("The scheduled PRO licence check failed: {e}"),
            }
        },
    );
    scheduler.register(CHECK);
}

/// Schedules [`CHECK`] daily, the first run a day after the first start.
///
/// # Errors
///
/// The scheduler's error, from the database.
pub async fn schedule(
    scheduler: &crate::scheduler::Scheduler,
) -> Result<(), crate::scheduler::Error> {
    let first =
        Utc::now().naive_utc() + chrono::TimeDelta::from_std(CHECK_EVERY).unwrap_or_default();
    scheduler
        .schedule_recurring_from(first, CHECK_EVERY, CHECK)
        .await
}
