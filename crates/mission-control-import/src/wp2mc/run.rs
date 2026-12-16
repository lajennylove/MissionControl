//! Run and report (plan section 6, W9): the passes in order, then the report.
//!
//! The order is terms, users, media, posts. Media runs before posts, so a post's `_thumbnail_id`
//! finds its attachment (plan 6, step 4). An attachment's parent post is not known until the posts
//! pass, so each attachment's parent is linked after it, in the same run.
//!
//! The whole run is one transaction (`db.transaction`). Each item of each pass is one savepoint
//! inside it (`tx`): an item the database refuses is rolled back, listed as skipped, and the run
//! goes on. A lost connection, or a deadlock that rolled the transaction back, stops the run, and
//! then nothing is committed. A real run commits at the end. A dry run always rolls back at the
//! end, so every clash the write passes would hit is reported, and nothing stays.
//!
//! Files are the one thing a rollback cannot reach. A real run writes attachment files as it goes,
//! and removes a file when its own item fails. If the run is rolled back later (a lost connection,
//! or a deadlock), the files of the attachments already copied stay on disk: no row names them, so
//! they are orphans. A dry run never writes a file: it checks each attachment's file with
//! [`media::probe`].
//!
//! Rulings, where the plan leaves a choice open (WordPress is the source of truth):
//! - WXR input only. SQL dumps are not read yet (owner question 1).
//! - A new user is listed in the notes with "no password is imported", because the password is
//!   reset, not copied (owner decision, plan 5).
//! - Comments and sticky are counted in `dropped`. Menus are skipped and listed.
//! - A media item with no uploads folder is listed as skipped, not copied.
//! - With `--fetch-attachments`, an attachment with no local file is fetched over HTTP (W7b). A local
//!   file that is present but refused is not fetched instead. A dry run fetches nothing and lists
//!   such attachments as notes. The fetch runs inside the run's transaction, so the database
//!   connection stays open while a request is in flight (a download is limited to 300 seconds).

use std::collections::HashSet;
use std::fmt;

use orbit_orm::{Database, Error, Transaction, Value, raw};

use crate::ledger::{self, LedgerError, SourceKind};
use crate::tx;
use crate::wp2mc::fetch::{FetchOutcome, HttpMedia};
use crate::wp2mc::media::{self, AttachmentItem, LocalMedia, MediaError, MediaOutcome, MediaSkip};
use crate::wp2mc::posts::{self, Authors, PostsError, PostsOptions};
use crate::wp2mc::report::{Entry, PassReport, Report};
use crate::wp2mc::terms::{self, TermsError};
use crate::wp2mc::users::{self, UserPass, UsersError};
use crate::wxr::{Item, Wxr};

/// Why an attachment is not copied when no uploads folder was given.
const NO_UPLOADS: &str = "no uploads folder was given, so the file was not copied";
/// Why a dry run does not count an attachment it would fetch: a dry run makes no request.
const DRY_FETCH: &str =
    "not fetched in a dry run; a real run with --fetch-attachments fetches it over HTTP";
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
    /// The local copy of `wp-content/uploads`. `None` lists each attachment as skipped, unless it
    /// can be fetched.
    pub media: Option<&'a LocalMedia>,
    /// The HTTP source, when `--fetch-attachments` is given. It is used only for an attachment with
    /// no local file, and never in a dry run.
    pub fetch: Option<&'a HttpMedia>,
    /// Rewrite the links of post content that point to the old site to the new addresses
    /// (`--rewrite-urls`). Off by default.
    pub rewrite_urls: bool,
}

