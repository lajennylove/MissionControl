//! The site audit (SEOPress PRO feature 2): a scan of the published posts that checks each page
//! for the SEO problems a site owner fixes first, and keeps the scan's history.
//!
//! A scan reads every public post and runs [`check`] on it: the SEO title and the meta
//! description are present and not too long, the page has an image with an alt attribute for
//! each image, one first-level heading at most, a text of at least [`MIN_WORDS`] words, and a
//! title that no other page uses. The score is the share of pages with no issue. A scan is
//! stored in `site_audit_scans` with one row per problem in `site_audit_issues`, so the history
//! stays after the site changes.
//!
//! What the scan does not do: it does not fetch the pages (that is the link checker's and
//! PageSpeed's work), and it does not read Search Console.

use std::collections::HashMap;

use chrono::Utc;
use orbit_orm::{Database, Error, Model, Value, raw};

use crate::content::{MetaError, Post, get_option, get_post_meta, set_option};
use crate::front::NON_PUBLIC_TYPES;
use crate::seo::meta;

/// The most published posts a scan reads (a bound for big sites).
pub const MAX_PAGES: i64 = 5_000;

/// A scan as the history lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    /// The scan's id.
    pub id: i64,
    /// When it started, `YYYY-MM-DD HH:MM:SS` in UTC.
    pub started_at: String,
    /// The pages checked.
    pub pages: i64,
    /// The problems found.
    pub issues: i64,
    /// The share of pages with no problem, out of 100.
    pub score: i64,
}

/// A problem a scan found, with its page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The page's post id.
    pub post_id: i64,
    /// The page's title (empty when the post is gone).
    pub title: String,
    /// The kind of problem (see [`Issue::kind`]).
    pub kind: String,
    /// The problem, as a sentence.
    pub message: String,
}

pub(crate) async fn meta_text(db: &Database, post_id: i64, key: &str) -> Result<String, Error> {
    match get_post_meta(db, post_id, key).await {
        Ok(value) => Ok(value
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()),
        Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// The title a page is known by: its SEO title, else its title.
pub(crate) fn effective_title(page: &Page) -> String {
    if page.seo_title.trim().is_empty() {
        page.title.trim().to_lowercase()
    } else {
        page.seo_title.trim().to_lowercase()
    }
}

/// The option that holds the running scan's state (null when none runs).
const RUN: &str = "mc_seo_site_audit_run";

/// The pages one scheduled step checks.
pub const STEP_PAGES: usize = 100;

/// A running scan's state, kept between steps.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Run {
    scan_id: i64,
    cursor: i64,
    pages: i64,
    bad: i64,
    issues: i64,
    duplicates: Vec<String>,
}

/// The progress of the running scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// The scan's id.
    pub scan_id: i64,
    /// The pages checked so far.
    pub pages: i64,
}

/// What a step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// No scan runs.
    Idle,
    /// The scan has more pages: the pages checked so far.
    Running { scan_id: i64, pages: i64 },
    /// The scan finished.
    Done { scan_id: i64 },
}

async fn load_run(db: &Database) -> Result<Option<Run>, Error> {
    match get_option(db, RUN).await {
        Ok(Some(value)) => Ok(serde_json::from_value(value).ok()),
        Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e),
    }
}

async fn save_run(db: &Database, run: Option<&Run>) -> Result<(), Error> {
    let value = match run {
        Some(run) => serde_json::to_value(run).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    };
    match set_option(db, RUN, &value).await {
        Ok(()) => Ok(()),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(e)) => Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
            e.to_string(),
        ))),
    }
}

/// The running scan's progress, `None` when no scan runs.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn running(db: &Database) -> Result<Option<Progress>, Error> {
    Ok(load_run(db).await?.map(|run| Progress {
        scan_id: run.scan_id,
        pages: run.pages,
    }))
}

