//! Run and report (plan section 6, W9): the passes in order, then the report.
//!
//! The order is terms, users, posts, media, as the owner's W9 brief states it. Plan section 6 puts
//! attachments before posts so that featured images resolve; this run does not, so a post's
//! `_thumbnail_id` is dropped and reported as not imported. Attachments do find their post when it
//! was imported in the posts pass. See the W9 rulings in the reply, not here.
//!
//! Rulings, where the plan leaves a choice open (WordPress is the source of truth):
//! - Each pass is called once with the whole file. Each pass refuses an item on its own, records
//!   it and goes on. The media pass is the one that runs per item here, so a bad attachment is
//!   skipped and the run goes on.
//! - WXR input only. SQL dumps are not read yet (owner question 1).
//! - `--dry-run` writes nothing. It runs read-only checks that mirror each pass: ledger lookups,
//!   the post type and status rules, login and email checks, and the attachment file checks in
//!   [`media::probe`]. It does not check the slug and the term clashes the write passes see, so its
//!   counts can differ slightly from a real run on those.
//! - A new user is listed in the notes with "no password is imported", because the password is
//!   reset, not copied (owner decision, plan 5).
//! - Comments and sticky are counted in `dropped`. Menus are skipped and listed.
//!
//! A database error in a term, user or post pass stops the run, because the pass itself is the
//! unit that failed. Only media items are isolated one by one.

use std::collections::HashSet;
use std::fmt;

use mission_control_core::content::{Taxonomy, Term, is_email};
use mission_control_core::users::profile::validate_username;
use orbit_orm::{Database, Error, Value, raw};

use crate::ledger::{self, LedgerError, SourceKind};
use crate::wp2mc::media::{self, AttachmentItem, LocalMedia, MediaOutcome};
use crate::wp2mc::posts::{self, Authors, PostsError};
use crate::wp2mc::report::{Entry, PassReport, Report};
use crate::wp2mc::rules;
use crate::wp2mc::terms::{self, TermsError};
use crate::wp2mc::users::{self, UsersError};
use crate::wxr::{Author, Item, Wxr};

/// Why a menu term is skipped: menus wait for plan 9.4.
const MENU_REASON: &str = "menus are not imported yet (menu items wait for menus)";
/// Why an attachment is not copied when no uploads folder was given.
const NO_UPLOADS: &str = "no uploads folder was given, so the file was not copied";
/// The note for each new user: the password is reset, not copied (owner decision, plan 5).
const NO_PASSWORD: &str =
    "no password is imported; the user must be sent a password reset before signing in";

/// What one run is told.
#[derive(Clone, Copy)]
pub struct RunOptions<'a> {
    /// The WordPress site address the ledger keys on.
    pub site: &'a str,
    /// The importing admin: takes the posts and attachments of an author who cannot be mapped.
    pub admin: i64,
    /// Write nothing; report what a run would do.
    pub dry_run: bool,
    /// The local copy of `wp-content/uploads`. `None` lists each attachment as skipped.
    pub media: Option<&'a LocalMedia>,
}

