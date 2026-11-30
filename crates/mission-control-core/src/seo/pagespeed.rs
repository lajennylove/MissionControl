//! PageSpeed reports (SEOPress PRO feature 18): a page is tested with the PageSpeed Insights API,
//! and its lab performance score and Core Web Vitals are kept per test.
//!
//! The API is `runPagespeed` on the endpoint in [`Settings`] (Google's by default), with the page
//! address, the strategy (`mobile` or `desktop`) and, when the site has one, the Google API key.
//! The key is sealed in the database with the site secret, as the Mail plugin seals its keys
//! ([`crate::secrets`]); it is read only to make a request and never shown or logged. A failed
//! request's error keeps no address (the key is in it), and a refused test stores nothing.
//!
//! The metrics read from the Lighthouse result: the performance score (out of 100), Largest
//! Contentful Paint, Cumulative Layout Shift and Total Blocking Time. The field data (the
//! Chrome UX Report) is not read.

use std::time::Duration;

use chrono::{SubsecRound, Utc};
use orbit_orm::{Database, Error, raw};
use serde_json::{Value as Json, json};

use crate::content::{MetaError, get_option, set_option};
use crate::secrets;

/// The option of the settings (the endpoint).
pub const OPTION: &str = "mc_seo_pagespeed";
/// The option of the sealed API key.
pub const KEY_OPTION: &str = "mc_seo_pagespeed_key";
/// Google's endpoint.
pub const DEFAULT_ENDPOINT: &str = "https://www.googleapis.com/pagespeedonline/v5/runPagespeed";

/// The device a test emulates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// A phone.
    Mobile,
    /// A desktop computer.
    Desktop,
}

impl Strategy {
    /// The value the API and the table take.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Desktop => "desktop",
        }
    }

    /// The strategy with `slug`.
    pub fn parse(slug: &str) -> Option<Self> {
        match slug.trim() {
            "mobile" => Some(Self::Mobile),
            "desktop" => Some(Self::Desktop),
            _ => None,
        }
    }
}

/// The settings: the endpoint the tests go to (the default when unset), whether the pages in
/// `urls` are tested every day, and those pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The `runPagespeed` address.
    pub endpoint: String,
    /// Whether the scheduler tests the pages in `urls` every day.
    pub retest: bool,
    /// The pages the scheduled tests cover (at most [`MAX_RETEST_URLS`]).
    pub urls: Vec<String>,
}

/// The most pages a scheduled test covers.
pub const MAX_RETEST_URLS: usize = 10;

/// The action the scheduler runs for the daily re-tests.
pub const RETEST: crate::hooks::Action<()> = crate::hooks::Action::new("mc_pagespeed_retest");

/// How often the scheduled re-tests run.
pub const RETEST_EVERY: Duration = Duration::from_secs(60 * 60 * 24);

impl Settings {
    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(value)) => Ok(Self {
                endpoint: value
                    .get("endpoint")
                    .and_then(Json::as_str)
                    .filter(|e| !e.trim().is_empty())
                    .unwrap_or(DEFAULT_ENDPOINT)
                    .to_owned(),
                retest: value.get("retest").and_then(Json::as_bool).unwrap_or(false),
                urls: value
                    .get("urls")
                    .and_then(Json::as_array)
                    .map(|urls| {
                        urls.iter()
                            .filter_map(Json::as_str)
                            .map(str::to_owned)
                            .take(MAX_RETEST_URLS)
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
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
        let value = json!({"endpoint": self.endpoint, "retest": self.retest, "urls": self.urls});
        match set_option(db, OPTION, &value).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            endpoint: DEFAULT_ENDPOINT.to_owned(),
            retest: false,
            urls: Vec::new(),
        }
    }
}

/// Stores the settings (see [`Settings::save`]).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save_settings(db: &Database, settings: &Settings) -> Result<(), Error> {
    settings.save(db).await
}

/// The Chrome UX Report field data of a page: the 75th percentile of each metric, and the worst
/// of the three categories (`FAST`, `AVERAGE` or `SLOW`, or the same words the API gives).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Largest Contentful Paint, in milliseconds.
    pub lcp_ms: i64,
    /// Cumulative Layout Shift, times 1000.
    pub cls_milli: i64,
    /// Interaction to Next Paint, in milliseconds.
    pub inp_ms: i64,
    /// The worst category of the three.
    pub category: String,
}

