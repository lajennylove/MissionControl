//! The redirect manager (SEOPress PRO's Redirections, feature 6): rules that send a visitor from
//! one address to another with a 301, 302 or 307, or answer a 410 (Gone) or 451 (Unavailable For
//! Legal Reasons) page.
//!
//! A rule has a source, a way to match it ([`MatchType`]: the whole address, a part of it, its
//! start or end, or a regular expression), a target, a status, a category (a label to group the
//! rules) and an on/off switch. Rules live in the `redirects` table, one row each. The front end
//! runs them on `mc_template_redirect` ([`register`]), before the page is chosen, as SEOPress
//! hooks `template_redirect` at priority 1; the first enabled rule that matches answers, in the
//! order the rules were made.
//!
//! What a rule is compared with is the request's path and query string, percent-decoded. A
//! source written as a full address (`https://example.test/old/`) is compared by its path. The
//! comparison ignores case and a trailing slash, except for a regular expression, which sees the
//! path as asked (leading slash, then `?query`) and is case-sensitive unless it says `(?i)`. A
//! regular expression's target may use the groups it captured (`$1`, `${name}`).
//!
//! [`import`] and [`to_csv`] read and write the rules as CSV (`source,target,status,match,
//! category,enabled`), and [`test_url`] answers what a visitor to an address would get, for the
//! admin's URL tester.

use std::sync::Arc;

use chrono::{NaiveDateTime, SubsecRound, Utc};
use orbit_orm::{Database, Error, Value, raw};
use regex::Regex;

use crate::front::{TemplateRedirect, decode};
use crate::hooks::names::MC_TEMPLATE_REDIRECT;
use crate::hooks::{Hooks, Owner};

/// The statuses a rule may have.
pub const STATUSES: [u16; 5] = [301, 302, 307, 410, 451];

/// The priority of the redirects' `mc_template_redirect` callback: first, as SEOPress's.
pub const PRIORITY: i32 = 1;

/// How a rule's source is compared with the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    /// The whole address (the default).
    Exact,
    /// The address contains the source.
    Contains,
    /// The address starts with the source.
    StartsWith,
    /// The address ends with the source.
    EndsWith,
    /// The source is a regular expression.
    Regex,
}

impl MatchType {
    /// Every match type, in the order the form lists them.
    pub const ALL: [Self; 5] = [
        Self::Exact,
        Self::Contains,
        Self::StartsWith,
        Self::EndsWith,
        Self::Regex,
    ];

    /// The value stored in `match_type`.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Contains => "contains",
            Self::StartsWith => "starts_with",
            Self::EndsWith => "ends_with",
            Self::Regex => "regex",
        }
    }

    /// The label the form shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Exact => "Exact match",
            Self::Contains => "Contains",
            Self::StartsWith => "Starts with",
            Self::EndsWith => "Ends with",
            Self::Regex => "Regular expression",
        }
    }

    /// The match type stored as `slug`.
    pub fn parse(slug: &str) -> Option<Self> {
        let slug = slug.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        let slug = if slug == "regular_expression" {
            "regex".to_owned()
        } else {
            slug
        };
        Self::ALL.into_iter().find(|m| m.slug() == slug)
    }
}

/// A stored rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    /// The row's id.
    pub id: i64,
    /// The address to match.
    pub source: String,
    /// How `source` is compared.
    pub match_type: MatchType,
    /// Where the visitor goes; empty for 410 and 451.
    pub target: String,
    /// 301, 302, 307, 410 or 451.
    pub status: u16,
    /// The label that groups rules.
    pub category: String,
    /// Whether the rule is applied.
    pub enabled: bool,
    /// How many requests the rule has answered.
    pub hits: i64,
    /// When it last answered one (UTC).
    pub last_hit_at: Option<NaiveDateTime>,
}

/// The values of a rule to add or change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRedirect {
    /// The address to match.
    pub source: String,
    /// How `source` is compared.
    pub match_type: MatchType,
    /// Where the visitor goes.
    pub target: String,
    /// 301, 302, 307, 410 or 451.
    pub status: u16,
    /// The label that groups rules.
    pub category: String,
    /// Whether the rule is applied.
    pub enabled: bool,
}