/// Why a run stopped. Items that cannot be imported are not errors: they are in the report.
#[derive(Debug)]
pub enum RunError {
    /// The ledger could not be read or written.
    Ledger(LedgerError),
    /// The database refused a query during a dry run's checks.
    Database(Error),
    /// The terms pass failed.
    Terms(TermsError),
    /// The users pass failed.
    Users(UsersError),
    /// The posts pass failed.
    Posts(PostsError),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => write!(f, "the database refused a check: {e}"),
            Self::Terms(e) => e.fmt(f),
            Self::Users(e) => e.fmt(f),
            Self::Posts(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for RunError {}

impl From<LedgerError> for RunError {
    fn from(e: LedgerError) -> Self {
        Self::Ledger(e)
    }
}

impl From<Error> for RunError {
    fn from(e: Error) -> Self {
        Self::Database(e)
    }
}

/// Runs the passes over `wxr` (or only checks them, on a dry run) and returns the report.
///
/// # Errors
///
/// A pass failed on the database or the ledger. Items that cannot be imported are listed in the
/// report, not returned as errors.
pub async fn run(db: &Database, wxr: &Wxr, options: &RunOptions<'_>) -> Result<Report, RunError> {
    let passes = if options.dry_run {
        dry_passes(db, wxr, options).await?
    } else {
        real_passes(db, wxr, options).await?
    };
    Ok(Report {
        dry_run: options.dry_run,
        site: options.site.to_owned(),
        passes,
    })
}

// --- the real run ---------------------------------------------------------------------------

async fn real_passes(
    db: &Database,
    wxr: &Wxr,
    options: &RunOptions<'_>,
) -> Result<Vec<PassReport>, RunError> {
    let site = options.site;

    let terms = terms::import_terms(db, site, wxr)
        .await
        .map_err(RunError::Terms)?;
    let mut terms_pass = PassReport::named("terms");
    terms_pass.imported = terms.imported;
    terms_pass.already_imported = terms.already_imported;
    terms_pass.mapped_existing = terms.mapped_existing;
    terms_pass.reimported = terms.reimported;
    terms_pass.skipped = terms
        .skipped
        .iter()
        .map(|n| Entry::new(n.source_id, &n.name, &n.reason))
        .collect();
    terms_pass.notes = terms
        .parent_missing
        .iter()
        .chain(terms.dropped_meta.iter())
        .map(|n| Entry::new(n.source_id, &n.name, &n.reason))
        .collect();

    // The logins that exist before the users pass: a login created by the pass gets a note.
    let mut existing = HashSet::new();
    for author in &wxr.authors {
        if login_exists(db, &author.login).await? {
            existing.insert(author.login.clone());
        }
    }
    let users = users::import_users(db, site, wxr, options.admin)
        .await
        .map_err(RunError::Users)?;
    let mut users_pass = PassReport::named("users");
    users_pass.imported = users.imported;
    users_pass.already_imported = users.already_imported;
    users_pass.mapped_existing = users.mapped_existing;
    users_pass.reimported = users.reimported;
    let fallen: HashSet<&str> = users.fallback.iter().map(|f| f.login.as_str()).collect();
    for f in &users.fallback {
        users_pass.notes.push(Entry::new(
            f.source_id,
            &f.login,
            format!(
                "not created; the importing admin takes its posts: {}",
                f.reason
            ),
        ));
    }
    for author in &wxr.authors {
        let new = !existing.contains(&author.login)
            && users.authors.contains_key(&author.login)
            && !fallen.contains(author.login.as_str());
        if new {
            users_pass
                .notes
                .push(Entry::new(author.author_id, &author.login, NO_PASSWORD));
        }
    }

    let authors = Authors {
        by_login: users.authors,
        admin: options.admin,
    };
    let posts = posts::import_posts(db, site, wxr, &authors)
        .await
        .map_err(RunError::Posts)?;
    let mut posts_pass = PassReport::named("posts");
    posts_pass.imported = posts.imported;
    posts_pass.already_imported = posts.already_imported;
    posts_pass.reimported = posts.reimported;
    posts_pass.skipped = posts
        .skipped
        .iter()
        .map(|n| Entry::new(n.source_id, &n.title, &n.reason))
        .collect();
    posts_pass.notes = posts
        .parent_missing
        .iter()
        .chain(&posts.author_fallback)
        .chain(&posts.dropped_meta)
        .chain(&posts.dropped_terms)
        .map(|n| Entry::new(n.source_id, &n.title, &n.reason))
        .collect();
    posts_pass
        .dropped
        .insert("comments", posts.comments_dropped);
    posts_pass.dropped.insert("sticky", posts.sticky_dropped);

    let media_pass = real_media(db, wxr, options, &authors).await?;
    Ok(vec![terms_pass, users_pass, posts_pass, media_pass])
}

/// The media pass: each attachment on its own. A failed item is listed and the next one is tried.
async fn real_media(
    db: &Database,
    wxr: &Wxr,
    options: &RunOptions<'_>,
    authors: &Authors,
) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("media");
    for item in attachments(wxr) {
        let Some(media) = options.media else {
            pass.skipped
                .push(Entry::new(item.post_id, &item.title, NO_UPLOADS));
            continue;
        };
        let attached = attached_file(item);
        if attached.is_empty() {
            pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                "the attachment has no _wp_attached_file, so there is no file to copy",
            ));
            continue;
        }
        let author = match authors.by_login.get(&item.creator) {
            Some(id) => *id,
            None => {
                if !item.creator.is_empty() {
                    pass.notes.push(Entry::new(
                        item.post_id,
                        &item.title,
                        format!(
                            "author {:?} is not in the file; uploaded under the importing admin",
                            item.creator
                        ),
                    ));
                }
                authors.admin
            }
        };
        let parent = match item.post_parent {
            0 => None,
            source => ledger::find(db, SourceKind::Post, options.site, source).await?,
        };
        let item_view = AttachmentItem {
            source_id: item.post_id,
            attached_file: attached,
            post_date: &item.post_date,
            title: &item.title,
            caption: &item.excerpt,
            description: &item.content,
            alt: meta_value(item, "_wp_attachment_image_alt"),
            parent,
            author,
        };
        match media::import_attachment(db, options.site, media, &item_view).await {
            Ok(MediaOutcome::Imported { relinked, .. }) => {
                if relinked {
                    pass.reimported += 1;
                } else {
                    pass.imported += 1;
                }
            }
            Ok(MediaOutcome::AlreadyImported { .. }) => pass.already_imported += 1,
            Ok(MediaOutcome::Skipped { path, reason }) => {
                pass.skipped.push(Entry::new(
                    item.post_id,
                    &item.title,
                    format!("{path}: {reason}"),
                ));
            }
            Err(e) => pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                format!("the attachment could not be imported: {e}"),
            )),
        }
    }
    Ok(pass)
}