/// The rank of a category: higher is worse.
fn category_rank(category: &str) -> u8 {
    match category {
        "FAST" | "GOOD" => 0,
        "AVERAGE" | "NEEDS_IMPROVEMENT" | "MODERATE" => 1,
        _ => 2,
    }
}

/// The lab metrics of one test, and the field data when the API gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metrics {
    /// The performance score, out of 100.
    pub performance: i64,
    /// Largest Contentful Paint, in milliseconds.
    pub lcp_ms: i64,
    /// Cumulative Layout Shift, times 1000.
    pub cls_milli: i64,
    /// Total Blocking Time, in milliseconds.
    pub tbt_ms: i64,
    /// The field data, when the page has enough real visits to have some.
    pub field: Option<Field>,
}

/// A stored test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The test's id.
    pub id: i64,
    /// The page tested.
    pub url: String,
    /// `mobile` or `desktop`.
    pub strategy: String,
    /// The performance score, out of 100.
    pub performance: i64,
    /// Largest Contentful Paint, in milliseconds.
    pub lcp_ms: i64,
    /// Cumulative Layout Shift, times 1000.
    pub cls_milli: i64,
    /// Total Blocking Time, in milliseconds.
    pub tbt_ms: i64,
    /// When the test ran, in UTC.
    pub checked_at: String,
    /// The field data of the test, when it had some.
    pub field: Option<Field>,
}

/// Reads the metrics of a PageSpeed response body. A response with an `error` is the reason the
/// test was refused.
///
/// # Errors
///
/// The refusal the API gave, or that the body is not a Lighthouse result.
pub fn parse_result(body: &str) -> Result<Metrics, String> {
    let json: Json =
        serde_json::from_str(body).map_err(|_| "PageSpeed did not return a result".to_owned())?;
    if let Some(message) = json.pointer("/error/message").and_then(Json::as_str) {
        return Err(format!("PageSpeed refused the test: {message}"));
    }
    let lighthouse = json
        .get("lighthouseResult")
        .ok_or_else(|| "PageSpeed did not return a Lighthouse result".to_owned())?;
    let score = lighthouse
        .pointer("/categories/performance/score")
        .and_then(Json::as_f64)
        .unwrap_or(0.0);
    let audit = |id: &str| {
        lighthouse
            .pointer(&format!("/audits/{id}/numericValue"))
            .and_then(Json::as_f64)
            .unwrap_or(0.0)
    };
    let metric = |name: &str| json.pointer(&format!("/loadingExperience/metrics/{name}"));
    let percentile = |name: &str| {
        metric(name)
            .and_then(|m| m.get("percentile"))
            .and_then(Json::as_f64)
    };
    let field = match (
        percentile("LARGEST_CONTENTFUL_PAINT_MS"),
        percentile("CUMULATIVE_LAYOUT_SHIFT_SCORE"),
        percentile("INTERACTION_TO_NEXT_PAINT"),
    ) {
        (None, None, None) => None,
        (lcp, cls, inp) => {
            let category = [
                "LARGEST_CONTENTFUL_PAINT_MS",
                "CUMULATIVE_LAYOUT_SHIFT_SCORE",
                "INTERACTION_TO_NEXT_PAINT",
            ]
            .iter()
            .filter_map(|name| {
                metric(name)
                    .and_then(|m| m.get("category"))
                    .and_then(Json::as_str)
            })
            .max_by_key(|c| category_rank(c))
            .unwrap_or_default()
            .to_owned();
            Some(Field {
                lcp_ms: lcp.unwrap_or(0.0).round() as i64,
                // The API gives the score times 100 (7 is 0.07).
                cls_milli: (cls.unwrap_or(0.0) * 10.0).round() as i64,
                inp_ms: inp.unwrap_or(0.0).round() as i64,
                category,
            })
        }
    };
    Ok(Metrics {
        performance: (score * 100.0).round() as i64,
        lcp_ms: audit("largest-contentful-paint").round() as i64,
        cls_milli: (audit("cumulative-layout-shift") * 1000.0).round() as i64,
        tbt_ms: audit("total-blocking-time").round() as i64,
        field,
    })
}

