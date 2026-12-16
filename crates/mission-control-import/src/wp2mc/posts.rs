//! The posts pass (plan section 6, pass 5): posts and pages, in WXR order, with their terms and
//! post meta. Parents are linked after every post of the file exists. The ledger
//! (`wp2mc_import_map`) says which WordPress post became which local post, so a second run finds
//! them and adds nothing.
//!
//! Rulings, where the plan leaves a choice open (the WordPress Importer, `process_posts`,
//! `backfill_parents` and `process_post_meta`, is the source of truth):
//! - Statuses map one to one (`rules::post_status`). `auto-draft` is skipped and listed, as
//!   WordPress skips it.
//! - Only `post` and `page` are known types for now: there is no post type registry yet. Other
//!   types are skipped and listed. Attachments belong to the media pass and are counted here.
//! - Slugs are unique. A slug comes from `wp:post_name`, or from the title when that is empty,
//!   and is made unique with `unique_slug` (WordPress's rules, siblings for pages). WordPress
//!   keeps duplicate slugs on drafts; this pass does not, because the owner's rule is that slugs
//!   are unique. A trashed post's slug is also kept clear of every other post of its type, since
//!   `unique_slug` ignores trashed rows.
//! - A post whose parent is already known is created under it. A post whose parent comes later in
//!   the file is created at the top and linked in the backfill, after every post exists, with its
//!   slug made unique among its new siblings, as WordPress's `backfill_parents` does. A parent
//!   that is not in the file, or was skipped, leaves the post at the top, and is reported.
//! - An author login the map does not know is the importing admin, and is reported.
//! - Comments and sticky are not stored: they are counted.
//! - Post meta: `_edit_last` is remapped to the local user that the WXR author with that ID maps to
//!   (plan 3.1, `:1014-1020`); when that user is not in the file it is dropped and reported.
//!   `_thumbnail_id` is remapped to the local attachment the ledger holds; without one it is
//!   dropped and reported. Skipped keys (`rules::meta_rule`) are left out silently, as WordPress
//!   leaves them out.
//! - Terms are attached by taxonomy and slug. A term not found locally is reported. `nav_menu`
//!   waits for menus.
//! - Each post is one savepoint (`tx`). A post the database refuses is rolled back, listed as
//!   skipped, and the pass goes on. A lost connection stops the pass.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use mission_control_core::content::{
    NewPost, Post, PostStatus, Taxonomy, Term, make_slug, unique_slug_in,
};
use orbit_orm::{Database, Error, Model, Transaction, Value, raw};
use serde_json::json;

use crate::ledger::{self, LedgerError, SourceKind};
use crate::tx;
use crate::wp2mc::meta::{self, DecodedMeta};
use crate::wp2mc::rewrite::{self, Local, Rewritten, Targets};
use crate::wp2mc::rules::{self, MetaRule, RuleError, Status};
use crate::wxr::{Item, Meta, Wxr};

/// The post types this pass imports. Attachments are left to the media pass.
pub const KNOWN_TYPES: &[&str] = &["post", "page"];

/// WordPress's GMT date format in the export, such as `2026-05-01 10:00:00`.
const GMT_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Who authored the posts: the local user of each WXR login, and the importing admin, who takes
/// any post whose author is not in the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authors {
    /// Local user ID by WXR login.
    pub by_login: HashMap<String, i64>,
    /// The importing admin's user ID.
    pub admin: i64,
}

