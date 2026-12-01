//! The broken link checker (SEOPress PRO feature 8): a scheduled batch that checks the external
//! links of the published posts a few at a time, and keeps the ones that fail.
//!
//! A run takes the next batch of posts after the saved cursor (by id, oldest first), reads the
//! `http` and `https` addresses in their `href` and `src` attributes, and checks each address
//! once per run. An address that answers 400 or more, or does not answer, is stored for its post
//! in `broken_links`; a post's earlier rows are replaced, so a fixed link leaves the report on
//! the next check. When no post is left after the cursor the cursor returns to the start, and the
//! next run begins a new cycle. The scheduler runs a batch every [`EVERY`] while the setting is
//! on (it is off until a manager turns it on); the screen can run one by hand.
//!
//! The network sits behind [`LinkCheck`], so the batch is tested with a fake checker.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{SubsecRound, Utc};
use orbit_orm::{Database, Error, Model, Value, raw};
use serde_json::{Value as Json, json};
use tokio::runtime::Handle;

use crate::content::{MetaError, Post, get_option, set_option};
use crate::front::NON_PUBLIC_TYPES;
use crate::hooks::{Action, DEFAULT_PRIORITY, Owner};
use crate::scheduler::Scheduler;

/// The action the scheduler runs for a batch.
pub const CHECK: Action<()> = Action::new("mc_scheduled_broken_link_check");

/// The option that holds the settings and the cursor.
pub const OPTION: &str = "mc_seo_broken_links";

/// The batch size when the setting has none.
pub const DEFAULT_BATCH: usize = 20;

/// The most posts one batch reads.
pub const MAX_BATCH: usize = 200;

/// How often the scheduler runs a batch.
pub const EVERY: Duration = Duration::from_secs(60 * 60);

/// Answers the status of an address: `Ok(status)` when the server answered, `Err(reason)` when it
/// did not.
pub trait LinkCheck: Send + Sync {
    /// The status of `url`.
    ///
    /// # Errors
    ///
    /// The reason the address did not answer.
    fn status(&self, url: &str) -> Result<u16, String>;
}

/// The checker over the network: a `HEAD` request, a `GET` when the server refuses `HEAD`, ten
/// seconds at most and five redirects.
pub struct HttpCheck {
    client: reqwest::blocking::Client,
}

impl HttpCheck {
    /// A checker with the timeouts above.
    pub fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(5))
            .user_agent("Mission Control link checker")
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self { client }
    }
}

impl Default for HttpCheck {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkCheck for HttpCheck {
    fn status(&self, url: &str) -> Result<u16, String> {
        let head = self.client.head(url).send().map_err(|e| e.to_string())?;
        if head.status().as_u16() == 405 || head.status().as_u16() == 501 {
            let get = self.client.get(url).send().map_err(|e| e.to_string())?;
            return Ok(get.status().as_u16());
        }
        Ok(head.status().as_u16())
    }
}

/// The settings: whether the scheduler checks, the batch size, and the last post checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether the scheduled batches run.
    pub enabled: bool,
    /// The posts one batch reads.
    pub batch: usize,
    /// The id of the last post a batch read (0 at the start of a cycle).
    pub cursor: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            batch: DEFAULT_BATCH,
            cursor: 0,
        }
    }
}

impl Settings {
    /// Reads the settings; the defaults when unset.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(value)) => Ok(Self {
                enabled: value
                    .get("enabled")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                batch: value
                    .get("batch")
                    .and_then(Json::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(DEFAULT_BATCH)
                    .clamp(1, MAX_BATCH),
                cursor: value.get("cursor").and_then(Json::as_i64).unwrap_or(0),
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
        let value = json!({"enabled": self.enabled, "batch": self.batch, "cursor": self.cursor});
        match set_option(db, OPTION, &value).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

/// What a batch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Batch {
    /// Posts the batch read.
    pub posts_checked: usize,
    /// Addresses checked (each once per batch).
    pub links_checked: usize,
    /// Broken links stored.
    pub broken: usize,
    /// Whether no post was left, so the cycle has started again (the batch read none).
    pub finished: bool,
}

/// A stored broken link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    /// The post that holds the link.
    pub post_id: i64,
    /// The address as checked.
    pub url: String,
    /// The HTTP status, or 0 when there was no answer.
    pub status: u16,
    /// The reason.
    pub message: String,
}

