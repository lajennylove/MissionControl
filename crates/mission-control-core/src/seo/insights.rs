//! SEOPress Insights (SEOPress PRO feature 22, task MC-T22).
//!
//! The keyword rank tracker: up to [`MAX_KEYWORDS`] keywords per site, each checked once a day in
//! one of [`LOCATIONS`] (52 Google locations, by their country code), against a rank provider's
//! endpoint. The provider is a `GET` with the keyword as `q`, the location as `gl` and the number
//! of results as `num`, the key as a bearer token, and the answer
//! `{"results": [{"url": "..."}, ...]}` in ranking order. The site's position is the first result
//! on its domain or a subdomain of it; 0 means none in the top [`RESULTS`].
//!
//! The provider key is sealed in the database with the site secret, as the other keys are
//! ([`crate::secrets`]). The whole feature is gated by the PRO licence ([`super::licence`]): while
//! it is not valid, nothing is checked and the screens refuse their saves.

use std::time::Duration;

use chrono::{NaiveDate, SubsecRound, Utc};
use orbit_orm::{Database, Error, raw};
use serde_json::{Value as Json, json};

use super::licence;
use crate::content::{MetaError, get_option, set_option};
use crate::hooks::Hooks;
use crate::mail::{MailMessage, mc_send_mail};
use crate::secrets;

/// A rank drop worth an alert: this many places down, or out of the top results.
pub const ALERT_DROP: i64 = 5;

/// The option of the settings: the domain, the location, the keywords and the rank endpoint.
pub const OPTION: &str = "mc_seo_insights";
/// The most keywords a site tracks.
pub const MAX_KEYWORDS: usize = 50;
/// The most competitor domains a site tracks.
pub const MAX_COMPETITORS: usize = 10;
/// The results read for each keyword: the top 100.
pub const RESULTS: usize = 100;
/// The message every refused Insights action gives while the licence is not valid.
pub const LOCKED: &str =
    "The SEOPress Insights features are locked: enter a valid PRO licence on SEO > PRO licence.";
/// The locations a keyword is checked in: 52 Google country domains, by country code.
pub const LOCATIONS: [(&str, &str); 52] = [
    ("us", "United States"),
    ("ca", "Canada"),
    ("mx", "Mexico"),
    ("br", "Brazil"),
    ("ar", "Argentina"),
    ("cl", "Chile"),
    ("co", "Colombia"),
    ("pe", "Peru"),
    ("uy", "Uruguay"),
    ("gb", "United Kingdom"),
    ("ie", "Ireland"),
    ("fr", "France"),
    ("de", "Germany"),
    ("es", "Spain"),
    ("it", "Italy"),
    ("pt", "Portugal"),
    ("nl", "Netherlands"),
    ("be", "Belgium"),
    ("ch", "Switzerland"),
    ("at", "Austria"),
    ("se", "Sweden"),
    ("no", "Norway"),
    ("dk", "Denmark"),
    ("fi", "Finland"),
    ("pl", "Poland"),
    ("cz", "Czechia"),
    ("sk", "Slovakia"),
    ("hu", "Hungary"),
    ("ro", "Romania"),
    ("bg", "Bulgaria"),
    ("gr", "Greece"),
    ("hr", "Croatia"),
    ("si", "Slovenia"),
    ("ee", "Estonia"),
    ("lv", "Latvia"),
    ("lt", "Lithuania"),
    ("cy", "Cyprus"),
    ("tr", "Turkey"),
    ("il", "Israel"),
    ("ae", "United Arab Emirates"),
    ("sa", "Saudi Arabia"),
    ("eg", "Egypt"),
    ("za", "South Africa"),
    ("ng", "Nigeria"),
    ("ke", "Kenya"),
    ("in", "India"),
    ("jp", "Japan"),
    ("kr", "South Korea"),
    ("sg", "Singapore"),
    ("au", "Australia"),
    ("nz", "New Zealand"),
    ("ph", "Philippines"),
];

/// The name of the location with `code`, when it is one of [`LOCATIONS`].
pub fn location_name(code: &str) -> Option<&'static str> {
    LOCATIONS
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, name)| *name)
}

/// The option of the sealed key of `provider` (`rank`).
pub fn key_option(provider: &str) -> String {
    format!("mc_seo_insights_key_{provider}")
}