/// What the pass did. Counts are per post; the lists name the items with their reasons.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PostPass {
    /// Posts created.
    pub imported: usize,
    /// Posts the ledger already maps to an existing post. Not touched.
    pub already_imported: usize,
    /// Posts created again because the mapped post had been deleted.
    pub reimported: usize,
    /// Posts linked to a parent that came later in the file.
    pub parents_backfilled: usize,
    /// Attachments in the file, left to the media pass.
    pub attachments_left_to_media: usize,
    /// Comments in the imported posts, which are not stored.
    pub comments_dropped: usize,
    /// Posts marked sticky, which is not stored.
    pub sticky_dropped: usize,
    /// Posts not imported, with the reason.
    pub skipped: Vec<PostNote>,
    /// Posts left at the top because their parent is not in the file or was not imported.
    pub parent_missing: Vec<PostNote>,
    /// Posts whose author is not in the file, so the importing admin takes them.
    pub author_fallback: Vec<PostNote>,
    /// Meta rows that were not written, with the reason.
    pub dropped_meta: Vec<PostNote>,
    /// Terms the post is filed under that are not found locally.
    pub dropped_terms: Vec<PostNote>,
    /// Links in post content rewritten to the new site (`--rewrite-urls`).
    pub links_rewritten: usize,
    /// Links to the old site that have no new address, so they are left as they are
    /// (`--rewrite-urls`). Listed once per link and post.
    pub unknown_links: Vec<PostNote>,
}

/// Options of the posts pass that the command line sets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PostsOptions {
    /// Rewrite the links of post content that point to the old site (`--rewrite-urls`). Off by
    /// default.
    pub rewrite_urls: bool,
}

/// A post whose content had links with no target when it was written. Its links are rewritten
/// again, after every post of the file exists, from `original`.
struct Recheck {
    local_id: i64,
    source_id: i64,
    title: String,
    original: String,
    written: String,
}

/// One post in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostNote {
    /// The WordPress post ID.
    pub source_id: i64,
    /// The post's title, as the file has it.
    pub title: String,
    /// Why, in words the report prints.
    pub reason: String,
}

/// Why the pass stopped. Per-post refusals are not errors: they go in [`PostPass::skipped`].
#[derive(Debug)]
pub enum PostsError {
    /// The ledger could not be read or written.
    Ledger(LedgerError),
    /// The database refused a query.
    Database(Error),
}

impl From<LedgerError> for PostsError {
    fn from(err: LedgerError) -> Self {
        Self::Ledger(err)
    }
}

impl From<Error> for PostsError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl std::fmt::Display for PostsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => write!(f, "the database refused the posts: {e}"),
        }
    }
}

impl std::error::Error for PostsError {}

/// A post whose parent came later in the file: linked after every post exists.
struct Pending {
    local_id: i64,
    parent_source: i64,
    source_id: i64,
    title: String,
}

/// What an item becomes, once its fields are checked.
struct Plan {
    post_type: String,
    status: PostStatus,
    author_id: i64,
    /// The local user `_edit_last` names, when the file has that user.
    edit_last: Option<i64>,
    published_at: Option<NaiveDateTime>,
    modified_at: Option<NaiveDateTime>,
    menu_order: i32,
    password: Option<String>,
}

/// What one item did, once its writes are done.
enum Done {
    /// The ledger maps the item to a post that exists.
    Already,
    /// A post was written. `deferred_parent` is the WordPress parent to link later, if the parent
    /// was not settled yet.
    Written {
        local_id: i64,
        relink: bool,
        deferred_parent: Option<i64>,
    },
}

/// The lengths of the lists an item may append to, so a rolled-back item can be taken back out.
struct Mark {
    skipped: usize,
    parent_missing: usize,
    author_fallback: usize,
    dropped_meta: usize,
    dropped_terms: usize,
}

impl Mark {
    fn of(pass: &PostPass) -> Self {
        Self {
            skipped: pass.skipped.len(),
            parent_missing: pass.parent_missing.len(),
            author_fallback: pass.author_fallback.len(),
            dropped_meta: pass.dropped_meta.len(),
            dropped_terms: pass.dropped_terms.len(),
        }
    }

    fn restore(&self, pass: &mut PostPass) {
        pass.skipped.truncate(self.skipped);
        pass.parent_missing.truncate(self.parent_missing);
        pass.author_fallback.truncate(self.author_fallback);
        pass.dropped_meta.truncate(self.dropped_meta);
        pass.dropped_terms.truncate(self.dropped_terms);
    }
}