/// The lowercase titles that more than one published page has (the SEO title when a post sets
/// one, else the title).
async fn duplicate_titles(db: &Database) -> Result<Vec<String>, Error> {
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!(
            "SELECT id FROM posts WHERE {PUBLIC_POSTS} AND post_type NOT IN ({})",
            non_public_placeholders()
        ),
        &NON_PUBLIC_TYPES
            .iter()
            .map(|t| Value::from(*t))
            .collect::<Vec<_>>(),
    )
    .await?;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (id,) in ids {
        let Some(post) = Post::query()
            .where_in(Post::PRIMARY_KEY, vec![id])
            .get(db)
            .await?
            .into_iter()
            .next()
        else {
            continue;
        };
        let seo_title = meta_text(db, post.id, meta::TITLE).await?;
        let title = if seo_title.trim().is_empty() {
            post.title.trim().to_lowercase()
        } else {
            seo_title.trim().to_lowercase()
        };
        if !title.is_empty() {
            *counts.entry(title).or_default() += 1;
        }
    }
    Ok(counts
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(title, _)| title)
        .collect())
}

fn non_public_placeholders() -> String {
    vec!["?"; NON_PUBLIC_TYPES.len()].join(", ")
}

const PUBLIC_POSTS: &str = "status = 'publish' AND (password IS NULL OR password = '')";

/// Starts a scan: a row marked `running`, and the state the steps need. Returns the scan's id; a
/// scan that already runs is kept, and its id returned.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn start(db: &Database) -> Result<i64, Error> {
    if let Some(run) = load_run(db).await? {
        return Ok(run.scan_id);
    }
    let duplicates = duplicate_titles(db).await?;
    let started = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    raw::execute(
        db,
        "INSERT INTO site_audit_scans (started_at, pages, issues, score, status) \
         VALUES (?, 0, 0, 100, 'running')",
        &[started.into()],
    )
    .await?;
    let scan_id: i64 = raw::fetch_scalar(db, "SELECT MAX(id) FROM site_audit_scans", &[]).await?;
    save_run(
        db,
        Some(&Run {
            scan_id,
            cursor: 0,
            pages: 0,
            bad: 0,
            issues: 0,
            duplicates,
        }),
    )
    .await?;
    Ok(scan_id)
}

/// Runs one step of the scan: checks the next `size` published posts (at most [`MAX_PAGES`] in
/// all) and stores their problems. A step that gets fewer posts than it asked for finishes the
/// scan.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn step(db: &Database, size: usize) -> Result<Step, Error> {
    let Some(mut run) = load_run(db).await? else {
        return Ok(Step::Idle);
    };
    let size = size.clamp(1, 500);
    let left = (MAX_PAGES - run.pages).max(0);
    let take = i64::try_from(size).unwrap_or(500).min(left);
    let mut params: Vec<Value> = NON_PUBLIC_TYPES.iter().map(|t| Value::from(*t)).collect();
    params.insert(0, run.cursor.into());
    params.push(take.into());
    let ids: Vec<(i64,)> = if take == 0 {
        Vec::new()
    } else {
        raw::fetch_all(
            db,
            &format!(
                "SELECT id FROM posts WHERE {PUBLIC_POSTS} AND id > ? AND post_type NOT IN ({}) \
                 ORDER BY id LIMIT ?",
                non_public_placeholders()
            ),
            &params,
        )
        .await?
    };
    let fetched = ids.len();
    for (id,) in ids {
        let Some(post) = Post::query()
            .where_in(Post::PRIMARY_KEY, vec![id])
            .get(db)
            .await?
            .into_iter()
            .next()
        else {
            continue;
        };
        let page = Page {
            title: post.title.clone(),
            seo_title: meta_text(db, post.id, meta::TITLE).await?,
            description: meta_text(db, post.id, meta::DESCRIPTION).await?,
            content: post.content.clone(),
        };
        let title = effective_title(&page);
        let duplicate = !title.is_empty() && run.duplicates.contains(&title);
        let issues = check(&page, duplicate);
        run.pages += 1;
        if !issues.is_empty() {
            run.bad += 1;
        }
        for issue in issues {
            run.issues += 1;
            raw::execute(
                db,
                "INSERT INTO site_audit_issues (scan_id, post_id, kind, message) VALUES (?, ?, ?, ?)",
                &[
                    run.scan_id.into(),
                    post.id.into(),
                    issue.kind.into(),
                    issue.message.into(),
                ],
            )
            .await?;
        }
        run.cursor = post.id;
    }
    if fetched < size || run.pages >= MAX_PAGES {
        let score = if run.pages == 0 {
            100
        } else {
            (run.pages - run.bad) * 100 / run.pages
        };
        raw::execute(
            db,
            "UPDATE site_audit_scans SET status = 'done', pages = ?, issues = ?, score = ? WHERE id = ?",
            &[run.pages.into(), run.issues.into(), score.into(), run.scan_id.into()],
        )
        .await?;
        save_run(db, None).await?;
        return Ok(Step::Done {
            scan_id: run.scan_id,
        });
    }
    raw::execute(
        db,
        "UPDATE site_audit_scans SET pages = ?, issues = ? WHERE id = ?",
        &[run.pages.into(), run.issues.into(), run.scan_id.into()],
    )
    .await?;
    save_run(db, Some(&run)).await?;
    Ok(Step::Running {
        scan_id: run.scan_id,
        pages: run.pages,
    })
}

