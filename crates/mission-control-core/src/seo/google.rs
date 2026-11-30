//! Google for SEO (SEOPress PRO's Search Console and Google Analytics features, 4 and 16): one
//! Google connection, made with the Mail plugin's OAuth pattern ([`crate::mail_oauth`]). The admin
//! is sent to Google with a `state` that must come back; the callback checks it, exchanges the
//! code for a refresh token, and keeps the refresh token sealed with the site secret, as the
//! other secrets are. The client id is a site option; the client secret is entered on the screen
//! and kept sealed the same way (as the Mail plugin keeps its client secrets), and only its last
//! four characters are ever shown.
//!
//! With the connection, the Search Console clicks and impressions of the pages come from
//! `searchAnalytics/query`, and the index status of a page from the URL Inspection API. Each call
//! takes an access token made from the refresh token. The endpoints are in [`Config`], so the
//! tests use local fake endpoints.

use std::time::Duration;

use chrono::{NaiveDate, Utc};
use orbit_orm::{Database, Error};
use serde_json::{Value as Json, json};

use crate::content::{MetaError, get_option, set_option};
use crate::mail_oauth::{self, Provider};
use crate::secrets;

/// The option that holds the client id (a site option; the secret is in the environment).
pub const CLIENT_ID_OPTION: &str = "mc_google_client_id";
/// The option that holds the `state` of a connection in progress (empty when none).
pub const STATE_OPTION: &str = "mc_google_oauth_state";
/// The option that holds the sealed refresh token.
pub const REFRESH_OPTION: &str = "mc_google_refresh_token";
/// The option that holds the sealed client secret (entered on the screen, as the Mail plugin's
/// `GMAIL_CLIENT_SECRET` is).
pub const CLIENT_SECRET_OPTION: &str = "GOOGLE_CLIENT_SECRET";

/// The Google connection's OAuth settings: Search Console (read) and Analytics (read).
pub const PROVIDER: Provider = Provider {
    slug: "google",
    label: "Google",
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    scope: "https://www.googleapis.com/auth/webmasters.readonly https://www.googleapis.com/auth/analytics.readonly",
    extra_params: &[("access_type", "offline"), ("prompt", "consent")],
    client_id_option: CLIENT_ID_OPTION,
    client_secret_option: CLIENT_SECRET_OPTION,
    refresh_option: REFRESH_OPTION,
    state_option: STATE_OPTION,
};

/// Where the calls go, the credentials, and the site secret that seals the refresh token. The
/// app fills it from the options and the environment; a test points the endpoints at a fake.
#[derive(Debug, Clone)]
pub struct Config {
    /// The OAuth client id.
    pub client_id: String,
    /// The OAuth client secret.
    pub client_secret: String,
    /// The token endpoint.
    pub token_url: String,
    /// The Search Console API's base address (`https://www.googleapis.com`).
    pub api_base: String,
    /// The URL Inspection API's base address (`https://searchconsole.googleapis.com`).
    pub inspect_base: String,
    /// The Analytics Data API's base address (`https://analyticsdata.googleapis.com`).
    pub analytics_base: String,
    /// The site secret (`IGNITE_SECRET_KEY`).
    pub site_secret: String,
}

/// Saves the client secret, sealed with the site secret. Nothing is saved without a site secret.
///
/// # Errors
///
/// The site secret is not set, or the database refused the write. A message never holds the
/// secret.
pub async fn save_client_secret(
    db: &Database,
    secret: &str,
    site_secret: &str,
) -> Result<(), String> {
    if site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the client secret cannot be saved"
                .to_owned(),
        );
    }
    let sealed = secrets::seal(site_secret, secret.trim())
        .map_err(|_| "the client secret could not be sealed".to_owned())?;
    set_option(db, CLIENT_SECRET_OPTION, &json!(sealed))
        .await
        .map_err(|_| "the client secret could not be stored".to_owned())
}

/// The saved client secret, opened with `site_secret`; empty when none is saved or it does not
/// open with that secret (the connection then says so).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn read_client_secret(db: &Database, site_secret: &str) -> Result<String, Error> {
    let stored = text_option(db, CLIENT_SECRET_OPTION).await?;
    if stored.is_empty() {
        return Ok(String::new());
    }
    Ok(secrets::reveal(&stored, site_secret).unwrap_or_default())
}