/// The Insights settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The site's domain, such as `example.com` (a subdomain of it counts).
    pub domain: String,
    /// The location's country code, one of [`LOCATIONS`].
    pub location: String,
    /// The keywords tracked, at most [`MAX_KEYWORDS`].
    pub keywords: Vec<String>,
    /// The rank provider's endpoint.
    pub rank_endpoint: String,
    /// The competitors' domains, at most [`MAX_COMPETITORS`]; ranked from the same results.
    pub competitors: Vec<String>,
    /// The backlink provider's endpoint.
    pub backlinks_endpoint: String,
    /// The Google Trends provider's endpoint.
    pub trends_endpoint: String,
    /// The address the drop alerts are mailed to; empty turns the mail off.
    pub alert_email: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            domain: String::new(),
            location: "us".to_owned(),
            keywords: Vec::new(),
            rank_endpoint: String::new(),
            competitors: Vec::new(),
            backlinks_endpoint: String::new(),
            trends_endpoint: String::new(),
            alert_email: String::new(),
        }
    }
}

/// The competitors of a form: one domain per line, lowercase, blank lines and repeats dropped.
///
/// # Errors
///
/// A line is not a bare domain, or there are more than [`MAX_COMPETITORS`].
pub fn parse_domains(text: &str) -> Result<Vec<String>, String> {
    let mut domains: Vec<String> = Vec::new();
    for line in text
        .lines()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
    {
        if line.contains(['/', ':', ' ']) {
            return Err(format!(
                "{line} is not a domain: enter the domain only, such as example.com."
            ));
        }
        if !domains.contains(&line) {
            domains.push(line);
        }
    }
    if domains.len() > MAX_COMPETITORS {
        return Err(format!(
            "Enter at most {MAX_COMPETITORS} competitor domains, one per line."
        ));
    }
    Ok(domains)
}

/// The keywords of a form: one per line, trimmed, blank lines and repeats dropped.
///
/// # Errors
///
/// More than [`MAX_KEYWORDS`] keywords.
pub fn parse_keywords(text: &str) -> Result<Vec<String>, String> {
    let mut keywords: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !keywords.iter().any(|k| k == line) {
            keywords.push(line.to_owned());
        }
    }
    if keywords.len() > MAX_KEYWORDS {
        return Err(format!(
            "Enter at most {MAX_KEYWORDS} keywords, one per line."
        ));
    }
    Ok(keywords)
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
    let location = text("location");
    let list = |name: &str| -> Vec<String> {
        value
            .get(name)
            .and_then(Json::as_array)
            .map(|k| {
                k.iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok(Settings {
        competitors: list("competitors"),
        backlinks_endpoint: text("backlinks_endpoint"),
        trends_endpoint: text("trends_endpoint"),
        alert_email: text("alert_email"),
        domain: text("domain"),
        location: if location.is_empty() {
            Settings::default().location
        } else {
            location
        },
        keywords: value
            .get("keywords")
            .and_then(Json::as_array)
            .map(|k| {
                k.iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        rank_endpoint: text("rank_endpoint"),
    })
}

/// Stores the settings.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save_settings(db: &Database, settings: &Settings) -> Result<(), Error> {
    let value = json!({
        "domain": settings.domain,
        "location": settings.location,
        "keywords": settings.keywords,
        "rank_endpoint": settings.rank_endpoint,
        "competitors": settings.competitors,
        "backlinks_endpoint": settings.backlinks_endpoint,
        "trends_endpoint": settings.trends_endpoint,
        "alert_email": settings.alert_email,
    });
    match set_option(db, OPTION, &value).await {
        Ok(()) => Ok(()),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(e)) => Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
            e.to_string(),
        ))),
    }
}

/// Saves the key of `provider`, sealed with `site_secret`.
///
/// # Errors
///
/// The key is empty, there is no site secret, or the database refused the write.
pub async fn save_key(
    db: &Database,
    provider: &str,
    key: &str,
    site_secret: &str,
) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("The key is empty.".to_owned());
    }
    if site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the key cannot be saved".to_owned(),
        );
    }
    let sealed =
        secrets::seal(site_secret, key).map_err(|_| "the key could not be sealed".to_owned())?;
    set_option(db, &key_option(provider), &json!(sealed))
        .await
        .map_err(|_| "the key could not be stored".to_owned())
}