/// Saves the API key, sealed with `site_secret`.
///
/// # Errors
///
/// Fails when there is no site secret (a key cannot be sealed without one), or with the
/// database's error.
pub async fn save_key(db: &Database, key: &str, site_secret: &str) -> Result<(), String> {
    if site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the key cannot be saved".to_owned(),
        );
    }
    let sealed = secrets::seal(site_secret, key.trim())
        .map_err(|_| "the key could not be sealed".to_owned())?;
    set_option(db, KEY_OPTION, &json!(sealed))
        .await
        .map_err(|_| "the key could not be stored".to_owned())
}

/// The saved API key, opened with `site_secret`; `None` when none is saved.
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

/// Tests `url` with `endpoint` and stores the result. Returns the stored test.
///
/// # Errors
///
/// The request failed, or PageSpeed refused the test (the reason, without the key); nothing is
/// stored then.
pub async fn run_report(
    db: &Database,
    endpoint: &str,
    key: Option<String>,
    url: &str,
    strategy: Strategy,
) -> Result<Report, String> {
    let endpoint = endpoint.to_owned();
    let page = url.trim().to_owned();
    let body =
        tokio::task::spawn_blocking(move || fetch(&endpoint, &page, strategy, key.as_deref()))
            .await
            .map_err(|e| e.to_string())??;
    let metrics = parse_result(&body)?;
    let checked_at = Utc::now()
        .naive_utc()
        .trunc_subsecs(0)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let field = metrics.field.clone().unwrap_or(Field {
        lcp_ms: 0,
        cls_milli: 0,
        inp_ms: 0,
        category: String::new(),
    });
    raw::execute(
        db,
        "INSERT INTO pagespeed_reports (url, strategy, performance, lcp_ms, cls_milli, tbt_ms, \
         checked_at, field_lcp_ms, field_cls_milli, field_inp_ms, field_category) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            url.trim().into(),
            strategy.slug().into(),
            metrics.performance.into(),
            metrics.lcp_ms.into(),
            metrics.cls_milli.into(),
            metrics.tbt_ms.into(),
            checked_at.clone().into(),
            field.lcp_ms.into(),
            field.cls_milli.into(),
            field.inp_ms.into(),
            field.category.clone().into(),
        ],
    )
    .await
    .map_err(|e| e.to_string())?;
    let id: i64 = raw::fetch_scalar(db, "SELECT MAX(id) FROM pagespeed_reports", &[])
        .await
        .map_err(|e| e.to_string())?;
    Ok(Report {
        id,
        url: url.trim().to_owned(),
        strategy: strategy.slug().to_owned(),
        performance: metrics.performance,
        lcp_ms: metrics.lcp_ms,
        cls_milli: metrics.cls_milli,
        tbt_ms: metrics.tbt_ms,
        checked_at,
        field: metrics.field,
    })
}

/// The blocking request. Its errors keep no address, because the key is one of its parameters.
fn fetch(
    endpoint: &str,
    url: &str,
    strategy: Strategy,
    key: Option<&str>,
) -> Result<String, String> {
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        return Err("the endpoint is an http or https address".to_owned());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let mut query = vec![
        ("url", url.to_owned()),
        ("strategy", strategy.slug().to_owned()),
    ];
    if let Some(key) = key {
        query.push(("key", key.to_owned()));
    }
    let response = client
        .get(endpoint)
        .query(&query)
        .send()
        .map_err(|e| format!("PageSpeed could not be reached: {}", e.without_url()))?;
    response
        .text()
        .map_err(|e| format!("PageSpeed did not answer: {}", e.without_url()))
}

/// One stored test as a row: id, page, strategy, score, LCP, CLS, TBT, the time, and the field
/// data (LCP, CLS, INP and their category, empty when the test had none).
type ReportRow = (
    i64,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    String,
    i64,
    i64,
    i64,
    String,
);