// --- the dry run ----------------------------------------------------------------------------

/// The same passes, checked without a write. Each count is what the real pass would do, as far as
/// the checks can see; see the module notes for what they do not see.
async fn dry_passes(
    db: &Database,
    wxr: &Wxr,
    options: &RunOptions<'_>,
) -> Result<Vec<PassReport>, RunError> {
    let terms = dry_terms(db, options.site, wxr).await?;
    let users = dry_users(db, options.site, wxr).await?;
    let posts = dry_posts(db, options.site, wxr).await?;
    let media = dry_media(db, options, wxr).await?;
    Ok(vec![terms, users, posts, media])
}

async fn dry_terms(db: &Database, site: &str, wxr: &Wxr) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("terms");
    let mut items: Vec<(i64, String, Taxonomy, String)> = Vec::new();
    for c in &wxr.categories {
        items.push((
            c.term_id,
            c.nicename.clone(),
            Taxonomy::CATEGORY,
            c.name.clone(),
        ));
    }
    for t in &wxr.tags {
        items.push((
            t.term_id,
            t.slug.clone(),
            Taxonomy::POST_TAG,
            t.name.clone(),
        ));
    }
    for term in &wxr.terms {
        if term.taxonomy == Taxonomy::NAV_MENU.name {
            pass.skipped
                .push(Entry::new(term.term_id, &term.name, MENU_REASON));
            continue;
        }
        let taxonomy = Taxonomy::new(term.taxonomy.clone(), false, vec!["post".to_owned()]);
        items.push((term.term_id, term.slug.clone(), taxonomy, term.name.clone()));
    }
    for (id, slug, taxonomy, _name) in &items {
        if let Some(local) = ledger::find(db, SourceKind::Term, site, *id).await? {
            if count(
                db,
                "SELECT COUNT(*) FROM terms WHERE id = ?",
                &[Value::Int(local)],
            )
            .await?
                > 0
            {
                pass.already_imported += 1;
            } else {
                pass.reimported += 1;
            }
            continue;
        }
        if Term::find_by_slug(db, taxonomy, slug).await?.is_some() {
            pass.mapped_existing += 1;
        } else {
            pass.imported += 1;
        }
    }
    Ok(pass)
}

async fn dry_users(db: &Database, site: &str, wxr: &Wxr) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("users");
    for author in &wxr.authors {
        let mut deleted = false;
        if let Some(local) = ledger::find(db, SourceKind::User, site, author.author_id).await? {
            if count(
                db,
                "SELECT COUNT(*) FROM users WHERE id = ?",
                &[Value::Int(local)],
            )
            .await?
                > 0
            {
                pass.already_imported += 1;
                continue;
            }
            deleted = true;
        }
        if login_exists(db, &author.login).await? {
            pass.mapped_existing += 1;
            continue;
        }
        if let Some(reason) = refusal(db, author).await? {
            pass.notes.push(Entry::new(
                author.author_id,
                &author.login,
                format!("not created; the importing admin takes its posts: {reason}"),
            ));
            continue;
        }
        if deleted {
            pass.reimported += 1;
        } else {
            pass.imported += 1;
        }
        pass.notes
            .push(Entry::new(author.author_id, &author.login, NO_PASSWORD));
    }
    Ok(pass)
}