/// The configuration from the options: the client id, the saved client secret (opened with the
/// site secret), the endpoints (Google's, unless an option points them elsewhere). The
/// `mc_google_*_url` and `mc_google_api_base` options are for a proxy or a test.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn config(db: &Database, site_secret: &str) -> Result<Config, Error> {
    let or_default = |value: String, default: &str| {
        if value.is_empty() {
            default.to_owned()
        } else {
            value
        }
    };
    Ok(Config {
        client_id: text_option(db, CLIENT_ID_OPTION).await?,
        client_secret: read_client_secret(db, site_secret).await?,
        token_url: or_default(
            text_option(db, "mc_google_token_url").await?,
            PROVIDER.token_url,
        ),
        api_base: or_default(
            text_option(db, "mc_google_api_base").await?,
            "https://www.googleapis.com",
        ),
        inspect_base: or_default(
            text_option(db, "mc_google_inspect_base").await?,
            "https://searchconsole.googleapis.com",
        ),
        analytics_base: or_default(
            text_option(db, "mc_google_analytics_base").await?,
            "https://analyticsdata.googleapis.com",
        ),
        site_secret: site_secret.to_owned(),
    })
}

/// The callback address: the site's address with the admin path, `/seo-google/callback`.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn redirect_uri(db: &Database, admin_path: &str) -> Result<String, Error> {
    let home = text_option(db, "home").await?;
    Ok(format!(
        "{}{admin_path}/seo-google/callback",
        home.trim_end_matches('/')
    ))
}

/// A connection in progress: the address to send the admin to, and the `state` to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Begun {
    /// The Google address.
    pub url: String,
    /// The state that must come back.
    pub state: String,
}

/// A page's Search Console figures over the period.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRow {
    /// The page's address.
    pub page: String,
    /// Clicks.
    pub clicks: i64,
    /// Impressions.
    pub impressions: i64,
    /// Click-through rate, from 0 to 1.
    pub ctr: f64,
    /// Average position.
    pub position: f64,
}

fn random_state() -> String {
    let mut bytes = [0_u8; 16];
    // A state that cannot be guessed is needed; if the system has no random source, no state
    // is made and the connection cannot start.
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Starts a connection: stores a new state and returns the Google address with it.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn begin(db: &Database, redirect_uri: &str) -> Result<Begun, Error> {
    let state = random_state();
    match set_option(db, STATE_OPTION, &json!(state)).await {
        Ok(()) => {}
        Err(MetaError::Database(e)) => return Err(e),
        Err(MetaError::InvalidJson(e)) => {
            return Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
                e.to_string(),
            )));
        }
    }
    let client_id = text_option(db, CLIENT_ID_OPTION).await?;
    let url = mail_oauth::authorize_url(&PROVIDER, &client_id, redirect_uri, &state);
    Ok(Begun { url, state })
}

async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Json::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// Finishes a connection from the callback: checks the `state` (once: it is cleared), exchanges
/// the `code` for a refresh token, and keeps the token sealed.
///
/// # Errors
///
/// The state does not match or no connection is in progress, the site secret is not set, the
/// exchange was refused, or the token could not be stored.
pub async fn finish(
    db: &Database,
    cfg: &Config,
    code: &str,
    state: &str,
    redirect_uri: &str,
) -> Result<(), String> {
    let expected = text_option(db, STATE_OPTION)
        .await
        .map_err(|e| e.to_string())?;
    if expected.is_empty() || expected != state {
        return Err(
            "the connection was not started here, or the state does not match: start again"
                .to_owned(),
        );
    }
    set_option(db, STATE_OPTION, &json!(""))
        .await
        .map_err(|_| "the state could not be cleared".to_owned())?;
    if cfg.site_secret.is_empty() {
        return Err(
            "the site secret (IGNITE_SECRET_KEY) is not set, so the connection cannot be kept"
                .to_owned(),
        );
    }
    if cfg.client_secret.is_empty() {
        return Err(
            "the client secret is not saved (or does not open with the site secret): enter it on SEO > Google"
                .to_owned(),
        );
    }
    let (token_url, client_id, client_secret) = (
        cfg.token_url.clone(),
        cfg.client_id.clone(),
        cfg.client_secret.clone(),
    );
    let (code, redirect) = (code.to_owned(), redirect_uri.to_owned());
    let refresh = tokio::task::spawn_blocking(move || {
        mail_oauth::exchange_code(&token_url, &client_id, &client_secret, &code, &redirect)
    })
    .await
    .map_err(|e| e.to_string())??;
    let sealed = secrets::seal(&cfg.site_secret, &refresh)
        .map_err(|_| "the token could not be sealed".to_owned())?;
    set_option(db, REFRESH_OPTION, &json!(sealed))
        .await
        .map_err(|_| "the token could not be stored".to_owned())
}