/// Why a run stopped. Items that cannot be imported are not errors: they are in the report.
#[derive(Debug)]
pub enum RunError {
    /// The ledger could not be read or written in a way that stops the run.
    Ledger(LedgerError),
    /// The database refused a query in a way that stops the run.
    Database(Error),
    /// The terms pass stopped.
    Terms(TermsError),
    /// The users pass stopped.
    Users(UsersError),
    /// The posts pass stopped.
    Posts(PostsError),
    /// The media pass stopped.
    Media(MediaError),
    /// The dry run finished; its transaction is rolled back. Not a failure.
    DryRunDone,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => write!(f, "the database refused the run: {e}"),
            Self::Terms(e) => e.fmt(f),
            Self::Users(e) => e.fmt(f),
            Self::Posts(e) => e.fmt(f),
            Self::Media(e) => e.fmt(f),
            Self::DryRunDone => write!(f, "the dry run is complete and was rolled back"),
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

impl From<TermsError> for RunError {
    fn from(e: TermsError) -> Self {
        Self::Terms(e)
    }
}

impl From<UsersError> for RunError {
    fn from(e: UsersError) -> Self {
        Self::Users(e)
    }
}

impl From<PostsError> for RunError {
    fn from(e: PostsError) -> Self {
        Self::Posts(e)
    }
}

impl From<MediaError> for RunError {
    fn from(e: MediaError) -> Self {
        Self::Media(e)
    }
}

/// Runs the passes over `wxr` and returns the report. A dry run returns the same report and
/// leaves nothing behind.
///
/// # Errors
///
/// A failure that stops the run: a lost connection, a deadlock, or a ledger failure. Items that
/// cannot be imported are listed in the report, not returned as errors.
pub async fn run(db: &Database, wxr: &Wxr, options: &RunOptions<'_>) -> Result<Report, RunError> {
    let mut passes = Vec::new();
    let outcome = db
        .transaction(async |tx| {
            passes = run_passes(tx, wxr, options).await?;
            if options.dry_run {
                Err(RunError::DryRunDone)
            } else {
                Ok(())
            }
        })
        .await;
    match outcome {
        Ok(()) | Err(RunError::DryRunDone) => {}
        Err(err) => return Err(err),
    }
    Ok(Report {
        dry_run: options.dry_run,
        site: options.site.to_owned(),
        passes,
    })
}

/// The four passes, in order, on the run's transaction.
async fn run_passes(
    tx: &mut Transaction,
    wxr: &Wxr,
    options: &RunOptions<'_>,
) -> Result<Vec<PassReport>, RunError> {
    let site = options.site;

    let terms = terms::import_terms_in(tx, site, wxr).await?;
    let terms_pass = terms_report(terms);

    // The logins that exist before the users pass: a login created by the pass gets a note.
    let mut existing = HashSet::new();
    for author in &wxr.authors {
        if login_exists(tx, &author.login).await? {
            existing.insert(author.login.clone());
        }
    }
    let users = users::import_users_in(tx, site, wxr, options.admin).await?;
    let users_pass = users_report(&users, wxr, &existing);

    let authors = posts::Authors {
        by_login: users.authors,
        admin: options.admin,
    };
    let mut media_pass = if options.dry_run {
        dry_media(tx, options, wxr).await?
    } else {
        real_media(tx, wxr, options, &authors).await?
    };

    let posts_options = PostsOptions {
        rewrite_urls: options.rewrite_urls,
    };
    let posts = posts::import_posts_with_in(tx, site, wxr, &authors, &posts_options).await?;
    let posts_pass = posts_report(posts);

    // The posts pass runs after media, so an attachment's parent post is known only now.
    link_attachment_parents(tx, site, wxr, &mut media_pass).await?;

    Ok(vec![terms_pass, users_pass, media_pass, posts_pass])
}

/// Sets the parent of each attachment whose WordPress parent is now in the ledger. The media pass
/// runs before posts, so this is the first point the parent exists. Each link is one savepoint: one
/// the database refuses is rolled back and listed as a note; the rest are linked.
async fn link_attachment_parents(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    pass: &mut PassReport,
) -> Result<(), RunError> {
    for item in attachments(wxr) {
        if item.post_parent == 0 {
            continue;
        }
        let Some(attachment) =
            ledger::find(&mut *tx, SourceKind::Attachment, site, item.post_id).await?
        else {
            continue;
        };
        let Some(parent) = ledger::find(&mut *tx, SourceKind::Post, site, item.post_parent).await?
        else {
            continue;
        };
        tx::begin_item(tx).await?;
        let linked = raw::execute(
            &mut *tx,
            "UPDATE posts SET parent_id = ? WHERE id = ? AND post_type = 'attachment' AND parent_id IS NULL",
            &[Value::Int(parent), Value::Int(attachment)],
        )
        .await;
        match linked {
            Ok(rows) => {
                tx::finish_item(tx).await?;
                pass.parents_linked += usize::try_from(rows).unwrap_or(0);
            }
            Err(err) if !tx::stops_run(&err) => {
                tx::abandon_item(tx).await?;
                pass.notes.push(Entry::new(
                    item.post_id,
                    &item.title,
                    format!("the attachment could not be linked to its parent: {err}"),
                ));
            }
            Err(err) => return Err(RunError::Database(err)),
        }
    }
    Ok(())
}

fn terms_report(terms: terms::TermPass) -> PassReport {
    let mut pass = PassReport::named("terms");
    pass.imported = terms.imported;
    pass.already_imported = terms.already_imported;
    pass.mapped_existing = terms.mapped_existing;
    pass.reimported = terms.reimported;
    pass.skipped = terms
        .skipped
        .iter()
        .map(|n| Entry::new(n.source_id, &n.name, &n.reason))
        .collect();
    pass.notes = terms
        .parent_missing
        .iter()
        .chain(terms.dropped_meta.iter())
        .map(|n| Entry::new(n.source_id, &n.name, &n.reason))
        .collect();
    pass
}

fn users_report(users: &UserPass, wxr: &Wxr, existing: &HashSet<String>) -> PassReport {
    let mut pass = PassReport::named("users");
    pass.imported = users.imported;
    pass.already_imported = users.already_imported;
    pass.mapped_existing = users.mapped_existing;
    pass.reimported = users.reimported;
    pass.skipped = users
        .skipped
        .iter()
        .map(|n| Entry::new(n.source_id, &n.login, &n.reason))
        .collect();
    for f in &users.fallback {
        pass.notes.push(Entry::new(
            f.source_id,
            &f.login,
            format!(
                "not created; the importing admin takes its posts: {}",
                f.reason
            ),
        ));
    }
    let fallen: HashSet<&str> = users.fallback.iter().map(|f| f.login.as_str()).collect();
    for author in &wxr.authors {
        let new = !existing.contains(&author.login)
            && users.authors.contains_key(&author.login)
            && !fallen.contains(author.login.as_str());
        if new {
            pass.notes
                .push(Entry::new(author.author_id, &author.login, NO_PASSWORD));
        }
    }
    pass
}

fn posts_report(posts: posts::PostPass) -> PassReport {
    let mut pass = PassReport::named("posts");
    pass.imported = posts.imported;
    pass.already_imported = posts.already_imported;
    pass.reimported = posts.reimported;
    pass.skipped = posts
        .skipped
        .iter()
        .map(|n| Entry::new(n.source_id, &n.title, &n.reason))
        .collect();
    pass.notes = posts
        .parent_missing
        .iter()
        .chain(&posts.author_fallback)
        .chain(&posts.dropped_meta)
        .chain(&posts.dropped_terms)
        .chain(&posts.unknown_links)
        .map(|n| Entry::new(n.source_id, &n.title, &n.reason))
        .collect();
    pass.links_rewritten = posts.links_rewritten;
    pass.dropped.insert("comments", posts.comments_dropped);
    pass.dropped.insert("sticky", posts.sticky_dropped);
    pass
}

/// How one attachment's file was dealt with: from the local copy, or by the HTTP source.
enum Done {
    /// The local copy (or the lack of one, when nothing else can fetch it).
    Local(MediaOutcome),
    /// The HTTP source.
    Fetched(FetchOutcome),
}

/// The media pass: each attachment is one savepoint. A file the database or storage refuses is
/// rolled back and listed; the next one is tried.
async fn real_media(
    tx: &mut Transaction,
    wxr: &Wxr,
    options: &RunOptions<'_>,
    authors: &Authors,
) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("media");
    for item in attachments(wxr) {
        let attached = attached_file(item);
        let fetchable = fetchable(options, item);
        if options.media.is_none() && !fetchable {
            pass.skipped
                .push(Entry::new(item.post_id, &item.title, NO_UPLOADS));
            continue;
        }
        if attached.is_empty() && !fetchable {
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
            source => ledger::find(&mut *tx, SourceKind::Post, options.site, source).await?,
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
        tx::begin_item(tx).await?;
        match import_or_fetch(tx, options, item, &item_view).await {
            Ok(done) => {
                tx::finish_item(tx).await?;
                count_media(&mut pass, item, done);
            }
            Err(err) if refuses_media(&err) => {
                tx::abandon_item(tx).await?;
                pass.skipped.push(Entry::new(
                    item.post_id,
                    &item.title,
                    format!("the attachment was rolled back: {err}"),
                ));
            }
            Err(err) => return Err(RunError::Media(err)),
        }
    }
    Ok(pass)
}

/// Whether the attachment has an address the HTTP source can fetch, and the source is on.
fn fetchable(options: &RunOptions<'_>, item: &Item) -> bool {
    options.fetch.is_some() && !item.attachment_url.is_empty()
}

/// Imports the attachment's file from the local copy when there is one. When the local copy has no
/// file for it (or there is no local copy), and `--fetch-attachments` is on, fetches it over HTTP.
/// A local file that is present but refused is not fetched instead.
async fn import_or_fetch(
    tx: &mut Transaction,
    options: &RunOptions<'_>,
    item: &Item,
    view: &AttachmentItem<'_>,
) -> Result<Done, MediaError> {
    if let Some(media) = options.media
        && !view.attached_file.is_empty()
    {
        let outcome = media::import_attachment_in(tx, options.site, media, view).await?;
        let missing = matches!(
            outcome,
            MediaOutcome::Skipped {
                reason: MediaSkip::Missing,
                ..
            }
        );
        if !missing || !fetchable(options, item) {
            return Ok(Done::Local(outcome));
        }
    }
    match options.fetch {
        Some(http) if fetchable(options, item) => Ok(Done::Fetched(
            http.fetch_in(tx, options.site, view, &item.attachment_url)
                .await?,
        )),
        _ => Ok(Done::Local(MediaOutcome::Skipped {
            path: view.attached_file.to_owned(),
            reason: MediaSkip::Missing,
        })),
    }
}

/// Counts one attachment in the media pass, or lists it as skipped.
fn count_media(pass: &mut PassReport, item: &Item, done: Done) {
    let outcome = match done {
        Done::Local(outcome) | Done::Fetched(FetchOutcome::Media(outcome)) => outcome,
        Done::Fetched(FetchOutcome::Skipped { url, reason }) => {
            pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                format!("{url}: {reason}"),
            ));
            return;
        }
        Done::Fetched(FetchOutcome::Off) => {
            pass.skipped
                .push(Entry::new(item.post_id, &item.title, NO_UPLOADS));
            return;
        }
    };
    match outcome {
        MediaOutcome::Imported { relinked, .. } => {
            if relinked {
                pass.reimported += 1;
            } else {
                pass.imported += 1;
            }
        }
        MediaOutcome::AlreadyImported { .. } => pass.already_imported += 1,
        MediaOutcome::Skipped { path, reason } => {
            pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                format!("{path}: {reason}"),
            ));
        }
    }
}