/// Scans the published public posts now, in one go, and returns the scan's id.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn scan(db: &Database) -> Result<i64, Error> {
    let id = start(db).await?;
    loop {
        match step(db, 500).await? {
            Step::Done { scan_id } => return Ok(scan_id),
            Step::Running { .. } => {}
            Step::Idle => return Ok(id),
        }
    }
}

/// Fills in the alt attribute of each image of post `post_id` that has none, from its file name
/// (`hero-image_2026.jpg` gives `hero image 2026`). Returns how many images were changed; the
/// post's content is saved only when one was.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn fix_alt(db: &Database, post_id: i64) -> Result<usize, Error> {
    let Some(post) = Post::query()
        .where_in(Post::PRIMARY_KEY, vec![post_id])
        .get(db)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(0);
    };
    let (content, count) = fill_alts(&post.content);
    if count > 0 {
        raw::execute(
            db,
            "UPDATE posts SET content = ? WHERE id = ?",
            &[content.into(), post_id.into()],
        )
        .await?;
    }
    Ok(count)
}

/// `html` with an alt attribute added to each `img` that has none, taken from its file name, and
/// the number added. An image whose name gives no words is left as it is.
pub fn fill_alts(html: &str) -> (String, usize) {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 32);
    let mut count = 0;
    let mut last = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find("<img") {
        let start = from + found;
        let end = lower[start..]
            .find('>')
            .map_or(html.len(), |e| start + e + 1);
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        from = end;
        if tag_lower.contains(" alt=") || tag_lower.contains("\talt=") {
            continue;
        }
        let Some(alt) = file_name_words(tag) else {
            continue;
        };
        let insert_at = if tag.ends_with("/>") {
            end - 2
        } else {
            end - 1
        };
        out.push_str(&html[last..insert_at]);
        out.push_str(&format!(" alt=\"{}\"", crate::text::escape_html(&alt)));
        last = insert_at;
        count += 1;
    }
    out.push_str(&html[last..]);
    (out, count)
}

/// The words of an image tag's file name (its `src` without the query, the folder and the
/// extension, with dashes and underscores as spaces), or `None` when there are none.
fn file_name_words(tag: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find("src=\"")? + 5;
    let rest = &tag[at..];
    let src = &rest[..rest.find('"')?];
    let path = src.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    let words: Vec<&str> = stem
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The findings as CSV, with a header row: post id, title, kind and message.
pub fn csv(findings: &[Finding]) -> String {
    fn cell(value: &str) -> String {
        if value.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_owned()
        }
    }
    let mut out = String::from("post_id,title,kind,message\n");
    for f in findings {
        out.push_str(&format!(
            "{},{},{},{}\n",
            f.post_id,
            cell(&f.title),
            cell(&f.kind),
            cell(&f.message)
        ));
    }
    out
}