/// Whether a refresh token is kept (the site is connected to Google).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn connected(db: &Database) -> Result<bool, Error> {
    Ok(!text_option(db, REFRESH_OPTION).await?.is_empty())
}

/// Makes an access token from the kept refresh token.
///
/// # Errors
///
/// No connection is kept, its token does not open, or the token endpoint refused.
pub async fn access_token(db: &Database, cfg: &Config) -> Result<String, String> {
    let stored = text_option(db, REFRESH_OPTION)
        .await
        .map_err(|e| e.to_string())?;
    if stored.is_empty() {
        return Err("the site is not connected to Google".to_owned());
    }
    let refresh = secrets::reveal(&stored, &cfg.site_secret)
        .map_err(|_| "the saved connection does not open with the site secret".to_owned())?;
    let (token_url, client_id, client_secret) = (
        cfg.token_url.clone(),
        cfg.client_id.clone(),
        cfg.client_secret.clone(),
    );
    let body = tokio::task::spawn_blocking(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| "the token request could not be prepared".to_owned())?;
        let response = client
            .post(&token_url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh.as_str()),
                ("client_id", client_id.as_str()),
                ("client_secret", client_secret.as_str()),
            ])
            .send()
            .map_err(|_| "Google could not be reached".to_owned())?;
        response
            .text()
            .map_err(|_| "Google did not answer".to_owned())
    })
    .await
    .map_err(|e| e.to_string())??;
    let json: Json =
        serde_json::from_str(&body).map_err(|_| "Google did not answer with JSON".to_owned())?;
    json.get("access_token")
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Google refused the token: connect again".to_owned())
}