impl NewRedirect {
    /// A 301 from `source` to `target`, exact, on.
    pub fn permanent(source: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            match_type: MatchType::Exact,
            target: target.into(),
            status: 301,
            category: String::new(),
            enabled: true,
        }
    }

    /// The problems with the rule, as `(field, message)` pairs; empty when it is valid. The
    /// target of a 410 or 451 is ignored and stored empty.
    pub fn problems(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        let source = self.source.trim();
        if source.is_empty() {
            out.push(("source", "The source is required.".to_owned()));
        } else if source.chars().count() > 2000 {
            out.push((
                "source",
                "The source is at most 2000 characters.".to_owned(),
            ));
        } else if self.match_type == MatchType::Regex
            && let Err(e) = Regex::new(source)
        {
            out.push((
                "source",
                format!("The regular expression is not valid: {e}"),
            ));
        }
        if !STATUSES.contains(&self.status) {
            out.push((
                "status",
                "The status is 301, 302, 307, 410 or 451.".to_owned(),
            ));
        } else if !is_gone(self.status) {
            let target = self.target.trim();
            if target.is_empty() {
                out.push(("target", "The target is required.".to_owned()));
            } else if !safe_target(target) {
                out.push((
                    "target",
                    "The target is an http or https address, or a path that starts with a slash."
                        .to_owned(),
                ));
            } else if target.chars().count() > 2000 {
                out.push((
                    "target",
                    "The target is at most 2000 characters.".to_owned(),
                ));
            }
        }
        if self.category.chars().count() > 191 {
            out.push((
                "category",
                "The category is at most 191 characters.".to_owned(),
            ));
        }
        out
    }
}

/// Whether `status` answers with an error page instead of a redirect.
pub const fn is_gone(status: u16) -> bool {
    matches!(status, 410 | 451)
}

fn safe_target(target: &str) -> bool {
    if target.chars().any(|c| c.is_control() || c == ' ') {
        return false;
    }
    let lower = target.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || (target.starts_with('/') && !target.starts_with("//"))
}

/// What a matching rule does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Send the visitor to `location` with `status`.
    Redirect {
        /// An http(s) address or a path from the site's root.
        location: String,
        /// 301, 302 or 307.
        status: u16,
    },
    /// Answer an error page with this status (410 or 451).
    Error(u16),
}

/// A request as the rules see it: the path and the query string, percent-decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    path: String,
    query: String,
}

impl Request {
    /// The request for `path` and `query` (still percent-encoded, the query without `?`).
    pub fn new(path: &str, query: &str) -> Self {
        let path = decode(path, false);
        Self {
            path: if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            },
            query: decode(query, false),
        }
    }

    /// The request from a full address or a path with a query: `https://example.test/a/?b=1`.
    pub fn parse(url: &str) -> Self {
        let rest = strip_origin(url.trim());
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.split('#').next().unwrap_or(path);
        Self::new(path, query.split('#').next().unwrap_or(query))
    }

    fn full(&self) -> String {
        if self.query.is_empty() {
            self.path.clone()
        } else {
            format!("{}?{}", self.path, self.query)
        }
    }
}

/// `url` without a leading `scheme://host`.
fn strip_origin(url: &str) -> &str {
    let lower = url.to_ascii_lowercase();
    for scheme in ["http://", "https://"] {
        if lower.starts_with(scheme) {
            let rest = &url[scheme.len()..];
            return match rest.find(['/', '?', '#']) {
                Some(at) => &rest[at..],
                None => "",
            };
        }
    }
    url
}

/// `value` as compared: percent-decoded, lower case, with a leading slash, and without the
/// trailing slash of the path (the root keeps its slash).
fn comparable(value: &str, with_query: bool) -> String {
    let rest = strip_origin(value.trim());
    let decoded = decode(rest, false).to_lowercase();
    let (path, query) = decoded.split_once('?').unwrap_or((&decoded, ""));
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let path = if path.len() > 1 {
        path.trim_end_matches('/').to_owned()
    } else {
        path
    };
    let path = if path.is_empty() {
        "/".to_owned()
    } else {
        path
    };
    if with_query && !query.is_empty() {
        format!("{path}?{query}")
    } else {
        path
    }
}

impl Redirect {
    /// What the rule does for `request`, or `None` when it does not match (or is off).
    pub fn verdict(&self, request: &Request) -> Option<Verdict> {
        if !self.enabled {
            return None;
        }
        let captured = self.matches(request)?;
        if is_gone(self.status) {
            return Some(Verdict::Error(self.status));
        }
        let target = captured.unwrap_or_else(|| self.target.trim().to_owned());
        // A rule that sends a visitor to the page they asked for would loop.
        if comparable(&target, true) == comparable(&request.full(), true) {
            return None;
        }
        let target = if target.starts_with('/') || target.contains("://") {
            target
        } else {
            format!("/{target}")
        };
        Some(Verdict::Redirect {
            location: target,
            status: self.status,
        })
    }

    /// `Some(None)` for a match whose target is the stored one, `Some(Some(target))` for a
    /// regular expression's target with its groups filled in, `None` for no match.
    fn matches(&self, request: &Request) -> Option<Option<String>> {
        let source = self.source.trim();
        match self.match_type {
            MatchType::Regex => {
                let re = Regex::new(source).ok()?;
                let full = request.full();
                let caps = re.captures(&full)?;
                let mut out = String::new();
                caps.expand(self.target.trim(), &mut out);
                Some(Some(out))
            }
            MatchType::Exact => {
                let with_query = source.contains('?');
                (comparable(source, with_query) == comparable(&request.full(), with_query))
                    .then_some(None)
            }
            MatchType::Contains => {
                let needle = decode(strip_origin(source), false).to_lowercase();
                comparable_full(request).contains(&needle).then_some(None)
            }
            MatchType::StartsWith => {
                let needle = rooted(&decode(strip_origin(source), false).to_lowercase());
                comparable_full(request)
                    .starts_with(&needle)
                    .then_some(None)
            }
            MatchType::EndsWith => {
                let needle = decode(strip_origin(source), false).to_lowercase();
                comparable_full(request).ends_with(&needle).then_some(None)
            }
        }
    }
}