/// Whether an attachment's error refuses only that attachment: a database refusal that is not a
/// lost connection, or a storage or attachment failure for this file. A ledger failure stops the
/// run.
fn refuses_media(err: &MediaError) -> bool {
    match err {
        MediaError::Database(e) | MediaError::Ledger(LedgerError::Database(e)) => !tx::stops_run(e),
        MediaError::Attachment(_) | MediaError::Storage(_) => true,
        MediaError::Ledger(_) => false,
    }
}

/// The dry-run media pass: no file is written, no row is made and no request is sent. Each
/// attachment is checked the way the real pass checks it, against the ledger and the file. An
/// attachment a real run would fetch is listed as a note, since a dry run does not count it.
async fn dry_media(
    tx: &mut Transaction,
    options: &RunOptions<'_>,
    wxr: &Wxr,
) -> Result<PassReport, RunError> {
    let mut pass = PassReport::named("media");
    for item in attachments(wxr) {
        let fetchable = fetchable(options, item);
        let Some(media) = options.media else {
            if fetchable {
                pass.notes
                    .push(Entry::new(item.post_id, &item.title, DRY_FETCH));
            } else {
                pass.skipped
                    .push(Entry::new(item.post_id, &item.title, NO_UPLOADS));
            }
            continue;
        };
        let attached = attached_file(item);
        if attached.is_empty() {
            if fetchable {
                pass.notes
                    .push(Entry::new(item.post_id, &item.title, DRY_FETCH));
            } else {
                pass.skipped.push(Entry::new(
                    item.post_id,
                    &item.title,
                    "the attachment has no _wp_attached_file, so there is no file to copy",
                ));
            }
            continue;
        }
        let mut relink = false;
        if let Some(local) =
            ledger::find(&mut *tx, SourceKind::Attachment, options.site, item.post_id).await?
        {
            if count(
                tx,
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
            Err(MediaSkip::Missing) if fetchable => {
                pass.notes
                    .push(Entry::new(item.post_id, &item.title, DRY_FETCH));
            }
            Err(reason) => pass.skipped.push(Entry::new(
                item.post_id,
                &item.title,
                format!("{attached}: {reason}"),
            )),
        }
    }
    Ok(pass)
}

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
async fn login_exists(tx: &mut Transaction, login: &str) -> Result<bool, RunError> {
    Ok(count(
        tx,
        "SELECT COUNT(*) FROM users WHERE name = ?",
        &[Value::from(login)],
    )
    .await?
        > 0)
}

async fn count(tx: &mut Transaction, sql: &str, params: &[Value]) -> Result<i64, RunError> {
    Ok(raw::fetch_scalar(&mut *tx, sql, params).await?)
}