/// Imports the posts and pages of `wxr` for the site `site`, with `authors` as the author map, in
/// a transaction of its own.
///
/// # Errors
///
/// As [`import_posts_in`].
pub async fn import_posts(
    db: &Database,
    site: &str,
    wxr: &Wxr,
    authors: &Authors,
) -> Result<PostPass, PostsError> {
    db.transaction(async |tx| import_posts_in(tx, site, wxr, authors).await)
        .await
}

/// Imports the posts and pages of `wxr` for the site `site`, on the transaction `tx`. Each post is
/// one savepoint.
///
/// # Errors
///
/// The ledger or the database failed for a reason that stops the pass: a lost connection, a
/// deadlock, or a site address too long for the ledger. A post the database refuses is rolled back
/// and listed; the pass goes on.
pub async fn import_posts_in(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    authors: &Authors,
) -> Result<PostPass, PostsError> {
    import_posts_with_in(tx, site, wxr, authors, &PostsOptions::default()).await
}

/// [`import_posts`], with the options of the command line. See [`import_posts_with_in`].
///
/// # Errors
///
/// As [`import_posts_in`].
pub async fn import_posts_with(
    db: &Database,
    site: &str,
    wxr: &Wxr,
    authors: &Authors,
    options: &PostsOptions,
) -> Result<PostPass, PostsError> {
    let options = *options;
    db.transaction(async |tx| import_posts_with_in(tx, site, wxr, authors, &options).await)
        .await
}

/// [`import_posts_in`], with the options of the command line.
///
/// With `rewrite_urls`, the links of each post's content that point to the old site are rewritten
/// before the post is written, to the targets known then: the attachments' files and the posts of
/// earlier runs. A link whose target is not known yet (a post of this file, which is written later
/// or whose permalink is settled by the backfill) is left, and the post is listed for a second
/// pass, after the backfill, in the same transaction. A link with no target at all is left and
/// listed.
///
/// # Errors
///
/// As [`import_posts_in`].
pub async fn import_posts_with_in(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    authors: &Authors,
    options: &PostsOptions,
) -> Result<PostPass, PostsError> {
    let mut pass = PostPass::default();
    let local = if options.rewrite_urls {
        Some(rewrite::local_in(tx).await?)
    } else {
        None
    };
    // The targets known before this run writes a post: the attachments' files, and the posts that
    // earlier runs imported.
    let known = match &local {
        Some(local) => {
            let mut targets = rewrite::file_targets_in(tx, site, wxr, local).await?;
            targets.extend(rewrite::post_targets_in(tx, site, wxr, local).await?);
            targets
        }
        None => Targets::new(),
    };
    let mut recheck: Vec<Recheck> = Vec::new();
    // WordPress author ID to login, for `_edit_last`.
    let wp_logins: HashMap<i64, String> = wxr
        .authors
        .iter()
        .map(|a| (a.author_id, a.login.clone()))
        .collect();
    // WordPress post ID to the local ID, for posts this run has settled.
    let mut settled: HashMap<i64, i64> = HashMap::new();
    let mut pending: Vec<Pending> = Vec::new();

    for item in &wxr.items {
        if item.post_type == "attachment" {
            pass.attachments_left_to_media += 1;
            continue;
        }
        let mark = Mark::of(&pass);
        let plan = match plan(item, authors, &wp_logins, &mut pass) {
            Ok(plan) => plan,
            Err(reason) => {
                pass.skipped.push(note(item, reason));
                continue;
            }
        };

        let rewritten: Option<Rewritten> = local
            .as_ref()
            .map(|_| rewrite::rewrite_links(&item.content, site, &known));
        let content = rewritten
            .as_ref()
            .map_or(item.content.as_str(), |r| r.content.as_str());

        tx::begin_item(tx).await?;
        match import_item(tx, site, item, content, &plan, &settled, &mut pass).await {
            Ok(done) => {
                tx::finish_item(tx).await?;
                match done {
                    Done::Already => pass.already_imported += 1,
                    Done::Written {
                        local_id,
                        relink,
                        deferred_parent,
                    } => {
                        if relink {
                            pass.reimported += 1;
                        } else {
                            pass.imported += 1;
                        }
                        pass.comments_dropped += item.comment_count;
                        pass.sticky_dropped += usize::from(item.is_sticky);
                        if let Some(r) = rewritten {
                            if r.unknown.is_empty() {
                                pass.links_rewritten += r.rewritten;
                            } else {
                                recheck.push(Recheck {
                                    local_id,
                                    source_id: item.post_id,
                                    title: item.title.clone(),
                                    original: item.content.clone(),
                                    written: r.content,
                                });
                            }
                        }
                        settled.insert(item.post_id, local_id);
                        if let Some(parent_source) = deferred_parent {
                            pending.push(Pending {
                                local_id,
                                parent_source,
                                source_id: item.post_id,
                                title: item.title.clone(),
                            });
                        }
                    }
                }
            }
            Err(err) if refuses_post(&err) => {
                tx::abandon_item(tx).await?;
                mark.restore(&mut pass);
                pass.skipped.push(note(
                    item,
                    format!("the database refused this post, so it was rolled back: {err}"),
                ));
            }
            Err(err) => return Err(err),
        }
    }

    backfill_parents(tx, site, pending, &settled, &mut pass).await?;
    if let Some(local) = &local
        && !recheck.is_empty()
    {
        recheck_links(tx, site, wxr, local, recheck, &mut pass).await?;
    }
    Ok(pass)
}