fn comparable_full(request: &Request) -> String {
    request.full().to_lowercase()
}

fn rooted(text: &str) -> String {
    if text.starts_with('/') {
        text.to_owned()
    } else {
        format!("/{text}")
    }
}

type RedirectRow = (
    i64,
    String,
    String,
    String,
    i32,
    String,
    i32,
    i64,
    Option<NaiveDateTime>,
);

const COLUMNS: &str =
    "id, source, match_type, target, status, category, enabled, hits, last_hit_at";

fn redirect_of(row: RedirectRow) -> Redirect {
    let (id, source, match_type, target, status, category, enabled, hits, last_hit_at) = row;
    Redirect {
        id,
        source,
        match_type: MatchType::parse(&match_type).unwrap_or(MatchType::Exact),
        target,
        status: u16::try_from(status).unwrap_or(301),
        category,
        enabled: enabled != 0,
        hits,
        last_hit_at,
    }
}

fn now() -> Value {
    Utc::now().naive_utc().trunc_subsecs(0).into()
}

/// Every rule, in the order they were made.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn all(db: &Database) -> Result<Vec<Redirect>, Error> {
    let rows: Vec<RedirectRow> = raw::fetch_all(
        db,
        &format!("SELECT {COLUMNS} FROM redirects ORDER BY id"),
        &[],
    )
    .await?;
    Ok(rows.into_iter().map(redirect_of).collect())
}

/// The rules that are on, in the order they were made.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn enabled(db: &Database) -> Result<Vec<Redirect>, Error> {
    let rows: Vec<RedirectRow> = raw::fetch_all(
        db,
        &format!("SELECT {COLUMNS} FROM redirects WHERE enabled = 1 ORDER BY id"),
        &[],
    )
    .await?;
    Ok(rows.into_iter().map(redirect_of).collect())
}

/// The rule with `id`.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn find(db: &Database, id: i64) -> Result<Option<Redirect>, Error> {
    let row: Option<RedirectRow> = raw::fetch_optional(
        db,
        &format!("SELECT {COLUMNS} FROM redirects WHERE id = ?"),
        &[id.into()],
    )
    .await?;
    Ok(row.map(redirect_of))
}

/// How the list orders and pages the rules.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    /// Rows to skip.
    pub offset: i64,
    /// Rows to return.
    pub limit: i64,
    /// A word the source, target or category contains.
    pub search: Option<String>,
    /// A column to order by (`source`, `target`, `status`, `match_type`, `category`, `hits`,
    /// `enabled`); anything else orders by id.
    pub sort: Option<String>,
    /// Whether the order is descending.
    pub descending: bool,
}

const SORTABLE: [&str; 7] = [
    "source",
    "target",
    "status",
    "match_type",
    "category",
    "hits",
    "enabled",
];

/// A page of rules and how many there are in all.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn list(db: &Database, listing: &Listing) -> Result<(Vec<Redirect>, i64), Error> {
    let mut filter = String::new();
    let mut binds: Vec<Value> = Vec::new();
    if let Some(search) = listing.search.as_deref().filter(|s| !s.trim().is_empty()) {
        let like = format!("%{}%", crate::front::escape_like(search.trim()));
        filter = " WHERE source LIKE ? ESCAPE '!' OR target LIKE ? ESCAPE '!' \
                   OR category LIKE ? ESCAPE '!'"
            .to_owned();
        binds.extend([like.clone().into(), like.clone().into(), like.into()]);
    }
    let total: i64 = raw::fetch_scalar(
        db,
        &format!("SELECT COUNT(*) FROM redirects{filter}"),
        &binds,
    )
    .await?;
    // Only a known column is put in the SQL.
    let column = SORTABLE
        .iter()
        .find(|c| Some(**c) == listing.sort.as_deref())
        .copied()
        .unwrap_or("id");
    let direction = if listing.descending { "DESC" } else { "ASC" };
    binds.push(listing.limit.max(1).into());
    binds.push(listing.offset.max(0).into());
    let rows: Vec<RedirectRow> = raw::fetch_all(
        db,
        &format!(
            "SELECT {COLUMNS} FROM redirects{filter} ORDER BY {column} {direction}, id \
             LIMIT ? OFFSET ?"
        ),
        &binds,
    )
    .await?;
    Ok((rows.into_iter().map(redirect_of).collect(), total))
}

fn stored_target(new: &NewRedirect) -> String {
    if is_gone(new.status) {
        String::new()
    } else {
        new.target.trim().to_owned()
    }
}