/// The saved key of `provider`, opened with `site_secret`; `None` when none is saved.
///
/// # Errors
///
/// The stored key does not open with the site secret.
pub async fn read_key(
    db: &Database,
    provider: &str,
    site_secret: &str,
) -> Result<Option<String>, String> {
    let stored = match get_option(db, &key_option(provider)).await {
        Ok(Some(Json::String(stored))) if !stored.is_empty() => stored,
        _ => return Ok(None),
    };
    secrets::reveal(&stored, site_secret)
        .map(|plain| (!plain.is_empty()).then_some(plain))
        .map_err(|_| "the saved key does not open with the site secret".to_owned())
}

/// The host of an http or https address, without the scheme, the path or a port; `None` for
/// anything else.
fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// The 1-based position of the first of `urls` on `domain` or one of its subdomains.
pub fn position_of(domain: &str, urls: &[String]) -> Option<usize> {
    let domain = domain
        .trim()
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    let suffix = format!(".{domain}");
    urls.iter()
        .position(|url| host_of(url).is_some_and(|host| host == domain || host.ends_with(&suffix)))
        .map(|i| i + 1)
}

/// The result URLs of a provider's answer, in ranking order.
///
/// # Errors
///
/// The body is not JSON, or it has no `results` list of URLs.
pub fn parse_results(body: &str) -> Result<Vec<String>, String> {
    let json: Json = serde_json::from_str(body)
        .map_err(|_| "the rank provider did not return a result list".to_owned())?;
    let results = json
        .get("results")
        .and_then(Json::as_array)
        .ok_or_else(|| "the rank provider did not return a result list".to_owned())?;
    Ok(results
        .iter()
        .filter_map(|r| r.get("url").and_then(Json::as_str).map(str::to_owned))
        .collect())
}

/// The blocking request to a provider. Its errors keep no address, and the key travels in a
/// header, so they hold none.
fn request(endpoint: &str, key: &str, query: &[(&str, String)]) -> Result<String, String> {
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        return Err("the rank provider's endpoint is an http or https address".to_owned());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let response = client
        .get(endpoint)
        .bearer_auth(key)
        .query(query)
        .send()
        .map_err(|e| {
            format!(
                "the rank provider could not be reached: {}",
                e.without_url()
            )
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "the rank provider answered {}",
            response.status().as_u16()
        ));
    }
    response
        .text()
        .map_err(|e| format!("the rank provider did not answer: {}", e.without_url()))
}

/// What a run checked: the keywords, how many of them the site ranks for, and the drops since the
/// previous check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankRun {
    /// The keywords checked.
    pub checked: usize,
    /// The keywords the site is in the top [`RESULTS`] for.
    pub found: usize,
    /// One line per keyword that fell by [`ALERT_DROP`] places or more, or out of the top results.
    pub drops: Vec<String>,
}