/// The second pass of `--rewrite-urls`: after the backfill, every post of the file has its final
/// address. Each post listed in `recheck` is rewritten again from its original content, with the
/// targets of the whole file, and written again if its content changed. Links that still have no
/// target are listed. Each post is one savepoint; a post the database refuses keeps its first
/// content and is listed.
async fn recheck_links(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    local: &Local,
    recheck: Vec<Recheck>,
    pass: &mut PostPass,
) -> Result<(), PostsError> {
    let mut targets = rewrite::file_targets_in(tx, site, wxr, local).await?;
    targets.extend(rewrite::post_targets_in(tx, site, wxr, local).await?);
    for r in recheck {
        let rewritten = rewrite::rewrite_links(&r.original, site, &targets);
        for url in &rewritten.unknown {
            pass.unknown_links.push(PostNote {
                source_id: r.source_id,
                title: r.title.clone(),
                reason: format!(
                    "link {url} has no new address in this import, so it is left as it is"
                ),
            });
        }
        if rewritten.content == r.written {
            pass.links_rewritten += rewritten.rewritten;
            continue;
        }
        tx::begin_item(tx).await?;
        let updated = raw::execute(
            &mut *tx,
            "UPDATE posts SET content = ? WHERE id = ?",
            &[
                Value::from(rewritten.content.as_str()),
                Value::Int(r.local_id),
            ],
        )
        .await;
        match updated {
            Ok(_) => {
                tx::finish_item(tx).await?;
                pass.links_rewritten += rewritten.rewritten;
            }
            Err(err) if !tx::stops_run(&err) => {
                tx::abandon_item(tx).await?;
                pass.unknown_links.push(PostNote {
                    source_id: r.source_id,
                    title: r.title,
                    reason: format!(
                        "the links could not be rewritten, so the post keeps its first content: {err}"
                    ),
                });
            }
            Err(err) => return Err(PostsError::Database(err)),
        }
    }
    Ok(())
}

/// Whether a post's error refuses only that post. A lost connection, or a ledger failure, stops
/// the pass.
fn refuses_post(err: &PostsError) -> bool {
    match err {
        PostsError::Database(e) | PostsError::Ledger(LedgerError::Database(e)) => !tx::stops_run(e),
        PostsError::Ledger(_) => false,
    }
}