/// Adds a rule and returns its id. The caller checks [`NewRedirect::problems`].
///
/// # Errors
///
/// Fails with the database's error.
pub async fn insert(db: &Database, new: &NewRedirect) -> Result<i64, Error> {
    raw::execute(
        db,
        "INSERT INTO redirects (source, match_type, target, status, category, enabled, hits, \
         created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?)",
        &[
            new.source.trim().into(),
            new.match_type.slug().into(),
            stored_target(new).into(),
            i64::from(new.status).into(),
            new.category.trim().into(),
            i64::from(new.enabled).into(),
            now(),
            now(),
        ],
    )
    .await?;
    raw::fetch_scalar(db, "SELECT MAX(id) FROM redirects", &[]).await
}

/// Changes a rule. True when it exists.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn update(db: &Database, id: i64, new: &NewRedirect) -> Result<bool, Error> {
    if find(db, id).await?.is_none() {
        return Ok(false);
    }
    raw::execute(
        db,
        "UPDATE redirects SET source = ?, match_type = ?, target = ?, status = ?, category = ?, \
         enabled = ?, updated_at = ? WHERE id = ?",
        &[
            new.source.trim().into(),
            new.match_type.slug().into(),
            stored_target(new).into(),
            i64::from(new.status).into(),
            new.category.trim().into(),
            i64::from(new.enabled).into(),
            now(),
            id.into(),
        ],
    )
    .await?;
    Ok(true)
}

/// Deletes a rule. True when it existed.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn delete(db: &Database, id: i64) -> Result<bool, Error> {
    Ok(raw::execute(db, "DELETE FROM redirects WHERE id = ?", &[id.into()]).await? > 0)
}

/// Counts a request the rule answered.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn record_hit(db: &Database, id: i64) -> Result<(), Error> {
    raw::execute(
        db,
        "UPDATE redirects SET hits = hits + 1, last_hit_at = ? WHERE id = ?",
        &[now(), id.into()],
    )
    .await?;
    Ok(())
}

/// The first of `rules` that answers `request`, as its id and what it does.
pub fn first_match(rules: &[Redirect], request: &Request) -> Option<(i64, Verdict)> {
    rules
        .iter()
        .find_map(|rule| rule.verdict(request).map(|v| (rule.id, v)))
}

/// What a visitor to `url` gets, for the URL tester: the rule's id, source and what it does.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn test_url(db: &Database, url: &str) -> Result<Option<(Redirect, Verdict)>, Error> {
    let rules = enabled(db).await?;
    let request = Request::parse(url);
    Ok(rules.into_iter().find_map(|rule| {
        let verdict = rule.verdict(&request)?;
        Some((rule, verdict))
    }))
}

/// The tester's answer as a line of text.
pub fn describe(found: Option<&(Redirect, Verdict)>) -> String {
    match found {
        None => "No redirect matches this address.".to_owned(),
        Some((rule, Verdict::Redirect { location, status })) => format!(
            "Rule {} ({}): a {status} redirect to {location}.",
            rule.id, rule.source
        ),
        Some((rule, Verdict::Error(status))) => format!(
            "Rule {} ({}): answers {status} ({}).",
            rule.id,
            rule.source,
            if *status == 410 {
                "Gone"
            } else {
                "Unavailable For Legal Reasons"
            }
        ),
    }
}

/// Registers the redirects as an `mc_template_redirect` callback ([`PRIORITY`]), owned by
/// [`Owner::Frontend`], so a front end built again replaces it. The first rule that matches the
/// request answers; a database error is logged and the page is served.
pub fn register(hooks: &Hooks, db: Arc<Database>) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_TEMPLATE_REDIRECT,
        move |args: Arc<TemplateRedirect>| {
            let db = Arc::clone(&db);
            async move {
                if args.redirected() {
                    return;
                }
                let rules = match enabled(&db).await {
                    Ok(rules) => rules,
                    Err(e) => {
                        log::error!("The redirects could not be read: {e}");
                        return;
                    }
                };
                let request = Request::new(&args.page.path, &args.page.query);
                let Some((id, verdict)) = first_match(&rules, &request) else {
                    return;
                };
                if let Err(e) = record_hit(&db, id).await {
                    log::error!("A redirect's hit was not counted: {e}");
                }
                match verdict {
                    Verdict::Redirect { location, status } => args.redirect(location, status),
                    Verdict::Error(status) => args.error_page(status),
                }
            }
        },
        PRIORITY,
    );
}

/// The CSV header of [`to_csv`] and [`import`].
pub const CSV_HEADER: [&str; 6] = ["source", "target", "status", "match", "category", "enabled"];

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// `rules` as CSV, with a header row.
pub fn to_csv(rules: &[Redirect]) -> String {
    let mut out = CSV_HEADER.join(",");
    out.push('\n');
    for rule in rules {
        let cells = [
            csv_cell(&rule.source),
            csv_cell(&rule.target),
            rule.status.to_string(),
            rule.match_type.slug().to_owned(),
            csv_cell(&rule.category),
            u8::from(rule.enabled).to_string(),
        ];
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

/// The rows of CSV `text` (RFC 4180: quoted cells may hold commas, doubled quotes and line
/// breaks). A blank line is skipped.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                push_row(&mut rows, std::mem::take(&mut row));
                any = false;
            }
            c => cell.push(c),
        }
    }
    if any {
        row.push(cell);
        push_row(&mut rows, row);
    }
    rows
}