/// The `http` and `https` addresses of the `href` and `src` attributes of `html`, once each, in
/// the order they appear.
pub fn urls_of(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    for attr in ["href=\"", "src=\""] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(attr) {
            let start = from + found + attr.len();
            let end = html[start..].find('"').map_or(html.len(), |e| start + e);
            let url = html[start..end].trim();
            let lower_url = url.to_ascii_lowercase();
            if (lower_url.starts_with("http://") || lower_url.starts_with("https://"))
                && !out.iter().any(|u| u == url)
            {
                out.push(url.to_owned());
            }
            from = end.max(start);
        }
    }
    out
}

/// Runs one batch with `checker`, reading `size` posts after the saved cursor.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn run_batch(
    db: &Database,
    checker: &dyn LinkCheck,
    size: usize,
) -> Result<Batch, Error> {
    let mut settings = Settings::load(db).await?;
    let size = size.clamp(1, MAX_BATCH);
    let placeholders = vec!["?"; NON_PUBLIC_TYPES.len()].join(", ");
    let mut params: Vec<Value> = vec![settings.cursor.into()];
    params.extend(NON_PUBLIC_TYPES.iter().map(|t| Value::from(*t)));
    params.push(i64::try_from(size).unwrap_or(i64::MAX).into());
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!(
            "SELECT id FROM posts WHERE status = 'publish' AND (password IS NULL OR password = '') \
             AND id > ? AND post_type NOT IN ({placeholders}) ORDER BY id LIMIT ?"
        ),
        &params,
    )
    .await?;
    let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
    let mut batch = Batch {
        posts_checked: 0,
        links_checked: 0,
        broken: 0,
        finished: false,
    };
    if ids.is_empty() {
        settings.cursor = 0;
        settings.save(db).await?;
        batch.finished = true;
        return Ok(batch);
    }
    let posts = Post::query()
        .where_in(Post::PRIMARY_KEY, ids.clone())
        .get(db)
        .await?;
    let mut answers: HashMap<String, Result<u16, String>> = HashMap::new();
    for post in &posts {
        batch.posts_checked += 1;
        raw::execute(
            db,
            "DELETE FROM broken_links WHERE post_id = ?",
            &[post.id.into()],
        )
        .await?;
        for url in urls_of(&post.content) {
            let answer = answers
                .entry(url.clone())
                .or_insert_with(|| checker.status(&url));
            batch.links_checked += 1;
            let (status, message) = match answer {
                Ok(code) if *code < 400 => continue,
                Ok(code) => (*code, format!("answered {code}")),
                Err(reason) => (0, reason.clone()),
            };
            raw::execute(
                db,
                "INSERT INTO broken_links (post_id, url, status, message, checked_at) \
                 VALUES (?, ?, ?, ?, ?)",
                &[
                    post.id.into(),
                    url.as_str().into(),
                    i64::from(status).into(),
                    message.chars().take(255).collect::<String>().into(),
                    Utc::now()
                        .naive_utc()
                        .trunc_subsecs(0)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                        .into(),
                ],
            )
            .await?;
            batch.broken += 1;
        }
    }
    settings.cursor = ids.last().copied().unwrap_or(settings.cursor);
    settings.save(db).await?;
    Ok(batch)
}

/// The stored broken links, by post and then address.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn list(db: &Database) -> Result<Vec<Broken>, Error> {
    let rows: Vec<(i64, String, i64, String)> = raw::fetch_all(
        db,
        "SELECT post_id, url, status, message FROM broken_links ORDER BY post_id, url",
        &[],
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|(post_id, url, status, message)| Broken {
            post_id,
            url,
            status: u16::try_from(status).unwrap_or(0),
            message,
        })
        .collect())
}

/// The option that holds the last background run's progress.
pub const RUN: &str = "mc_seo_broken_links_run";

/// The progress of a background run: whether it is still going, and what it has checked so far.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Progress {
    /// Whether the run is still going.
    pub running: bool,
    /// Posts read so far.
    pub posts: usize,
    /// Addresses checked so far.
    pub links: usize,
    /// Broken links found so far.
    pub broken: usize,
}