/// Writes one post with its dates, terms and meta, and records its mapping, inside the item's
/// savepoint.
async fn import_item(
    tx: &mut Transaction,
    site: &str,
    item: &Item,
    content: &str,
    plan: &Plan,
    settled: &HashMap<i64, i64>,
    pass: &mut PostPass,
) -> Result<Done, PostsError> {
    let relink = match ledger::find(&mut *tx, SourceKind::Post, site, item.post_id).await? {
        Some(local_id) => {
            if post_row_exists(tx, local_id).await? {
                return Ok(Done::Already);
            }
            // The mapped row was deleted: import again, and point the mapping at the new row.
            true
        }
        None => false,
    };

    // A parent not settled yet is linked in the backfill, once every post exists.
    let mut deferred_parent = None;
    let parent = match item.post_parent {
        0 => None,
        source => match parent_local(tx, site, settled, source).await? {
            Some(id) => Some(id),
            None => {
                deferred_parent = Some(source);
                None
            }
        },
    };

    let post = create_post(tx, item, content, plan, parent).await?;
    settle(tx, site, item, &post, plan, relink, pass).await?;
    Ok(Done::Written {
        local_id: post.id,
        relink,
        deferred_parent,
    })
}

/// Checks the item's type, status, dates, order and author. The reason of a refusal is what the
/// report prints. An unknown author is reported in `pass` and taken by the admin.
fn plan(
    item: &Item,
    authors: &Authors,
    wp_logins: &HashMap<i64, String>,
    pass: &mut PostPass,
) -> Result<Plan, String> {
    rules::post_type(&item.post_type, KNOWN_TYPES).map_err(|e| e.to_string())?;
    let status = match rules::post_status(&item.status).map_err(|e| e.to_string())? {
        Status::Publish => PostStatus::Publish,
        Status::Draft => PostStatus::Draft,
        Status::Pending => PostStatus::Pending,
        Status::Private => PostStatus::Private,
        Status::Future => PostStatus::Future,
        Status::Trash => PostStatus::Trash,
        Status::Inherit => PostStatus::Inherit,
    };
    let published_at = gmt(&item.post_date_gmt).map_err(|e| e.to_string())?;
    let modified_at = gmt(&item.post_modified_gmt).map_err(|e| e.to_string())?;
    let menu_order = i32::try_from(item.menu_order)
        .map_err(|_| format!("menu order {} is out of range", item.menu_order))?;

    let author_id = if item.creator.is_empty() {
        authors.admin
    } else if let Some(id) = authors.by_login.get(&item.creator) {
        *id
    } else {
        pass.author_fallback.push(note(
            item,
            format!(
                "author {:?} is not in the file; imported under the importing admin",
                item.creator
            ),
        ));
        authors.admin
    };

    Ok(Plan {
        post_type: item.post_type.clone(),
        status,
        author_id,
        edit_last: edit_last_user(item, authors, wp_logins),
        published_at,
        modified_at,
        menu_order,
        password: (!item.post_password.is_empty()).then(|| item.post_password.clone()),
    })
}

/// The local user the item's `_edit_last` names: the WXR author with that ID, found by its login.
/// `None` when the value is not an ID, or the file has no such author.
fn edit_last_user(item: &Item, authors: &Authors, wp_logins: &HashMap<i64, String>) -> Option<i64> {
    let value = item.meta.iter().find(|m| m.key == "_edit_last")?;
    let source_id: i64 = value.value.trim().parse().ok()?;
    let login = wp_logins.get(&source_id)?;
    authors.by_login.get(login).copied()
}

/// A WordPress GMT date. `0000-00-00 00:00:00` and an empty value are no date.
fn gmt(text: &str) -> Result<Option<NaiveDateTime>, RuleError> {
    if text.is_empty() || text.starts_with("0000-00-00") {
        return Ok(None);
    }
    NaiveDateTime::parse_from_str(text, GMT_FORMAT)
        .map(Some)
        .map_err(|_| RuleError::PostDateInvalid(text.to_owned()))
}

/// The local ID of the post with WordPress ID `source_id`: settled in this run, or mapped by an
/// earlier one.
async fn parent_local(
    tx: &mut Transaction,
    site: &str,
    settled: &HashMap<i64, i64>,
    source_id: i64,
) -> Result<Option<i64>, PostsError> {
    if let Some(id) = settled.get(&source_id) {
        return Ok(Some(*id));
    }
    Ok(ledger::find(&mut *tx, SourceKind::Post, site, source_id).await?)
}