fn push_row(rows: &mut Vec<Vec<String>>, row: Vec<String>) {
    if row.iter().any(|c| !c.trim().is_empty()) {
        rows.push(row);
    }
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Rules added.
    pub added: usize,
    /// Rows left out because a rule with the same source and match type exists.
    pub skipped: usize,
    /// Rows that were not valid, each as a line saying which and why.
    pub errors: Vec<String>,
    /// Lines of an `.htaccess` file that are not redirects (left out, not an error).
    pub ignored: usize,
}

impl ImportReport {
    /// The report as text, for the screen.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "{} added, {} skipped (already there), {} not valid.",
            self.added,
            self.skipped,
            self.errors.len()
        );
        if self.ignored > 0 {
            out.push_str(&format!(
                "\n{} other lines were not redirects and were left out.",
                self.ignored
            ));
        }
        for error in &self.errors {
            out.push('\n');
            out.push_str(error);
        }
        out
    }
}

/// Imports the rules of CSV `text`: `source,target,status,match,category,enabled`, a header row
/// optional, the last four columns optional (301, exact, no category, on). A row whose source
/// and match type already exist is skipped, and an invalid row is reported with its line number
/// and left out; the rest are added.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn import(db: &Database, text: &str) -> Result<ImportReport, Error> {
    let mut rows = Vec::new();
    for (index, row) in parse_csv(text).into_iter().enumerate() {
        let line = index + 1;
        let cell = |i: usize| row.get(i).map_or("", |c| c.trim());
        if index == 0 && cell(0).eq_ignore_ascii_case("source") {
            continue;
        }
        let status = if cell(2).is_empty() {
            Some(301)
        } else {
            cell(2).parse::<u16>().ok()
        };
        let match_type = if cell(3).is_empty() {
            Some(MatchType::Exact)
        } else {
            MatchType::parse(cell(3))
        };
        let (Some(status), Some(match_type)) = (status, match_type) else {
            rows.push((
                line,
                Err("the status or the match type is not valid.".to_owned()),
            ));
            continue;
        };
        let enabled = !matches!(
            cell(5).to_ascii_lowercase().as_str(),
            "0" | "off" | "no" | "false"
        );
        rows.push((
            line,
            Ok(NewRedirect {
                source: cell(0).to_owned(),
                match_type,
                target: cell(1).to_owned(),
                status,
                category: cell(4).to_owned(),
                enabled,
            }),
        ));
    }
    add_rows(db, rows, "Row").await
}

/// The characters a regular expression reads as syntax; a literal one is escaped.
const REGEX_META: &str = ".^$*+?()[]{}|\\";

fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if REGEX_META.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The `RedirectMatch` pattern of `rule`: an exact address is anchored (a trailing slash is
/// optional, as [`comparable`] ignores it), a start, an end or a part is a pattern without the
/// anchor it lacks, and a regular expression is written as it is.
fn apache_pattern(rule: &Redirect) -> String {
    let source = rule.source.trim();
    match rule.match_type {
        MatchType::Exact => {
            let base = match source.strip_suffix('/') {
                Some(rest) if !rest.is_empty() => rest,
                _ => source,
            };
            format!("^{}/?$", escape_regex(base))
        }
        MatchType::StartsWith => format!("^{}", escape_regex(source)),
        MatchType::EndsWith => format!("{}$", escape_regex(source)),
        MatchType::Contains => escape_regex(source),
        MatchType::Regex => source.to_owned(),
    }
}

/// An Apache argument: quoted when it holds a space.
fn apache_arg(text: &str) -> String {
    if text.contains(char::is_whitespace) {
        format!("\"{text}\"")
    } else {
        text.to_owned()
    }
}

fn htaccess_line(rule: &Redirect) -> String {
    let source = rule.source.trim();
    let host = {
        let lower = source.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    };
    let query = rule.match_type != MatchType::Regex && source.contains('?');
    if host || query {
        return format!("# not written: {source} (Apache matches paths only)");
    }
    if rule.status == 451 {
        return format!("# 451 has no Apache status, so no line is written for {source}");
    }
    let pattern = apache_arg(&apache_pattern(rule));
    let line = if rule.status == 410 {
        format!("RedirectMatch gone {pattern}")
    } else {
        format!(
            "RedirectMatch {} {pattern} {}",
            rule.status,
            rule.target.trim()
        )
    };
    if rule.enabled {
        line
    } else {
        format!("# disabled: {line}")
    }
}

/// `rules` as Apache `mod_alias` lines (`RedirectMatch`, one per rule), for an `.htaccess` file.
/// A 451 has no Apache status and a full-address or query source is matched by host or query,
/// which `mod_alias` cannot do, so those rules are written as comments that say why.
pub fn to_htaccess(rules: &[Redirect]) -> String {
    let mut out = String::new();
    for rule in rules {
        out.push_str(&htaccess_line(rule));
        out.push('\n');
    }
    out
}

/// What [`parse_htaccess`] read: each redirect directive with its line number (a rule, or why
/// the line is not valid), and how many other lines were left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HtaccessImport {
    /// The redirect lines, by line number, as rules or as the reason they are not valid.
    pub rules: Vec<(usize, Result<NewRedirect, String>)>,
    /// Lines that are neither a comment nor a redirect directive.
    pub ignored: usize,
}

