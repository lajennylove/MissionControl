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
use orbit_orm::{Database, Error, Model, raw};

use crate::content::{MetaError, Post, get_post_meta};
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

async fn meta_text(db: &Database, post_id: i64, key: &str) -> Result<String, Error> {
    match get_post_meta(db, post_id, key).await {
        Ok(value) => Ok(value
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()),
        Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// The title a page is known by: its SEO title, else its title.
fn effective_title(page: &Page) -> String {
    if page.seo_title.trim().is_empty() {
        page.title.trim().to_lowercase()
    } else {
        page.seo_title.trim().to_lowercase()
    }
}

/// Scans the published public posts, the oldest first and at most [`MAX_PAGES`], and stores the
/// scan with its problems. Returns the scan's id.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn scan(db: &Database) -> Result<i64, Error> {
    let placeholders = vec!["?"; NON_PUBLIC_TYPES.len()].join(", ");
    let mut params: Vec<orbit_orm::Value> = NON_PUBLIC_TYPES.iter().map(|t| (*t).into()).collect();
    params.push(MAX_PAGES.into());
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!(
            "SELECT id FROM posts WHERE status = 'publish' AND (password IS NULL OR password = '') \
             AND post_type NOT IN ({placeholders}) ORDER BY id LIMIT ?"
        ),
        &params,
    )
    .await?;
    let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
    let mut pages = Vec::new();
    for chunk in ids.chunks(500) {
        for post in Post::query()
            .where_in(Post::PRIMARY_KEY, chunk.to_vec())
            .get(db)
            .await?
        {
            let seo_title = meta_text(db, post.id, meta::TITLE).await?;
            let description = meta_text(db, post.id, meta::DESCRIPTION).await?;
            pages.push((
                post.id,
                Page {
                    title: post.title.clone(),
                    seo_title,
                    description,
                    content: post.content.clone(),
                },
            ));
        }
    }
    let mut titles: HashMap<String, usize> = HashMap::new();
    for (_, page) in &pages {
        *titles.entry(effective_title(page)).or_default() += 1;
    }
    let mut findings = Vec::new();
    let mut pages_with_issues = 0_i64;
    for (post_id, page) in &pages {
        let title = effective_title(page);
        let duplicate = !title.is_empty() && titles.get(&title).copied().unwrap_or(0) > 1;
        let issues = check(page, duplicate);
        if !issues.is_empty() {
            pages_with_issues += 1;
        }
        for issue in issues {
            findings.push((*post_id, issue));
        }
    }
    let pages_count = i64::try_from(pages.len()).unwrap_or(i64::MAX);
    let score = if pages_count == 0 {
        100
    } else {
        (pages_count - pages_with_issues) * 100 / pages_count
    };
    let started = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    raw::execute(
        db,
        "INSERT INTO site_audit_scans (started_at, pages, issues, score) VALUES (?, ?, ?, ?)",
        &[
            started.into(),
            pages_count.into(),
            i64::try_from(findings.len()).unwrap_or(i64::MAX).into(),
            score.into(),
        ],
    )
    .await?;
    let id: i64 = raw::fetch_scalar(db, "SELECT MAX(id) FROM site_audit_scans", &[]).await?;
    for (post_id, issue) in findings {
        raw::execute(
            db,
            "INSERT INTO site_audit_issues (scan_id, post_id, kind, message) VALUES (?, ?, ?, ?)",
            &[
                id.into(),
                post_id.into(),
                issue.kind.into(),
                issue.message.into(),
            ],
        )
        .await?;
    }
    Ok(id)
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
}