async fn dry_posts(db: &Database, site: &str, wxr: &Wxr) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("posts");
    pass.dropped.insert("comments", 0);
    pass.dropped.insert("sticky", 0);
    for item in wxr.items.iter().filter(|i| i.post_type != "attachment") {
        let checked = rules::post_type(&item.post_type, posts::KNOWN_TYPES)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                rules::post_status(&item.status)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
        if let Err(reason) = checked {
            pass.skipped
                .push(Entry::new(item.post_id, &item.title, reason));
            continue;
        }
        let mut relink = false;
        if let Some(local) = ledger::find(db, SourceKind::Post, site, item.post_id).await? {
            if count(
                db,
                "SELECT COUNT(*) FROM posts WHERE id = ?",
                &[Value::Int(local)],
            )
            .await?
                > 0
            {
                pass.already_imported += 1;
                continue;
            }
            relink = true;
        }
        if relink {
            pass.reimported += 1;
        } else {
            pass.imported += 1;
        }
        // Counted only for the items the real pass would write, as the posts pass counts them.
        *pass.dropped.entry("comments").or_insert(0) += item.comment_count;
        *pass.dropped.entry("sticky").or_insert(0) += usize::from(item.is_sticky);
    }
    Ok(pass)
}

async fn dry_media(
    db: &Database,
    options: &RunOptions<'_>,
    wxr: &Wxr,
) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("media");
    for item in attachments(wxr) {
        let Some(media) = options.media else {
            pass.skipped
                .push(Entry::new(item.post_id, &item.title, NO_UPLOADS));
            continue;
        };
        let attached = attached_file(item);
        if attached.is_empty() {
            pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                "the attachment has no _wp_attached_file, so there is no file to copy",
            ));
            continue;
        }
        let mut relink = false;
        if let Some(local) =
            ledger::find(db, SourceKind::Attachment, options.site, item.post_id).await?
        {
            if count(
                db,
                "SELECT COUNT(*) FROM posts WHERE id = ? AND post_type = 'attachment'",
                &[Value::Int(local)],
            )
            .await?
                > 0
            {
                pass.already_imported += 1;
                continue;
            }
            relink = true;
        }
        match media::probe(media, attached, &item.post_date) {
            Ok(()) if relink => pass.reimported += 1,
            Ok(()) => pass.imported += 1,
            Err(reason) => pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                format!("{attached}: {reason}"),
            )),
        }
    }
    Ok(pass)
}

// --- shared checks --------------------------------------------------------------------------

/// The attachments of the file, in file order.
fn attachments(wxr: &Wxr) -> impl Iterator<Item = &Item> {
    wxr.items.iter().filter(|i| i.post_type == "attachment")
}

/// The `_wp_attached_file` value, or empty.
fn attached_file(item: &Item) -> &str {
    meta_value(item, "_wp_attached_file")
}

/// The first value of the meta key `key`, or empty.
fn meta_value<'a>(item: &'a Item, key: &str) -> &'a str {
    item.meta
        .iter()
        .find(|m| m.key == key)
        .map_or("", |m| m.value.as_str())
}

/// Whether a user with this login exists.
async fn login_exists(db: &Database, login: &str) -> Result<bool, RunError> {
    Ok(count(
        db,
        "SELECT COUNT(*) FROM users WHERE name = ?",
        &[Value::from(login)],
    )
    .await?
        > 0)
}

/// Why `author` cannot be created, the same checks as the users pass, in the same order.
async fn refusal(db: &Database, author: &Author) -> Result<Option<&'static str>, RunError> {
    if !validate_username(&author.login) {
        return Ok(Some("the login is not a valid username"));
    }
    if !is_email(&author.email) {
        return Ok(Some("the email is missing or not valid"));
    }
    if count(
        db,
        "SELECT COUNT(*) FROM users WHERE email = ?",
        &[Value::from(author.email.as_str())],
    )
    .await?
        > 0
    {
        return Ok(Some("the email is already used by another user"));
    }
    Ok(None)
}

async fn count(db: &Database, sql: &str, params: &[Value]) -> Result<i64, RunError> {
    Ok(raw::fetch_scalar(db, sql, params).await?)
}