/// Splits one directive into its arguments; a double-quoted argument may hold spaces.
fn apache_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut open = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                open = true;
            }
            c if c.is_whitespace() && !quoted => {
                if open {
                    out.push(std::mem::take(&mut cell));
                    open = false;
                }
            }
            c => {
                cell.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(cell);
    }
    out
}

/// A status word or number of `Redirect`, or `None` when the word is the path.
fn apache_status(word: &str) -> Option<Result<u16, String>> {
    let status = match word.to_ascii_lowercase().as_str() {
        "permanent" => 301,
        "temp" | "found" => 302,
        "gone" => 410,
        "seeother" => {
            return Some(Err(
                "seeother (303 See Other) is not a redirect status here".to_owned(),
            ));
        }
        other => {
            let n: u16 = other.parse().ok()?;
            if (300..400).contains(&n) || n == 410 {
                n
            } else {
                return Some(Err(format!(
                    "{n} is not a status a redirect directive takes"
                )));
            }
        }
    };
    if matches!(status, 301 | 302 | 307 | 410) {
        Some(Ok(status))
    } else {
        Some(Err(format!(
            "{status} is not a status Mission Control redirects with"
        )))
    }
}

/// Whether `text` is a literal path once its regular-expression escapes are read.
fn unescape_literal(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let next = chars.next()?;
            if !REGEX_META.contains(next) {
                return None;
            }
            out.push(next);
        } else if REGEX_META.contains(c) {
            return None;
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// The source and match type of a `RedirectMatch` pattern: an anchored literal (with the
/// optional trailing slash this module writes) is an exact address, anything else a regular
/// expression.
fn pattern_source(pattern: &str) -> (String, MatchType) {
    if let Some(inner) = pattern.strip_prefix('^').and_then(|p| p.strip_suffix('$')) {
        let inner = match inner.strip_suffix("/?") {
            Some("") => "/",
            Some(stripped) => stripped,
            None => inner,
        };
        if let Some(literal) = unescape_literal(inner)
            && literal.starts_with('/')
        {
            return (literal, MatchType::Exact);
        }
    }
    (pattern.to_owned(), MatchType::Regex)
}

fn parse_directive(name: &str, args: &[String]) -> Result<NewRedirect, String> {
    let mut args = args;
    let mut status = match name {
        "redirectpermanent" => Some(301),
        "redirecttemp" => Some(302),
        _ => None,
    };
    if status.is_none()
        && let Some(first) = args.first()
        && let Some(parsed) = apache_status(first)
    {
        status = Some(parsed?);
        args = &args[1..];
    }
    let status = status.unwrap_or(302);
    let gone = status == 410;
    let Some(first) = args.first() else {
        return Err("the directive has no address to redirect".to_owned());
    };
    let target = args.get(1).cloned().unwrap_or_default();
    if args.len() > 2 || (!gone && args.len() < 2) {
        return Err(if gone {
            "a gone directive takes one address".to_owned()
        } else {
            "the directive needs an address and a target".to_owned()
        });
    }
    if name == "redirectmatch" {
        let (source, match_type) = pattern_source(first);
        return Ok(NewRedirect {
            source,
            match_type,
            target,
            status,
            category: String::new(),
            enabled: true,
        });
    }
    if !first.starts_with('/') {
        return Err(format!("{first} is not a path that starts with a slash"));
    }
    Ok(NewRedirect {
        source: first.clone(),
        match_type: MatchType::Exact,
        target,
        status,
        category: String::new(),
        enabled: true,
    })
}

/// Reads the `Redirect`, `RedirectPermanent`, `RedirectTemp` and `RedirectMatch` lines of an
/// `.htaccess` file. A `Redirect` path is matched as one address (Apache also matches the
/// addresses below it, which a rule does not), and a `RedirectMatch` pattern that is an
/// anchored literal becomes an exact rule. Comments and blank lines are skipped, and other
/// directives are counted in [`HtaccessImport::ignored`].
pub fn parse_htaccess(text: &str) -> HtaccessImport {
    let mut out = HtaccessImport::default();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let words = apache_args(trimmed);
        let Some((directive, args)) = words.split_first() else {
            continue;
        };
        let name = directive.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "redirect" | "redirectpermanent" | "redirecttemp" | "redirectmatch"
        ) {
            out.rules.push((line, parse_directive(&name, args)));
        } else {
            out.ignored += 1;
        }
    }
    out
}