/// Creates the post for `item` under `parent`, with its slug made unique.
async fn create_post(
    tx: &mut Transaction,
    item: &Item,
    content: &str,
    plan: &Plan,
    parent: Option<i64>,
) -> Result<Post, Error> {
    let base = slug_base(item);
    let slug = free_slug(
        tx,
        &plan.post_type,
        parent,
        &base,
        plan.status == PostStatus::Trash,
        None,
    )
    .await?;
    Post::create_with_steps_in(
        tx,
        NewPost {
            author_id: plan.author_id,
            post_type: plan.post_type.clone(),
            status: plan.status,
            title: item.title.clone(),
            slug,
            content: content.to_owned(),
            excerpt: item.excerpt.clone(),
            parent_id: parent,
            menu_order: plan.menu_order,
            published_at: plan.published_at,
            password: plan.password.clone(),
            mime_type: String::new(),
        },
    )
    .await
}

/// What the slug is made from: `wp:post_name`, or the title when that is empty.
fn slug_base(item: &Item) -> String {
    let from = if item.post_name.is_empty() {
        &item.title
    } else {
        &item.post_name
    };
    make_slug(from)
}

/// A slug for `base` that no post of `post_type` has, under `parent`. `unique_slug` gives the
/// WordPress choice. A trashed post's slug is also checked against every post of the type, since
/// `unique_slug` ignores trashed rows; a live post's slug is checked against trashed rows only.
/// `exclude` is the post being changed, whose own slug does not count. An empty base stays empty,
/// as a draft may have no slug.
async fn free_slug(
    tx: &mut Transaction,
    post_type: &str,
    parent: Option<i64>,
    base: &str,
    trashed: bool,
    exclude: Option<i64>,
) -> Result<String, Error> {
    if base.is_empty() {
        return Ok(String::new());
    }
    let mut candidate = unique_slug_in(tx, post_type, parent, base, exclude).await?;
    let mut n = 2;
    while slug_taken(tx, post_type, &candidate, trashed, exclude).await? {
        let next = format!("{base}-{n}");
        candidate = unique_slug_in(tx, post_type, parent, &next, exclude).await?;
        n += 1;
    }
    Ok(candidate)
}

/// Whether a post of `post_type` other than `exclude` has `slug`: any post when `trashed`, or a
/// trashed one otherwise.
async fn slug_taken(
    tx: &mut Transaction,
    post_type: &str,
    slug: &str,
    trashed: bool,
    exclude: Option<i64>,
) -> Result<bool, Error> {
    let trash_only = if trashed { "" } else { " AND status = 'trash'" };
    let (sql, params) = match exclude {
        Some(id) => (
            format!(
                "SELECT COUNT(*) FROM posts WHERE post_type = ? AND slug = ? AND id <> ?{trash_only}"
            ),
            vec![Value::from(post_type), Value::from(slug), Value::Int(id)],
        ),
        None => (
            format!("SELECT COUNT(*) FROM posts WHERE post_type = ? AND slug = ?{trash_only}"),
            vec![Value::from(post_type), Value::from(slug)],
        ),
    };
    let row: Option<(i64,)> = raw::fetch_optional(&mut *tx, &sql, &params).await?;
    Ok(row.is_some_and(|(n,)| n > 0))
}

/// Writes the post's dates, terms and meta, and records its mapping, inside the item's savepoint.
async fn settle(
    tx: &mut Transaction,
    site: &str,
    item: &Item,
    post: &Post,
    plan: &Plan,
    relink: bool,
    pass: &mut PostPass,
) -> Result<(), PostsError> {
    if let Some(modified) = plan.modified_at {
        raw::execute(
            &mut *tx,
            "UPDATE posts SET modified_at = ? WHERE id = ?",
            &[Value::DateTime(modified), Value::Int(post.id)],
        )
        .await?;
    }
    attach_terms(tx, item, post, pass).await?;
    let rows = meta_rows(tx, site, item, plan.edit_last, pass).await?;
    for row in &rows {
        add_post_meta(tx, post.id, &row.key, &row.json).await?;
    }
    if relink {
        ledger::relink(&mut *tx, SourceKind::Post, site, item.post_id, post.id).await?;
    } else {
        ledger::record(&mut *tx, SourceKind::Post, site, item.post_id, post.id).await?;
    }
    Ok(())
}