/// The action the scheduler runs for one step of the running scan.
pub const STEP: crate::hooks::Action<()> = crate::hooks::Action::new("mc_site_audit_step");

/// How often a step runs while a scan runs.
pub const STEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Registers the scheduled step: while a scan runs, each run checks [`STEP_PAGES`] pages.
pub fn register(scheduler: &crate::scheduler::Scheduler) {
    let db = std::sync::Arc::clone(scheduler.database());
    let hooks = std::sync::Arc::clone(scheduler.hooks());
    scheduler.hooks().add_action(
        STEP,
        crate::hooks::DEFAULT_PRIORITY,
        crate::hooks::Owner::Core,
        move |(): &()| match tokio::runtime::Handle::current().block_on(step(&db, STEP_PAGES)) {
            Ok(Step::Done { scan_id }) => {
                log::info!("The site audit {scan_id} finished");
                // SEO alerts, reading (c): the new problems of the finished scan are mailed.
                let mailed = tokio::runtime::Handle::current()
                    .block_on(super::alerts::send_scan_alert(&db, &hooks, scan_id));
                if let Err(e) = mailed {
                    log::error!("The site audit alert could not be sent: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => log::error!("could not run the site audit step: {e}"),
        },
    );
    scheduler.register(STEP);
}

/// Schedules [`STEP`] every [`STEP_EVERY`], the first run a minute after the first start (as the
/// link check does, so a start does not write to the scheduler's table at once).
///
/// # Errors
///
/// The scheduler's error, from the database.
pub async fn schedule(
    scheduler: &crate::scheduler::Scheduler,
) -> Result<(), crate::scheduler::Error> {
    let first =
        Utc::now().naive_utc() + chrono::TimeDelta::from_std(STEP_EVERY).unwrap_or_default();
    scheduler
        .schedule_recurring_from(first, STEP_EVERY, STEP)
        .await
}

/// The latest `limit` scans, newest first.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn history(db: &Database, limit: i64) -> Result<Vec<Scan>, Error> {
    let rows: Vec<(i64, String, i64, i64, i64)> = raw::fetch_all(
        db,
        "SELECT id, started_at, pages, issues, score FROM site_audit_scans ORDER BY id DESC LIMIT ?",
        &[limit.into()],
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, started_at, pages, issues, score)| Scan {
            id,
            started_at,
            pages,
            issues,
            score,
        })
        .collect())
}

/// The problems of scan `id`, in the order they were found, at most 500.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn findings(db: &Database, id: i64) -> Result<Vec<Finding>, Error> {
    let rows: Vec<(i64, Option<String>, String, String)> = raw::fetch_all(
        db,
        "SELECT i.post_id, p.title, i.kind, i.message FROM site_audit_issues i \
         LEFT JOIN posts p ON p.id = i.post_id WHERE i.scan_id = ? ORDER BY i.id LIMIT 500",
        &[id.into()],
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|(post_id, title, kind, message)| Finding {
            post_id,
            title: title.unwrap_or_default(),
            kind,
            message,
        })
        .collect())
}

/// SEO alerts, reading (b): the problems scan `id` found that the scan before it did not (a
/// problem is the same when it is on the same post with the same kind). `None` when there is no
/// earlier scan to compare with. Each scan's problems are read up to [`findings`]'s limit.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn new_since_previous(db: &Database, id: i64) -> Result<Option<Vec<Finding>>, Error> {
    let previous: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT id FROM site_audit_scans WHERE id < ? ORDER BY id DESC LIMIT 1",
        &[id.into()],
    )
    .await?;
    let Some((previous,)) = previous.into_iter().next() else {
        return Ok(None);
    };
    let before: std::collections::HashSet<(i64, String)> = findings(db, previous)
        .await?
        .into_iter()
        .map(|f| (f.post_id, f.kind))
        .collect();
    let now = findings(db, id).await?;
    Ok(Some(
        now.into_iter()
            .filter(|f| !before.contains(&(f.post_id, f.kind.clone())))
            .collect(),
    ))
}