/// Adds the rows of an import, in order: a row that is not valid, or whose source and match type
/// already exist, is reported (`label` and the line number name the row) and left out.
async fn add_rows(
    db: &Database,
    rows: Vec<(usize, Result<NewRedirect, String>)>,
    label: &str,
) -> Result<ImportReport, Error> {
    let mut report = ImportReport::default();
    let mut known: Vec<(String, MatchType)> = all(db)
        .await?
        .into_iter()
        .map(|r| (r.source, r.match_type))
        .collect();
    for (line, row) in rows {
        let new = match row {
            Ok(new) => new,
            Err(message) => {
                report.errors.push(format!("{label} {line}: {message}"));
                continue;
            }
        };
        if let Some((_, message)) = new.problems().into_iter().next() {
            report.errors.push(format!("{label} {line}: {message}"));
            continue;
        }
        let key = (new.source.trim().to_owned(), new.match_type);
        if known.contains(&key) {
            report.skipped += 1;
            continue;
        }
        insert(db, &new).await?;
        known.push(key);
        report.added += 1;
    }
    Ok(report)
}

/// Imports the `.htaccess` redirect lines of `text` (see [`parse_htaccess`]).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn import_htaccess(db: &Database, text: &str) -> Result<ImportReport, Error> {
    let parsed = parse_htaccess(text);
    let mut report = add_rows(db, parsed.rules, "Line").await?;
    report.ignored = parsed.ignored;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(source: &str, match_type: MatchType, target: &str, status: u16) -> Redirect {
        Redirect {
            id: 1,
            source: source.to_owned(),
            match_type,
            target: target.to_owned(),
            status,
            category: String::new(),
            enabled: true,
            hits: 0,
            last_hit_at: None,
        }
    }

    #[test]
    fn exact_ignores_case_slash_and_the_origin() {
        let r = rule("https://example.test/Old/", MatchType::Exact, "/new/", 301);
        let hit = |p: &str, q: &str| r.verdict(&Request::new(p, q)).is_some();
        assert!(hit("/old", ""));
        assert!(hit("/OLD/", "utm=1"));
        assert!(!hit("/old/more", ""));
        let with_query = rule("/old/?a=1", MatchType::Exact, "/new/", 301);
        assert!(with_query.verdict(&Request::new("/old/", "a=1")).is_some());
        assert!(with_query.verdict(&Request::new("/old/", "a=2")).is_none());
    }

    #[test]
    fn partial_matches() {
        let c = rule("sale", MatchType::Contains, "/shop/", 302);
        assert!(c.verdict(&Request::new("/big-sale-2026/", "")).is_some());
        let s = rule("/blog/2020", MatchType::StartsWith, "/archive/", 301);
        assert!(s.verdict(&Request::new("/blog/2020/a/", "")).is_some());
        assert!(s.verdict(&Request::new("/news/blog/2020/", "")).is_none());
        let e = rule(".html", MatchType::EndsWith, "/", 301);
        assert!(e.verdict(&Request::new("/page.html", "")).is_some());
    }

    #[test]
    fn regex_fills_its_groups_and_skips_a_loop() {
        let r = rule("^/old/(.*)$", MatchType::Regex, "/new/$1", 301);
        assert_eq!(
            r.verdict(&Request::new("/old/a/b", "")),
            Some(Verdict::Redirect {
                location: "/new/a/b".to_owned(),
                status: 301
            })
        );
        let same = rule("^/x/$", MatchType::Regex, "/x", 301);
        assert_eq!(same.verdict(&Request::new("/x/", "")), None);
    }

    #[test]
    fn gone_and_legal_statuses_are_error_pages() {
        let r = rule("/gone/", MatchType::Exact, "", 410);
        assert_eq!(
            r.verdict(&Request::new("/gone/", "")),
            Some(Verdict::Error(410))
        );
        let mut off = rule("/gone/", MatchType::Exact, "", 451);
        off.enabled = false;
        assert_eq!(off.verdict(&Request::new("/gone/", "")), None);
    }

    #[test]
    fn a_rule_is_checked() {
        let mut new = NewRedirect::permanent("/a/", "/b/");
        assert!(new.problems().is_empty());
        new.target = "javascript:alert(1)".to_owned();
        assert_eq!(new.problems()[0].0, "target");
        new.status = 410;
        assert!(new.problems().is_empty());
        new.status = 399;
        assert_eq!(new.problems()[0].0, "status");
        let bad = NewRedirect {
            match_type: MatchType::Regex,
            source: "(".to_owned(),
            ..NewRedirect::permanent("(", "/b/")
        };
        assert_eq!(bad.problems()[0].0, "source");
    }

    #[test]
    fn csv_round_trips_commas_and_quotes() {
        let mut r = rule("/a,b/", MatchType::Exact, "/say \"hi\"/", 301);
        r.category = "line\nbreak".to_owned();
        let text = to_csv(std::slice::from_ref(&r));
        let rows = parse_csv(&text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0], "/a,b/");
        assert_eq!(rows[1][1], "/say \"hi\"/");
        assert_eq!(rows[1][4], "line\nbreak");
    }
}