/// Attaches the post to the terms it is filed under, one taxonomy at a time. A term that is not
/// found locally is reported. `nav_menu` terms wait for menus.
async fn attach_terms(
    tx: &mut Transaction,
    item: &Item,
    post: &Post,
    pass: &mut PostPass,
) -> Result<(), PostsError> {
    let mut by_taxonomy: Vec<(String, Vec<i64>)> = Vec::new();
    for term in &item.terms {
        if term.domain == Taxonomy::NAV_MENU.name {
            continue;
        }
        let taxonomy = taxonomy_of(&term.domain);
        match Term::find_by_slug_in(tx, &taxonomy, &term.nicename).await? {
            Some(found) => push_term(&mut by_taxonomy, &term.domain, found.term_taxonomy_id),
            None => pass.dropped_terms.push(note(
                item,
                format!(
                    "term {:?} in {:?} is not found locally",
                    term.nicename, term.domain
                ),
            )),
        }
    }
    for (name, ids) in &by_taxonomy {
        post.attach_terms_in(tx, &taxonomy_of(name), ids).await?;
    }
    Ok(())
}

/// Adds `id` to the taxonomy's list, in order of first appearance.
fn push_term(by_taxonomy: &mut Vec<(String, Vec<i64>)>, name: &str, id: i64) {
    match by_taxonomy.iter().position(|(n, _)| n == name) {
        Some(i) => by_taxonomy[i].1.push(id),
        None => by_taxonomy.push((name.to_owned(), vec![id])),
    }
}

/// The taxonomy named `name`: a built-in one, or a custom one on posts.
fn taxonomy_of(name: &str) -> Taxonomy {
    Taxonomy::builtin(name).unwrap_or_else(|| Taxonomy::new(name, false, vec!["post".to_owned()]))
}

/// The meta rows to write, in order. Skipped keys are left out; `_edit_last` and an unmapped
/// `_thumbnail_id` are reported. Values that cannot be stored are reported by [`meta::decode_meta`].
async fn meta_rows(
    tx: &mut Transaction,
    site: &str,
    item: &Item,
    edit_last: Option<i64>,
    pass: &mut PostPass,
) -> Result<Vec<DecodedMeta>, PostsError> {
    let mut kept: Vec<Meta> = Vec::new();
    let mut remapped: Vec<DecodedMeta> = Vec::new();
    for row in &item.meta {
        match rules::meta_rule(&row.key) {
            MetaRule::Skip => {}
            MetaRule::EditLast => match edit_last {
                Some(local) => remapped.push(DecodedMeta {
                    key: row.key.clone(),
                    value: json!(local),
                    json: local.to_string(),
                }),
                None => pass.dropped_meta.push(note(
                    item,
                    format!(
                        "meta {:?}: the editing user is not in the file, so it is not kept",
                        row.key
                    ),
                )),
            },
            MetaRule::ThumbnailId => match remap_thumbnail(tx, site, &row.value).await? {
                Ok(local) => remapped.push(DecodedMeta {
                    key: row.key.clone(),
                    value: json!(local),
                    json: local.to_string(),
                }),
                Err(why) => pass
                    .dropped_meta
                    .push(note(item, format!("meta {:?}: {why}", row.key))),
            },
            MetaRule::Copy => kept.push(row.clone()),
        }
    }
    let (mut rows, dropped) = meta::decode_meta(&kept);
    for d in dropped {
        pass.dropped_meta
            .push(note(item, format!("meta {:?}: {}", d.key, d.reason)));
    }
    rows.extend(remapped);
    Ok(rows)
}