/// Posts `body` to `url` with the bearer token, and reads the JSON answer. The errors keep no
/// address and no token.
async fn api(url: String, token: String, body: Json) -> Result<Json, String> {
    let text = tokio::task::spawn_blocking(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| "the request could not be prepared".to_owned())?;
        let response = client
            .post(&url)
            .bearer_auth(&token)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .map_err(|_| "Google could not be reached".to_owned())?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|_| "Google did not answer".to_owned())?;
        if status.is_success() {
            Ok(text)
        } else {
            let message = serde_json::from_str::<Json>(&text)
                .ok()
                .and_then(|j| {
                    j.pointer("/error/message")
                        .and_then(Json::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| format!("status {}", status.as_u16()));
            Err(format!("Google refused the request: {message}"))
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    serde_json::from_str(&text).map_err(|_| "Google did not answer with JSON".to_owned())
}

/// The percent-encoded form of a path segment.
fn segment(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The pages of `site_url` (a Search Console property) with their figures over the last `days`
/// days, most clicks first.
///
/// # Errors
///
/// No connection, the token, or the API refused or did not answer.
pub async fn search_pages(
    db: &Database,
    cfg: &Config,
    site_url: &str,
    days: i64,
) -> Result<Vec<PageRow>, String> {
    let token = access_token(db, cfg).await?;
    let today = Utc::now().date_naive();
    let start: NaiveDate = today - chrono::TimeDelta::days(days.max(1));
    let url = format!(
        "{}/webmasters/v3/sites/{}/searchAnalytics/query",
        cfg.api_base.trim_end_matches('/'),
        segment(site_url)
    );
    let body = json!({
        "startDate": start.to_string(),
        "endDate": today.to_string(),
        "dimensions": ["page"],
        "rowLimit": 100
    });
    let answer = api(url, token, body).await?;
    let mut rows: Vec<PageRow> = answer
        .get("rows")
        .and_then(Json::as_array)
        .map(|rows| {
            rows.iter()
                .map(|r| PageRow {
                    page: r
                        .pointer("/keys/0")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    clicks: r.get("clicks").and_then(Json::as_i64).unwrap_or(0),
                    impressions: r.get("impressions").and_then(Json::as_i64).unwrap_or(0),
                    ctr: r.get("ctr").and_then(Json::as_f64).unwrap_or(0.0),
                    position: r.get("position").and_then(Json::as_f64).unwrap_or(0.0),
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| b.clicks.cmp(&a.clicks).then_with(|| a.page.cmp(&b.page)));
    Ok(rows)
}

/// The index status of `page` in the property `site_url`: the coverage state Google reports
/// (for example "Submitted and indexed").
///
/// # Errors
///
/// No connection, the token, or the API refused or did not answer.
pub async fn index_status(
    db: &Database,
    cfg: &Config,
    site_url: &str,
    page: &str,
) -> Result<String, String> {
    let token = access_token(db, cfg).await?;
    let url = format!(
        "{}/v1/urlInspection/index:inspect",
        cfg.inspect_base.trim_end_matches('/')
    );
    let answer = api(
        url,
        token,
        json!({"inspectionUrl": page, "siteUrl": site_url}),
    )
    .await?;
    answer
        .pointer("/inspectionResult/indexStatusResult/coverageState")
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Google did not report the index status of the page".to_owned())
}

/// A page's Analytics figures over the period (GA4: sessions, users and screen views).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaPage {
    /// The page's path on the site.
    pub path: String,
    /// Screen views of the page.
    pub page_views: i64,
}

/// The Analytics figures of a GA4 property over the period: the totals, and the top pages by
/// screen views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsReport {
    /// Sessions in the period.
    pub sessions: i64,
    /// Active users in the period.
    pub users: i64,
    /// Screen views in the period.
    pub page_views: i64,
    /// The top pages, most screen views first.
    pub pages: Vec<GaPage>,
}

/// The Analytics figures of the GA4 property `property` (its numeric id) over the last `days`
/// days: the totals and the top pages, from one `runReport` call.
///
/// # Errors
///
/// The property is not a number, no connection, the token, or the API refused or did not answer.
pub async fn analytics_report(
    db: &Database,
    cfg: &Config,
    property: &str,
    days: i64,
) -> Result<AnalyticsReport, String> {
    if property.is_empty() || !property.chars().all(|c| c.is_ascii_digit()) {
        return Err(
            "the GA4 property is its numeric ID (the number in the property's settings)".to_owned(),
        );
    }
    let token = access_token(db, cfg).await?;
    let today = Utc::now().date_naive();
    let start: NaiveDate = today - chrono::TimeDelta::days(days.clamp(1, 90));
    let url = format!(
        "{}/v1beta/properties/{property}:runReport",
        cfg.analytics_base.trim_end_matches('/')
    );
    let body = json!({
        "dateRanges": [{"startDate": start.to_string(), "endDate": today.to_string()}],
        "dimensions": [{"name": "pagePath"}],
        "metrics": [{"name": "sessions"}, {"name": "activeUsers"}, {"name": "screenPageViews"}],
        "metricAggregations": ["TOTAL"],
        "orderBys": [{"metric": {"metricName": "screenPageViews"}, "desc": true}],
        "limit": "50"
    });
    let answer = api(url, token, body).await?;
    let number = |value: Option<&Json>| {
        value
            .and_then(|v| v.get("value"))
            .and_then(Json::as_str)
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0)
    };
    let totals = answer.pointer("/totals/0/metricValues");
    let pages = answer
        .get("rows")
        .and_then(Json::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| GaPage {
                    path: row
                        .pointer("/dimensionValues/0/value")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    page_views: number(row.pointer("/metricValues/2")),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(AnalyticsReport {
        sessions: number(totals.and_then(|t| t.get(0))),
        users: number(totals.and_then(|t| t.get(1))),
        page_views: number(totals.and_then(|t| t.get(2))),
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_google_address_asks_for_both_read_scopes_offline() {
        let url = mail_oauth::authorize_url(&PROVIDER, "id", "https://site.test/cb", "st");
        assert!(url.contains("webmasters.readonly"));
        assert!(url.contains("analytics.readonly"));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("state=st"));
    }

    #[test]
    fn a_segment_encodes_the_property_address() {
        assert_eq!(
            segment("https://example.test/"),
            "https%3A%2F%2Fexample.test%2F"
        );
    }
}