/// The longest SEO title, in characters, before a page is flagged.
pub const MAX_TITLE: usize = 60;
/// The longest meta description, in characters, before a page is flagged.
pub const MAX_DESCRIPTION: usize = 160;
/// The fewest words of text a page should have.
pub const MIN_WORDS: usize = 300;

/// One problem found on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// The kind of problem, a stable slug (`title_missing`, `title_long`, `description_missing`,
    /// `description_long`, `image_alt_missing`, `heading_multiple`, `content_thin`,
    /// `title_duplicate`).
    pub kind: &'static str,
    /// The problem, as a sentence for the screen.
    pub message: String,
}

/// The parts of a page the checks read.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// The post's title.
    pub title: String,
    /// The SEO title, when the post sets one (else the title is checked).
    pub seo_title: String,
    /// The meta description, when the post sets one.
    pub description: String,
    /// The post's content (HTML).
    pub content: String,
}

/// The problems of `page`. `duplicate_title` is whether another page has the same title.
pub fn check(page: &Page, duplicate_title: bool) -> Vec<Issue> {
    let mut out = Vec::new();
    let title = if page.seo_title.trim().is_empty() {
        page.title.trim()
    } else {
        page.seo_title.trim()
    };
    if title.is_empty() {
        out.push(Issue {
            kind: "title_missing",
            message: "The page has no title.".to_owned(),
        });
    } else if title.chars().count() > MAX_TITLE {
        out.push(Issue {
            kind: "title_long",
            message: format!("The title is longer than {MAX_TITLE} characters."),
        });
    }
    let description = page.description.trim();
    if description.is_empty() {
        out.push(Issue {
            kind: "description_missing",
            message: "The page has no meta description.".to_owned(),
        });
    } else if description.chars().count() > MAX_DESCRIPTION {
        out.push(Issue {
            kind: "description_long",
            message: format!("The meta description is longer than {MAX_DESCRIPTION} characters."),
        });
    }
    let missing_alt = images_without_alt(&page.content);
    if missing_alt > 0 {
        out.push(Issue {
            kind: "image_alt_missing",
            message: format!("{missing_alt} image(s) have no alt attribute."),
        });
    }
    let headings = page.content.to_ascii_lowercase().matches("<h1").count();
    if headings > 1 {
        out.push(Issue {
            kind: "heading_multiple",
            message: format!("The page has {headings} first-level headings; use one."),
        });
    }
    let words = text_words(&page.content);
    if words < MIN_WORDS {
        out.push(Issue {
            kind: "content_thin",
            message: format!("The text has {words} words; aim for at least {MIN_WORDS}."),
        });
    }
    if duplicate_title {
        out.push(Issue {
            kind: "title_duplicate",
            message: "Another page has the same title.".to_owned(),
        });
    }
    out
}

/// The `<img>` tags of `html` that have no `alt` attribute (an empty `alt=""` counts as set).
pub fn images_without_alt(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let mut count = 0;
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("<img") {
        let after = &rest[at..];
        let end = after.find('>').map_or(after.len(), |e| e + 1);
        if !after[..end].contains(" alt=") && !after[..end].contains("\talt=") {
            count += 1;
        }
        rest = &after[end.min(after.len())..];
    }
    count
}