/// The last background run's progress, `None` when no run was ever started.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn progress(db: &Database) -> Result<Option<Progress>, Error> {
    match get_option(db, RUN).await {
        Ok(Some(value)) => Ok(serde_json::from_value(value).ok()),
        Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e),
    }
}

async fn save_progress(db: &Database, progress: &Progress) -> Result<(), Error> {
    match set_option(db, RUN, &json!(progress)).await {
        Ok(()) => Ok(()),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(e)) => Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
            e.to_string(),
        ))),
    }
}

/// Starts a full check in the background, from the first post to the last, in batches of `size`:
/// the screen does not wait for the addresses (each waits up to ten seconds). Returns `false` and
/// starts nothing when a run is still going. The progress is saved after each batch.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn start_background(
    db: Arc<Database>,
    checker: Arc<dyn LinkCheck>,
    size: usize,
) -> Result<bool, Error> {
    if progress(&db).await?.is_some_and(|p| p.running) {
        return Ok(false);
    }
    let mut settings = Settings::load(&db).await?;
    settings.cursor = 0;
    settings.save(&db).await?;
    let mut sofar = Progress {
        running: true,
        posts: 0,
        links: 0,
        broken: 0,
    };
    save_progress(&db, &sofar).await?;
    // The checks block their thread, so the run gets a thread of its own.
    tokio::task::spawn_blocking(move || {
        let handle = Handle::current();
        loop {
            match handle.block_on(run_batch(&db, checker.as_ref(), size)) {
                Ok(batch) => {
                    sofar.posts += batch.posts_checked;
                    sofar.links += batch.links_checked;
                    sofar.broken += batch.broken;
                    if batch.finished {
                        break;
                    }
                    let _ = handle.block_on(save_progress(&db, &sofar));
                }
                Err(e) => {
                    log::error!("the broken link run stopped: {e}");
                    break;
                }
            }
        }
        sofar.running = false;
        let _ = handle.block_on(save_progress(&db, &sofar));
    });
    Ok(true)
}

/// Registers the scheduled batch: while the setting is on, it runs [`run_batch`] with the network
/// checker, on the scheduler's blocking thread.
pub fn register(scheduler: &Scheduler) {
    let db = Arc::clone(scheduler.database());
    scheduler
        .hooks()
        .add_action(
            CHECK,
            DEFAULT_PRIORITY,
            Owner::Core,
            move |(): &()| match Handle::current().block_on(scheduled(&db)) {
                Ok(None) => {}
                Ok(Some(b)) => log::info!(
                    "Broken link check: {} posts, {} links, {} broken",
                    b.posts_checked,
                    b.links_checked,
                    b.broken
                ),
                Err(e) => log::error!("could not run the broken link check: {e}"),
            },
        );
    scheduler.register(CHECK);
}

async fn scheduled(db: &Database) -> Result<Option<Batch>, Error> {
    let settings = Settings::load(db).await?;
    if !settings.enabled {
        return Ok(None);
    }
    run_batch(db, &HttpCheck::new(), settings.batch)
        .await
        .map(Some)
}

/// Schedules [`CHECK`] every [`EVERY`], the first run an interval after the first start; the app
/// calls it at each start, which keeps one event.
///
/// # Errors
///
/// The scheduler's error, from the database.
pub async fn schedule(scheduler: &Scheduler) -> Result<(), crate::scheduler::Error> {
    // The first batch waits one interval, as the auto-draft cleanup does: a start does not write
    // to the scheduler's table while the app is still starting.
    let first = Utc::now().naive_utc() + chrono::TimeDelta::from_std(EVERY).unwrap_or_default();
    scheduler.schedule_recurring_from(first, EVERY, CHECK).await
}

/// Runs one batch now with the network checker (the screen's button). The checks block the
/// calling thread for up to ten seconds each, so the screen runs it for a small batch only.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn run_now(db: &Database, batch: usize) -> Result<Batch, Error> {
    run_batch(db, &HttpCheck::new(), batch).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_the_http_addresses_of_href_and_src_once_each() {
        let html = "<a href=\"https://a.test/x\">a</a><img src=\"http://b.test/i.png\">\
                    <a href=\"/relative\">r</a><a href=\"mailto:x@y\">m</a>\
                    <a href=\"https://a.test/x\">again</a>";
        assert_eq!(
            urls_of(html),
            vec!["https://a.test/x", "http://b.test/i.png"]
        );
    }
}