/// The latest `limit` tests, newest first.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn list(db: &Database, limit: i64) -> Result<Vec<Report>, Error> {
    let rows: Vec<ReportRow> = raw::fetch_all(
        db,
        "SELECT id, url, strategy, performance, lcp_ms, cls_milli, tbt_ms, checked_at, \
         field_lcp_ms, field_cls_milli, field_inp_ms, field_category \
         FROM pagespeed_reports ORDER BY id DESC LIMIT ?",
        &[limit.into()],
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                url,
                strategy,
                performance,
                lcp_ms,
                cls_milli,
                tbt_ms,
                checked_at,
                f_lcp,
                f_cls,
                f_inp,
                f_cat,
            )| {
                Report {
                    id,
                    url,
                    strategy,
                    performance,
                    lcp_ms,
                    cls_milli,
                    tbt_ms,
                    checked_at,
                    field: (!f_cat.is_empty()).then_some(Field {
                        lcp_ms: f_lcp,
                        cls_milli: f_cls,
                        inp_ms: f_inp,
                        category: f_cat,
                    }),
                }
            },
        )
        .collect())
}

/// Runs the scheduled tests: each page in the settings is tested once, mobile, with `key`.
/// Returns how many tests were stored (a refused page is left out, without stopping the rest).
///
/// # Errors
///
/// Fails with the database's error when the settings cannot be read.
pub async fn retest(db: &Database, key: Option<String>) -> Result<usize, Error> {
    let settings = Settings::load(db).await?;
    let mut stored = 0;
    for url in &settings.urls {
        match run_report(db, &settings.endpoint, key.clone(), url, Strategy::Mobile).await {
            Ok(_) => stored += 1,
            Err(reason) => log::error!("A scheduled PageSpeed test of {url} failed: {reason}"),
        }
    }
    Ok(stored)
}

/// Registers the daily re-tests: while the settings have them on, each run tests the listed
/// pages with the saved key (opened with `site_secret`).
pub fn register(scheduler: &crate::scheduler::Scheduler, site_secret: String) {
    let db = std::sync::Arc::clone(scheduler.database());
    scheduler.hooks().add_action(
        RETEST,
        crate::hooks::DEFAULT_PRIORITY,
        crate::hooks::Owner::Core,
        move |(): &()| {
            let outcome = tokio::runtime::Handle::current().block_on(async {
                let settings = Settings::load(&db).await?;
                if !settings.retest {
                    return Ok(None);
                }
                let key = read_key(&db, &site_secret).await.ok().flatten();
                retest(&db, key).await.map(Some)
            });
            match outcome {
                Ok(Some(n)) => log::info!("The scheduled PageSpeed tests stored {n} reports"),
                Ok(None) => {}
                Err(e) => log::error!("could not run the scheduled PageSpeed tests: {e}"),
            }
        },
    );
    scheduler.register(RETEST);
}

/// Schedules [`RETEST`] daily, the first run a day after the first start (as the other scheduled
/// checks do).
///
/// # Errors
///
/// The scheduler's error, from the database.
pub async fn schedule(
    scheduler: &crate::scheduler::Scheduler,
) -> Result<(), crate::scheduler::Error> {
    let first = chrono::Utc::now().naive_utc()
        + chrono::TimeDelta::from_std(RETEST_EVERY).unwrap_or_default();
    scheduler
        .schedule_recurring_from(first, RETEST_EVERY, RETEST)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_metrics_are_read_from_the_lighthouse_result() {
        let body = r#"{"lighthouseResult":{"categories":{"performance":{"score":0.5}},
            "audits":{"largest-contentful-paint":{"numericValue":1000.4},
            "cumulative-layout-shift":{"numericValue":0.0123},"total-blocking-time":{"numericValue":0}}}}"#;
        assert_eq!(
            parse_result(body),
            Ok(Metrics {
                performance: 50,
                lcp_ms: 1000,
                cls_milli: 12,
                tbt_ms: 0,
                field: None,
            })
        );
    }

    #[test]
    fn a_refusal_is_its_message_and_a_bad_body_is_named() {
        assert_eq!(
            parse_result(r#"{"error":{"message":"Quota exceeded"}}"#),
            Err("PageSpeed refused the test: Quota exceeded".to_owned())
        );
        assert!(parse_result("<html>").is_err());
        assert!(parse_result("{}").is_err());
    }

    #[test]
    fn strategies_parse_their_slugs() {
        assert_eq!(Strategy::parse("desktop"), Some(Strategy::Desktop));
        assert_eq!(Strategy::parse("tablet"), None);
    }
}