/// The words of the text of `html`: the tags are dropped, and `script` and `style` elements with
/// them (their text is not what a reader sees).
pub fn text_words(html: &str) -> usize {
    let mut cleaned = html.to_owned();
    for (open, close) in [("<script", "</script>"), ("<style", "</style>")] {
        loop {
            let lower = cleaned.to_ascii_lowercase();
            let Some(start) = lower.find(open) else { break };
            let end = lower[start..]
                .find(close)
                .map_or(cleaned.len(), |e| start + e + close.len());
            cleaned.replace_range(start..end, " ");
        }
    }
    let mut text = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for c in cleaned.chars() {
        match c {
            '<' => {
                in_tag = true;
                text.push(' ');
            }
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(title: &str, description: &str, content: &str) -> Page {
        Page {
            title: title.to_owned(),
            description: description.to_owned(),
            content: content.to_owned(),
            ..Page::default()
        }
    }

    fn long_text(words: usize) -> String {
        "word ".repeat(words)
    }

    fn kinds(issues: &[Issue]) -> Vec<&'static str> {
        issues.iter().map(|i| i.kind).collect()
    }

    #[test]
    fn a_complete_page_has_no_issue() {
        let body = format!(
            "<h1>Title</h1><p>{}</p><img src=\"a.jpg\" alt=\"A cat\">",
            long_text(MIN_WORDS)
        );
        assert!(check(&page("Title", "A description.", &body), false).is_empty());
    }

    #[test]
    fn titles_and_descriptions_are_missing_or_too_long() {
        let body = long_text(MIN_WORDS);
        assert_eq!(
            kinds(&check(&page("", "", &body), false)),
            vec!["title_missing", "description_missing"]
        );
        let long_title = "t".repeat(MAX_TITLE + 1);
        let long_desc = "d".repeat(MAX_DESCRIPTION + 1);
        assert_eq!(
            kinds(&check(&page(&long_title, &long_desc, &body), false)),
            vec!["title_long", "description_long"]
        );
    }

    #[test]
    fn the_seo_title_is_checked_when_the_post_sets_one() {
        let mut p = page("A long post title", "d", &long_text(MIN_WORDS));
        p.seo_title = "t".repeat(MAX_TITLE + 1);
        assert_eq!(kinds(&check(&p, false)), vec!["title_long"]);
    }

    #[test]
    fn images_need_an_alt_attribute_but_an_empty_one_is_set() {
        assert_eq!(
            images_without_alt("<img src=\"a\"><img src=\"b\" alt=\"\">"),
            1
        );
        assert_eq!(images_without_alt("<IMG SRC=\"a\" ALT=\"x\">"), 0);
    }

    #[test]
    fn two_first_level_headings_are_one_issue_and_thin_text_is_another() {
        let body = "<h1>One</h1><h1>Two</h1><p>short</p>";
        assert_eq!(
            kinds(&check(&page("T", "d", body), false)),
            vec!["heading_multiple", "content_thin"]
        );
    }

    #[test]
    fn scripts_and_styles_are_not_counted_as_words() {
        let html = format!(
            "<style>p {{ color: red }}</style><script>var x = 1 2 3;</script><p>{}</p>",
            long_text(10)
        );
        assert_eq!(text_words(&html), 10);
    }

    #[test]
    fn a_duplicate_title_is_reported() {
        let body = long_text(MIN_WORDS);
        assert_eq!(
            kinds(&check(&page("Same", "d", &body), true)),
            vec!["title_duplicate"]
        );
    }

    #[test]
    fn a_missing_alt_is_filled_from_the_file_name_and_an_existing_one_is_kept() {
        let (html, count) = fill_alts(
            "<img src=\"/up/hero-image_2026.jpg?v=1\"><img src=\"b.png\" alt=\"Kept\"><img src=\"c.png\" alt=\"\">",
        );
        assert_eq!(count, 1);
        assert!(
            html.contains("<img src=\"/up/hero-image_2026.jpg?v=1\" alt=\"hero image 2026\">"),
            "{html}"
        );
        assert!(html.contains("alt=\"Kept\""), "{html}");
        assert!(html.contains("alt=\"\">"), "{html}");
    }

    #[test]
    fn the_csv_quotes_cells_that_need_it() {
        let rows = vec![Finding {
            post_id: 7,
            title: "A, \"quoted\" title".to_owned(),
            kind: "content_thin".to_owned(),
            message: "Short.".to_owned(),
        }];
        assert_eq!(
            csv(&rows),
            "post_id,title,kind,message\n7,\"A, \"\"quoted\"\" title\",content_thin,Short.\n"
        );
    }
}