#[cfg(test)]
mod htaccess_tests {
    use super::*;

    fn rule(source: &str, match_type: MatchType, target: &str, status: u16) -> Redirect {
        Redirect {
            id: 1,
            source: source.to_owned(),
            match_type,
            target: target.to_owned(),
            status,
            category: String::new(),
            enabled: true,
            hits: 0,
            last_hit_at: None,
        }
    }

    fn new(source: &str, match_type: MatchType, target: &str, status: u16) -> NewRedirect {
        NewRedirect {
            source: source.to_owned(),
            match_type,
            target: target.to_owned(),
            status,
            category: String::new(),
            enabled: true,
        }
    }

    #[test]
    fn export_writes_one_mod_alias_line_per_rule() {
        let rules = vec![
            rule("/old.html", MatchType::Exact, "/new/", 301),
            rule("/gone/", MatchType::Exact, "", 410),
            rule("/legal", MatchType::Exact, "", 451),
            rule("^/blog/(.*)$", MatchType::Regex, "/news/$1", 302),
            rule("/shop", MatchType::StartsWith, "/store/", 307),
        ];
        let text = to_htaccess(&rules);
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            vec![
                "RedirectMatch 301 ^/old\\.html/?$ /new/",
                "RedirectMatch gone ^/gone/?$",
                "# 451 has no Apache status, so no line is written for /legal",
                "RedirectMatch 302 ^/blog/(.*)$ /news/$1",
                "RedirectMatch 307 ^/shop /store/",
            ]
        );
    }

    #[test]
    fn export_comments_out_a_disabled_rule_and_a_full_address_source() {
        let mut off = rule("/off", MatchType::Exact, "/on", 301);
        off.enabled = false;
        let host = rule("https://example.test/host", MatchType::Exact, "/on", 301);
        let text = to_htaccess(&[off, host]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "# disabled: RedirectMatch 301 ^/off/?$ /on");
        assert_eq!(
            lines[1],
            "# not written: https://example.test/host (Apache matches paths only)"
        );
    }

    #[test]
    fn import_reads_the_redirect_directives_and_reports_the_rest() {
        let text = "\
# BEGIN demo
RewriteEngine On
Redirect 301 /a /b
Redirect /c /d
Redirect gone /e
Redirect permanent /f https://example.test/g
RedirectPermanent /h /i
RedirectTemp /j /k
RedirectMatch 307 ^/p/(.*)$ /q/$1
Redirect seeother /s /t
Redirect 301 /only-source
# END demo
";
        let parsed = parse_htaccess(text);
        assert_eq!(parsed.ignored, 1);
        let ok: Vec<(usize, NewRedirect)> = parsed
            .rules
            .iter()
            .filter_map(|(line, r)| r.as_ref().ok().map(|r| (*line, r.clone())))
            .collect();
        assert_eq!(
            ok,
            vec![
                (3, new("/a", MatchType::Exact, "/b", 301)),
                (4, new("/c", MatchType::Exact, "/d", 302)),
                (5, new("/e", MatchType::Exact, "", 410)),
                (
                    6,
                    new("/f", MatchType::Exact, "https://example.test/g", 301)
                ),
                (7, new("/h", MatchType::Exact, "/i", 301)),
                (8, new("/j", MatchType::Exact, "/k", 302)),
                (9, new("^/p/(.*)$", MatchType::Regex, "/q/$1", 307)),
            ]
        );
        let errors: Vec<usize> = parsed
            .rules
            .iter()
            .filter(|(_, r)| r.is_err())
            .map(|(line, _)| *line)
            .collect();
        assert_eq!(errors, vec![10, 11]);
        assert!(parsed.rules[7].1.as_ref().unwrap_err().contains("seeother"));
    }

    #[test]
    fn export_then_import_gives_the_same_rules() {
        let rules = vec![
            rule("/old.html", MatchType::Exact, "/new/", 301),
            rule("/gone/", MatchType::Exact, "", 410),
            rule("^/blog/(.*)$", MatchType::Regex, "/news/$1", 302),
        ];
        let parsed = parse_htaccess(&to_htaccess(&rules));
        let back: Vec<NewRedirect> = parsed
            .rules
            .into_iter()
            .map(|(_, r)| r.expect("every exported rule imports"))
            .collect();
        assert_eq!(
            back,
            vec![
                new("/old.html", MatchType::Exact, "/new/", 301),
                new("/gone", MatchType::Exact, "", 410),
                new("^/blog/(.*)$", MatchType::Regex, "/news/$1", 302),
            ]
        );
    }
}