/// The local attachment a WordPress `_thumbnail_id` names, from the ledger. `Err` is the reason
/// the value is dropped.
async fn remap_thumbnail(
    tx: &mut Transaction,
    site: &str,
    value: &str,
) -> Result<Result<i64, String>, PostsError> {
    let Ok(source_id) = value.trim().parse::<i64>() else {
        return Ok(Err(format!("the attachment ID {value:?} is not a number")));
    };
    match ledger::find(&mut *tx, SourceKind::Attachment, site, source_id).await? {
        Some(local) => Ok(Ok(local)),
        None => Ok(Err(format!(
            "the featured image (attachment {source_id}) is not imported"
        ))),
    }
}

/// Links every post whose parent came later in the file, after every post exists. A parent that
/// is still unknown leaves the post at the top, and is reported. A linked post's slug is made
/// unique among its new siblings. Each link is its own savepoint: one the database refuses is
/// rolled back and reported, and the rest are linked.
async fn backfill_parents(
    tx: &mut Transaction,
    site: &str,
    pending: Vec<Pending>,
    settled: &HashMap<i64, i64>,
    pass: &mut PostPass,
) -> Result<(), PostsError> {
    for p in pending {
        let Some(parent_id) = parent_local(tx, site, settled, p.parent_source).await? else {
            pass.parent_missing.push(PostNote {
                source_id: p.source_id,
                title: p.title,
                reason: format!(
                    "parent {} is not in the file or was not imported; left at the top",
                    p.parent_source
                ),
            });
            continue;
        };
        tx::begin_item(tx).await?;
        match link_parent(tx, p.local_id, parent_id).await {
            Ok(linked) => {
                tx::finish_item(tx).await?;
                if linked {
                    pass.parents_backfilled += 1;
                }
            }
            Err(err) if refuses_post(&err) => {
                tx::abandon_item(tx).await?;
                pass.parent_missing.push(PostNote {
                    source_id: p.source_id,
                    title: p.title,
                    reason: format!(
                        "the post was imported but could not be linked to its parent, so it was left at the top: {err}"
                    ),
                });
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Sets the parent of local post `local_id` and makes its slug unique among its new siblings.
/// `false` when the post is gone.
async fn link_parent(
    tx: &mut Transaction,
    local_id: i64,
    parent_id: i64,
) -> Result<bool, PostsError> {
    let Some(post) = Post::query().find(&mut *tx, local_id).await? else {
        return Ok(false);
    };
    let slug = free_slug(
        tx,
        &post.post_type,
        Some(parent_id),
        &post.slug,
        post.status == PostStatus::Trash,
        Some(post.id),
    )
    .await?;
    raw::execute(
        &mut *tx,
        "UPDATE posts SET parent_id = ?, slug = ? WHERE id = ?",
        &[
            Value::Int(parent_id),
            Value::from(slug.as_str()),
            Value::Int(post.id),
        ],
    )
    .await?;
    Ok(true)
}

/// Adds one post meta row. A key may repeat: each call adds a row, as WordPress's `add_post_meta`
/// does.
async fn add_post_meta(
    tx: &mut Transaction,
    post_id: i64,
    key: &str,
    json: &str,
) -> Result<(), Error> {
    raw::execute(
        &mut *tx,
        "INSERT INTO post_meta (post_id, meta_key, meta_value) VALUES (?, ?, ?)",
        &[Value::Int(post_id), Value::from(key), Value::from(json)],
    )
    .await?;
    Ok(())
}

/// Whether a `posts` row with this id is still there.
async fn post_row_exists(tx: &mut Transaction, id: i64) -> Result<bool, Error> {
    let row: Option<(i64,)> = raw::fetch_optional(
        &mut *tx,
        "SELECT id FROM posts WHERE id = ?",
        &[Value::Int(id)],
    )
    .await?;
    Ok(row.is_some())
}

fn note(item: &Item, reason: String) -> PostNote {
    PostNote {
        source_id: item.post_id,
        title: item.title.clone(),
        reason,
    }
}