fn now() -> String {
    Utc::now()
        .naive_utc()
        .trunc_subsecs(0)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Checks every keyword now and stores each position.
///
/// # Errors
///
/// The licence is not valid, the settings or the key are missing, a request failed (nothing
/// after it is checked), or the database refused a row.
pub async fn run_ranks(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<RankRun, String> {
    if !licence::unlocked(db, today)
        .await
        .map_err(|_| "the licence could not be read".to_owned())?
    {
        return Err(LOCKED.to_owned());
    }
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    if settings.domain.is_empty() || settings.keywords.is_empty() {
        return Err("Enter the site's domain and at least one keyword.".to_owned());
    }
    if settings.rank_endpoint.is_empty() {
        return Err("Enter the rank provider's endpoint.".to_owned());
    }
    let key = read_key(db, "rank", site_secret)
        .await?
        .ok_or_else(|| "No rank provider key is saved.".to_owned())?;
    let checked_at = now();
    let mut found = 0;
    let mut drops = Vec::new();
    for keyword in &settings.keywords {
        let previous = history(db, keyword, &settings.location)
            .await
            .map_err(|e| e.to_string())?
            .first()
            .map(|(position, _, _)| *position);
        let endpoint = settings.rank_endpoint.clone();
        let key = key.clone();
        let query = vec![
            ("q", keyword.clone()),
            ("gl", settings.location.clone()),
            ("num", RESULTS.to_string()),
        ];
        let body = tokio::task::spawn_blocking(move || request(&endpoint, &key, &query))
            .await
            .map_err(|e| e.to_string())??;
        let urls = parse_results(&body)?;
        let (position, url) = match position_of(&settings.domain, &urls) {
            Some(position) => {
                found += 1;
                (position, urls[position - 1].clone())
            }
            None => (0, String::new()),
        };
        if let Some(before) = previous.filter(|before| *before > 0) {
            if position == 0 {
                drops.push(format!("{keyword} left the top {RESULTS} (was {before})"));
            } else if position as i64 - before >= ALERT_DROP {
                drops.push(format!("{keyword} dropped from {before} to {position}"));
            }
        }
        for competitor in &settings.competitors {
            let position = position_of(competitor, &urls).unwrap_or(0);
            let url = if position == 0 {
                String::new()
            } else {
                urls[position - 1].clone()
            };
            raw::execute(
                db,
                "INSERT INTO insights_competitor_ranks (domain, keyword, location, position, url, \
                 checked_at) VALUES (?, ?, ?, ?, ?, ?)",
                &[
                    competitor.clone().into(),
                    keyword.clone().into(),
                    settings.location.clone().into(),
                    (position as i64).into(),
                    url.into(),
                    checked_at.clone().into(),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        raw::execute(
            db,
            "INSERT INTO insights_ranks (keyword, location, position, url, checked_at) \
             VALUES (?, ?, ?, ?, ?)",
            &[
                keyword.clone().into(),
                settings.location.clone().into(),
                (position as i64).into(),
                url.into(),
                checked_at.clone().into(),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(RankRun {
        checked: settings.keywords.len(),
        found,
        drops,
    })
}

/// The scheduled run: checks the keywords when the licence is valid and the tracker is set up
/// (the domain, the keywords, the endpoint and the key). Returns `None` when it is not.
///
/// # Errors
///
/// The run failed (see [`run_ranks`]).
pub async fn run_daily(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<Option<RankRun>, String> {
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    let unlocked = licence::unlocked(db, today)
        .await
        .map_err(|_| "the licence could not be read".to_owned())?;
    if !unlocked
        || settings.domain.is_empty()
        || settings.keywords.is_empty()
        || settings.rank_endpoint.is_empty()
        || read_key(db, "rank", site_secret).await?.is_none()
    {
        return Ok(None);
    }
    run_ranks(db, site_secret, today).await.map(Some)
}

/// The last two checks of a keyword in a location: position, URL and time, newest first.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn history(
    db: &Database,
    keyword: &str,
    location: &str,
) -> Result<Vec<(i64, String, String)>, Error> {
    raw::fetch_all(
        db,
        "SELECT position, url, checked_at FROM insights_ranks \
         WHERE keyword = ? AND location = ? ORDER BY id DESC LIMIT 2",
        &[keyword.into(), location.into()],
    )
    .await
}

/// The most points of a trend series kept (a year, weekly).
pub const MAX_TREND_POINTS: usize = 52;

/// Reads a trends provider's answer: `{"points": [{"date": "YYYY-MM-DD", "value": N}, ...]}`, in
/// time order.
///
/// # Errors
///
/// The body is not JSON, or a point has no date or no whole-number value.
pub fn parse_trends(body: &str) -> Result<Vec<(String, i64)>, String> {
    let json: Json = serde_json::from_str(body)
        .map_err(|_| "the trends provider did not return a series".to_owned())?;
    let points = json
        .get("points")
        .and_then(Json::as_array)
        .ok_or_else(|| "the trends provider did not return a series".to_owned())?;
    points
        .iter()
        .map(|p| {
            let date = p.get("date").and_then(Json::as_str);
            let value = p.get("value").and_then(Json::as_i64);
            match (date, value) {
                (Some(date), Some(value)) => Ok((date.to_owned(), value)),
                _ => {
                    Err("the trends provider returned a point without a date or a value".to_owned())
                }
            }
        })
        .collect()
}

/// Reads each keyword's trend series now and stores the latest value and the last
/// [`MAX_TREND_POINTS`] points. Returns `None` when the licence is not valid or the trends are not
/// set up (the endpoint, the keywords and the key); otherwise how many series were stored.
///
/// # Errors
///
/// A request failed (the series before it are stored), or an answer is not a series.
pub async fn run_trends_daily(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<Option<usize>, String> {
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    let unlocked = licence::unlocked(db, today)
        .await
        .map_err(|_| "the licence could not be read".to_owned())?;
    if !unlocked
        || settings.keywords.is_empty()
        || settings.trends_endpoint.is_empty()
        || read_key(db, "trends", site_secret).await?.is_none()
    {
        return Ok(None);
    }
    let key = read_key(db, "trends", site_secret)
        .await?
        .unwrap_or_default();
    let checked_at = now();
    let mut stored = 0;
    for keyword in &settings.keywords {
        let endpoint = settings.trends_endpoint.clone();
        let key = key.clone();
        let query = vec![("q", keyword.clone()), ("geo", settings.location.clone())];
        let body = tokio::task::spawn_blocking(move || request(&endpoint, &key, &query))
            .await
            .map_err(|e| e.to_string())??;
        let series = parse_trends(&body)?;
        let latest = series.last().map_or(0, |(_, value)| *value);
        let tail: Vec<serde_json::Value> = series
            .iter()
            .rev()
            .take(MAX_TREND_POINTS)
            .rev()
            .map(|(date, value)| json!({"date": date, "value": value}))
            .collect();
        raw::execute(
            db,
            "INSERT INTO insights_trends (keyword, location, latest_value, points, checked_at) \
             VALUES (?, ?, ?, ?, ?)",
            &[
                keyword.clone().into(),
                settings.location.clone().into(),
                latest.into(),
                Json::Array(tail).to_string().into(),
                checked_at.clone().into(),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        stored += 1;
    }
    Ok(Some(stored))
}

/// The latest trend value of `keyword` in `location`, or `None` when no series was stored.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn latest_trend(
    db: &Database,
    keyword: &str,
    location: &str,
) -> Result<Option<i64>, Error> {
    let rows: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT latest_value FROM insights_trends WHERE keyword = ? AND location = ? \
         ORDER BY id DESC LIMIT 1",
        &[keyword.into(), location.into()],
    )
    .await?;
    Ok(rows.first().map(|(value,)| *value))
}

/// Sends the drops of a run: mailed to the alert address through the mail transport, and posted
/// to the Slack webhook (the key `slack`). Returns whether it was mailed and whether it was
/// posted. Nothing is sent when there is no drop.
///
/// # Errors
///
/// The mail could not be sent, or the webhook refused the post.
pub async fn send_alerts(
    db: &Database,
    hooks: &Hooks,
    site_secret: &str,
    run: &RankRun,
) -> Result<(bool, bool), String> {
    if run.drops.is_empty() {
        return Ok((false, false));
    }
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    let text = format!(
        "SEO rank drops for {} ({}):\n{}",
        settings.domain,
        settings.location,
        run.drops.join("\n")
    );
    let mailed = if settings.alert_email.is_empty() {
        false
    } else {
        let message = MailMessage::text(
            settings.alert_email.clone(),
            format!("SEO rank drops for {}", settings.domain),
            text.clone(),
        );
        mc_send_mail(db, hooks, message)
            .await
            .map_err(|_| "the alert mail could not be sent".to_owned())?;
        true
    };
    let posted = match read_key(db, "slack", site_secret).await? {
        None => false,
        Some(webhook) => {
            let body = text.clone();
            tokio::task::spawn_blocking(move || post_webhook(&webhook, &body))
                .await
                .map_err(|e| e.to_string())??;
            true
        }
    };
    Ok((mailed, posted))
}

/// Posts `text` to a Slack incoming webhook. Its errors keep no address: the webhook is the key.
fn post_webhook(webhook: &str, text: &str) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let response = client
        .post(webhook)
        .header("Content-Type", "application/json")
        .body(json!({ "text": text }).to_string())
        .send()
        .map_err(|e| {
            format!(
                "the Slack webhook could not be reached: {}",
                e.without_url()
            )
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "the Slack webhook answered {}",
            response.status().as_u16()
        ));
    }
    Ok(())
}

/// The latest position of `domain` for `keyword` in `location` (0 when it was not in the top
/// results), or `None` when it has not been checked.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn competitor_position(
    db: &Database,
    domain: &str,
    keyword: &str,
    location: &str,
) -> Result<Option<i64>, Error> {
    let rows: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT position FROM insights_competitor_ranks \
         WHERE domain = ? AND keyword = ? AND location = ? ORDER BY id DESC LIMIT 1",
        &[domain.into(), keyword.into(), location.into()],
    )
    .await?;
    Ok(rows.first().map(|(position,)| *position))
}

/// One backlink check: the links to the site, and the domains they come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacklinkCheck {
    /// The backlinks counted.
    pub backlinks: i64,
    /// The referring domains counted.
    pub referring_domains: i64,
}

/// Reads a backlink provider's answer: `{"backlinks": N, "referring_domains": M}`.
///
/// # Errors
///
/// The body is not JSON, or either count is missing or not a whole number.
pub fn parse_backlinks(body: &str) -> Result<BacklinkCheck, String> {
    let json: Json = serde_json::from_str(body)
        .map_err(|_| "the backlink provider did not return a count".to_owned())?;
    let count = |name: &str| {
        json.get(name)
            .and_then(Json::as_i64)
            .filter(|n| *n >= 0)
            .ok_or_else(|| "the backlink provider did not return a count".to_owned())
    };
    Ok(BacklinkCheck {
        backlinks: count("backlinks")?,
        referring_domains: count("referring_domains")?,
    })
}

/// Checks the site's backlinks now and stores the counts.
///
/// # Errors
///
/// The licence is not valid, the domain, the endpoint or the key is missing, the request failed,
/// or the answer is not a count.
pub async fn run_backlinks(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<BacklinkCheck, String> {
    if !licence::unlocked(db, today)
        .await
        .map_err(|_| "the licence could not be read".to_owned())?
    {
        return Err(LOCKED.to_owned());
    }
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    if settings.domain.is_empty() {
        return Err("Enter the site's domain.".to_owned());
    }
    if settings.backlinks_endpoint.is_empty() {
        return Err("Enter the backlink provider's endpoint.".to_owned());
    }
    let key = read_key(db, "backlinks", site_secret)
        .await?
        .ok_or_else(|| "No backlink provider key is saved.".to_owned())?;
    let endpoint = settings.backlinks_endpoint.clone();
    let domain = settings.domain.clone();
    let body = tokio::task::spawn_blocking(move || request(&endpoint, &key, &[("domain", domain)]))
        .await
        .map_err(|e| e.to_string())??;
    let check = parse_backlinks(&body)?;
    raw::execute(
        db,
        "INSERT INTO insights_backlinks (domain, backlinks, referring_domains, checked_at) \
         VALUES (?, ?, ?, ?)",
        &[
            settings.domain.clone().into(),
            check.backlinks.into(),
            check.referring_domains.into(),
            now().into(),
        ],
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(check)
}

/// The scheduled backlink check: runs when the licence is valid and the check is set up.
///
/// # Errors
///
/// The check failed (see [`run_backlinks`]).
pub async fn run_weekly(
    db: &Database,
    site_secret: &str,
    today: NaiveDate,
) -> Result<Option<BacklinkCheck>, String> {
    let settings = load_settings(db)
        .await
        .map_err(|_| "the settings could not be read".to_owned())?;
    let unlocked = licence::unlocked(db, today)
        .await
        .map_err(|_| "the licence could not be read".to_owned())?;
    if !unlocked
        || settings.domain.is_empty()
        || settings.backlinks_endpoint.is_empty()
        || read_key(db, "backlinks", site_secret).await?.is_none()
    {
        return Ok(None);
    }
    run_backlinks(db, site_secret, today).await.map(Some)
}

/// The last two backlink checks of `domain`: backlinks, referring domains and time, newest first.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn backlink_history(
    db: &Database,
    domain: &str,
) -> Result<Vec<(i64, i64, String)>, Error> {
    raw::fetch_all(
        db,
        "SELECT backlinks, referring_domains, checked_at FROM insights_backlinks \
         WHERE domain = ? ORDER BY id DESC LIMIT 2",
        &[domain.into()],
    )
    .await
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// The latest position of each keyword as CSV: `keyword,location,position,url,checked_at`. A
/// keyword not yet checked has no row.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn latest_csv(db: &Database, settings: &Settings) -> Result<String, Error> {
    let mut out = String::from("keyword,location,position,url,checked_at\n");
    for keyword in &settings.keywords {
        let rows: Vec<(String, String, i64, String, String)> = raw::fetch_all(
            db,
            "SELECT keyword, location, position, url, checked_at FROM insights_ranks \
             WHERE keyword = ? AND location = ? ORDER BY id DESC LIMIT 1",
            &[keyword.clone().into(), settings.location.clone().into()],
        )
        .await?;
        for (keyword, location, position, url, checked_at) in rows {
            out.push_str(&format!(
                "{},{},{},{},{}\n",
                csv_cell(&keyword),
                csv_cell(&location),
                position,
                csv_cell(&url),
                csv_cell(&checked_at)
            ));
        }
    }
    Ok(out)
}

/// The action the scheduler runs for the daily rank check.
pub const DAILY: crate::hooks::Action<()> = crate::hooks::Action::new("mc_insights_daily");
/// How often the rank check runs.
pub const DAILY_EVERY: Duration = Duration::from_secs(60 * 60 * 24);

/// The action the scheduler runs for the weekly backlink check.
pub const WEEKLY: crate::hooks::Action<()> = crate::hooks::Action::new("mc_insights_weekly");
/// How often the backlink check runs.
pub const WEEKLY_EVERY: Duration = Duration::from_secs(60 * 60 * 24 * 7);

/// Registers the daily rank check (see [`run_daily`]) and the weekly backlink check (see
/// [`run_weekly`]), with the site secret that opens the keys.
pub fn register(scheduler: &crate::scheduler::Scheduler, site_secret: String) {
    let db = std::sync::Arc::clone(scheduler.database());
    let weekly_db = std::sync::Arc::clone(scheduler.database());
    let weekly_secret = site_secret.clone();
    let alert_hooks = std::sync::Arc::clone(scheduler.hooks());
    scheduler.hooks().add_action(
        WEEKLY,
        crate::hooks::DEFAULT_PRIORITY,
        crate::hooks::Owner::Core,
        move |(): &()| {
            let today = Utc::now().date_naive();
            let outcome = tokio::runtime::Handle::current().block_on(run_weekly(
                &weekly_db,
                &weekly_secret,
                today,
            ));
            match outcome {
                Ok(Some(check)) => log::info!(
                    "The scheduled backlink check counted {} backlinks from {} domains",
                    check.backlinks,
                    check.referring_domains
                ),
                Ok(None) => {}
                Err(e) => log::error!("The scheduled backlink check failed: {e}"),
            }
        },
    );
    scheduler.register(WEEKLY);
    scheduler.hooks().add_action(
        DAILY,
        crate::hooks::DEFAULT_PRIORITY,
        crate::hooks::Owner::Core,
        move |(): &()| {
            let today = Utc::now().date_naive();
            let outcome =
                tokio::runtime::Handle::current().block_on(run_daily(&db, &site_secret, today));
            match outcome {
                Ok(Some(run)) => {
                    log::info!(
                        "The scheduled SEO rank check checked {} keywords, {} ranked, {} drops",
                        run.checked,
                        run.found,
                        run.drops.len()
                    );
                    let sent = tokio::runtime::Handle::current().block_on(send_alerts(
                        &db,
                        &alert_hooks,
                        &site_secret,
                        &run,
                    ));
                    if let Err(e) = sent {
                        log::error!("The SEO rank drop alerts were not sent: {e}");
                    }
                }
                Ok(None) => {}
                Err(e) => log::error!("The scheduled SEO rank check failed: {e}"),
            }
            let trends = tokio::runtime::Handle::current().block_on(run_trends_daily(
                &db,
                &site_secret,
                today,
            ));
            match trends {
                Ok(Some(n)) => log::info!("The scheduled Google Trends check stored {n} series"),
                Ok(None) => {}
                Err(e) => log::error!("The scheduled Google Trends check failed: {e}"),
            }
        },
    );
    scheduler.register(DAILY);
}

/// Schedules [`DAILY`] and [`WEEKLY`], the first runs a period after the first start.
///
/// # Errors
///
/// The scheduler's error, from the database.
pub async fn schedule(
    scheduler: &crate::scheduler::Scheduler,
) -> Result<(), crate::scheduler::Error> {
    let first =
        Utc::now().naive_utc() + chrono::TimeDelta::from_std(DAILY_EVERY).unwrap_or_default();
    scheduler
        .schedule_recurring_from(first, DAILY_EVERY, DAILY)
        .await?;
    let first =
        Utc::now().naive_utc() + chrono::TimeDelta::from_std(WEEKLY_EVERY).unwrap_or_default();
    scheduler
        .schedule_recurring_from(first, WEEKLY_EVERY, WEEKLY)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_read_from_an_http_address() {
        assert_eq!(
            host_of("https://Example.TEST:8443/a?b"),
            Some("example.test".to_owned())
        );
        assert_eq!(host_of("ftp://example.test/"), None);
        assert_eq!(host_of("https:///path"), None);
    }

    #[test]
    fn a_www_domain_is_the_same_site() {
        let urls = vec!["https://www.example.test/".to_owned()];
        assert_eq!(position_of("www.example.test", &urls), Some(1));
    }
}
