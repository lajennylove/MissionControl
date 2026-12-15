//! The terms pass (plan section 6, pass 2): categories, tags and custom terms, parents before
//! children, each with its meta. The ledger (`wp2mc_import_map`) says which WordPress term became
//! which local term, so a second run finds them and adds nothing.
//!
//! Rulings, where the plan leaves a choice open (the WordPress Importer, `process_categories`,
//! `process_tags` and `process_terms`, is the source of truth):
//! - A term whose slug already exists in its taxonomy is mapped to that term, not duplicated
//!   (`term_exists`).
//! - Parents are created first, whatever order the file lists them in. WordPress finds a parent
//!   by slug when it is created and gives a child with no parent found at the top; this pass
//!   makes the parent exist first, so a child keeps it.
//! - A parent not in the file and not present locally leaves the term at the top, and is reported.
//! - A custom taxonomy is hierarchical when one of its terms has a parent in the file, and gets
//!   the `post` object type. The file says neither, and a flat taxonomy would refuse a parent.
//! - `nav_menu` terms wait for menus (plan 9.4) and are skipped and reported.
//! - Term meta: every row with a key is written, as WordPress's `process_termmeta` does. The
//!   post skip list (`rules::meta_rule`) does not apply to terms.
//! - Each term is one item: it runs in its own savepoint (`tx`). A term the database refuses is
//!   rolled back, listed as skipped, and the pass goes on. A lost connection stops the pass.

use std::collections::HashMap;

use mission_control_core::content::{NewTerm, Taxonomy, Term, TermError};
use orbit_orm::{Database, Error, Transaction, Value, raw};

use crate::ledger::{self, LedgerError, SourceKind};
use crate::tx;
use crate::wp2mc::meta::{self, DecodedMeta};
use crate::wxr::{Meta, Wxr};

/// What the pass did. Counts are per term; `skipped`, `parent_missing` and `dropped_meta` list
/// the items with their reasons.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TermPass {
    /// Terms created.
    pub imported: usize,
    /// Terms the ledger already maps to an existing term. Not touched.
    pub already_imported: usize,
    /// Terms mapped to an existing term with the same slug. Not changed.
    pub mapped_existing: usize,
    /// Terms created again because the mapped term had been deleted.
    pub reimported: usize,
    /// Terms not imported, with the reason.
    pub skipped: Vec<TermNote>,
    /// Terms imported at the top because their parent is not in the file or locally.
    pub parent_missing: Vec<TermNote>,
    /// Meta rows that were not written, with the reason.
    pub dropped_meta: Vec<TermNote>,
}

/// One term in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermNote {
    /// The WordPress term ID.
    pub source_id: i64,
    /// The term's name, as the file has it.
    pub name: String,
    /// Why, in words the report prints.
    pub reason: String,
}

/// Why the pass stopped. Per-term refusals are not errors: they go in [`TermPass::skipped`].
#[derive(Debug)]
pub enum TermsError {
    /// The ledger could not be read or written.
    Ledger(LedgerError),
    /// The database refused a query.
    Database(Error),
}

impl From<LedgerError> for TermsError {
    fn from(err: LedgerError) -> Self {
        Self::Ledger(err)
    }
}

impl From<Error> for TermsError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl std::fmt::Display for TermsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => write!(f, "the database refused the terms: {e}"),
        }
    }
}

impl std::error::Error for TermsError {}

/// One WXR term, in the shape the pass works with.
struct Item<'a> {
    source_id: i64,
    slug: &'a str,
    parent: Option<&'a str>,
    name: &'a str,
    description: &'a str,
    meta: &'a [Meta],
}

/// The terms of one taxonomy, in the order the file gives them.
struct Group<'a> {
    taxonomy: Taxonomy,
    items: Vec<Item<'a>>,
}

/// What one item did, once its writes are done.
enum Outcome {
    /// The item's writes were refused before a term existed; the reason is in `skipped`.
    Refused,
    /// The ledger maps the item to a term that exists.
    Already(i64),
    /// The item was mapped to an existing term with the same slug.
    Mapped(i64),
    /// A new term was created.
    Imported(i64),
    /// A new term was created because the mapped one had been deleted.
    Reimported(i64),
}

/// The lengths of the lists an item may append to, so a rolled-back item can be taken back out.
struct Mark {
    skipped: usize,
    parent_missing: usize,
    dropped_meta: usize,
}

impl Mark {
    fn of(pass: &TermPass) -> Self {
        Self {
            skipped: pass.skipped.len(),
            parent_missing: pass.parent_missing.len(),
            dropped_meta: pass.dropped_meta.len(),
        }
    }

    fn restore(&self, pass: &mut TermPass) {
        pass.skipped.truncate(self.skipped);
        pass.parent_missing.truncate(self.parent_missing);
        pass.dropped_meta.truncate(self.dropped_meta);
    }
}

/// Imports the categories, tags and custom terms of `wxr` for the site `site`, in a transaction of
/// its own.
///
/// # Errors
///
/// The ledger or the database failed in a way that stops the pass. See [`import_terms_in`].
pub async fn import_terms(db: &Database, site: &str, wxr: &Wxr) -> Result<TermPass, TermsError> {
    db.transaction(async |tx| import_terms_in(tx, site, wxr).await)
        .await
}

/// Imports the categories, tags and custom terms of `wxr` for the site `site`, on the transaction
/// `tx`. Each term is one savepoint.
///
/// Categories come first, then tags, then each custom taxonomy in the order the file first names
/// it. Within a taxonomy, parents come before children.
///
/// # Errors
///
/// The ledger or the database failed for a reason that stops the pass: a lost connection, a
/// deadlock, or a site address too long for the ledger. A term the database refuses is rolled
/// back and listed; the pass goes on.
pub async fn import_terms_in(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
) -> Result<TermPass, TermsError> {
    let mut pass = TermPass::default();
    for group in groups(wxr, &mut pass) {
        import_group(tx, site, group, &mut pass).await?;
    }
    Ok(pass)
}

/// The groups in pass order, and the terms of `nav_menu`, which are skipped here.
fn groups<'a>(wxr: &'a Wxr, pass: &mut TermPass) -> Vec<Group<'a>> {
    let mut groups = vec![Group {
        taxonomy: Taxonomy::CATEGORY,
        items: wxr
            .categories
            .iter()
            .map(|c| Item {
                source_id: c.term_id,
                slug: &c.nicename,
                parent: non_empty(&c.parent),
                name: &c.name,
                description: &c.description,
                meta: &c.meta,
            })
            .collect(),
    }];
    groups.push(Group {
        taxonomy: Taxonomy::POST_TAG,
        items: wxr
            .tags
            .iter()
            .map(|t| Item {
                source_id: t.term_id,
                slug: &t.slug,
                parent: None,
                name: &t.name,
                description: &t.description,
                meta: &t.meta,
            })
            .collect(),
    });

    let mut custom: Vec<Group<'a>> = Vec::new();
    for term in &wxr.terms {
        if term.taxonomy == Taxonomy::NAV_MENU.name {
            pass.skipped.push(TermNote {
                source_id: term.term_id,
                name: term.name.clone(),
                reason: "menus are not imported yet (menu items wait for menus)".to_owned(),
            });
            continue;
        }
        let item = Item {
            source_id: term.term_id,
            slug: &term.slug,
            parent: non_empty(&term.parent),
            name: &term.name,
            description: &term.description,
            meta: &term.meta,
        };
        match custom.iter_mut().find(|g| g.taxonomy.name == term.taxonomy) {
            Some(group) => group.items.push(item),
            None => custom.push(Group {
                taxonomy: Taxonomy::new(term.taxonomy.clone(), false, vec!["post".to_owned()]),
                items: vec![item],
            }),
        }
    }
    for group in &mut custom {
        group.taxonomy.hierarchical = group.items.iter().any(|i| i.parent.is_some());
    }
    groups.extend(custom);
    groups
}

fn non_empty(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// Imports one taxonomy's terms, parents first. Each term is one savepoint.
async fn import_group(
    tx: &mut Transaction,
    site: &str,
    group: Group<'_>,
    pass: &mut TermPass,
) -> Result<(), TermsError> {
    // Each WXR term by its slug, and the local `term_id` it became, filled as terms are settled.
    let mut local: HashMap<&str, i64> = HashMap::new();
    let slugs: Vec<&str> = group.items.iter().map(|i| i.slug).collect();
    let parents: Vec<Option<&str>> = group.items.iter().map(|i| i.parent).collect();
    for index in parents_first(&slugs, &parents) {
        let item = &group.items[index];
        let mark = Mark::of(pass);
        tx::begin_item(tx).await?;
        match import_item(tx, site, item, &group.taxonomy, &local, pass).await {
            Ok(outcome) => {
                tx::finish_item(tx).await?;
                match outcome {
                    Outcome::Refused => {}
                    Outcome::Already(id) => {
                        pass.already_imported += 1;
                        local.insert(item.slug, id);
                    }
                    Outcome::Mapped(id) => {
                        pass.mapped_existing += 1;
                        local.insert(item.slug, id);
                    }
                    Outcome::Imported(id) => {
                        pass.imported += 1;
                        local.insert(item.slug, id);
                    }
                    Outcome::Reimported(id) => {
                        pass.reimported += 1;
                        local.insert(item.slug, id);
                    }
                }
            }
            Err(err) if refuses_item(&err) => {
                tx::abandon_item(tx).await?;
                mark.restore(pass);
                pass.skipped.push(TermNote {
                    source_id: item.source_id,
                    name: item.name.to_owned(),
                    reason: format!("the database refused this term, so it was rolled back: {err}"),
                });
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Whether an item's error refuses only that item. The ledger's site-length check and a lost
/// connection stop the run; so does any error the database raises for the whole transaction.
fn refuses_item(err: &TermsError) -> bool {
    match err {
        TermsError::Database(e) | TermsError::Ledger(LedgerError::Database(e)) => !tx::stops_run(e),
        TermsError::Ledger(_) => false,
    }
}

/// Writes one term and its meta, and records its mapping, inside the item's savepoint.
async fn import_item(
    tx: &mut Transaction,
    site: &str,
    item: &Item<'_>,
    taxonomy: &Taxonomy,
    local: &HashMap<&str, i64>,
    pass: &mut TermPass,
) -> Result<Outcome, TermsError> {
    if let Some(local_id) = ledger::find(&mut *tx, SourceKind::Term, site, item.source_id).await? {
        if term_row_exists(tx, local_id).await? {
            return Ok(Outcome::Already(local_id));
        }
        // The mapped row was deleted: import again, and point the mapping at the new row.
        let Some(term) = create_term(tx, taxonomy, item, local, pass).await? else {
            return Ok(Outcome::Refused);
        };
        settle(tx, site, item, &term, pass, true).await?;
        return Ok(Outcome::Reimported(term.term_id));
    }

    if let Some(existing) = Term::find_by_slug_in(tx, taxonomy, item.slug).await? {
        map(tx, site, item.source_id, existing.term_id, false).await?;
        return Ok(Outcome::Mapped(existing.term_id));
    }

    let Some(term) = create_term(tx, taxonomy, item, local, pass).await? else {
        return Ok(Outcome::Refused);
    };
    settle(tx, site, item, &term, pass, false).await?;
    Ok(Outcome::Imported(term.term_id))
}

/// Creates the term for `item`, with its parent resolved. `None` when the term was refused; the
/// refusal is in `pass.skipped`.
async fn create_term(
    tx: &mut Transaction,
    taxonomy: &Taxonomy,
    item: &Item<'_>,
    local: &HashMap<&str, i64>,
    pass: &mut TermPass,
) -> Result<Option<Term>, TermsError> {
    let parent_id = match item.parent {
        None => None,
        Some(parent) => match local.get(parent) {
            Some(id) => Some(*id),
            None => match Term::find_by_slug_in(tx, taxonomy, parent).await? {
                Some(found) => Some(found.term_id),
                None => {
                    pass.parent_missing.push(TermNote {
                        source_id: item.source_id,
                        name: item.name.to_owned(),
                        reason: format!(
                            "parent {parent:?} is not in the file; imported at the top"
                        ),
                    });
                    None
                }
            },
        },
    };
    let new = NewTerm {
        name: item.name.to_owned(),
        slug: item.slug.to_owned(),
        description: item.description.to_owned(),
        parent_id,
    };
    match Term::create_in(tx, taxonomy, new).await {
        Ok(term) => Ok(Some(term)),
        Err(TermError::Database(e)) => Err(e.into()),
        Err(other) => {
            pass.skipped.push(TermNote {
                source_id: item.source_id,
                name: item.name.to_owned(),
                reason: other.to_string(),
            });
            Ok(None)
        }
    }
}

/// Writes the meta of a created term and records its mapping. The caller rolls the item back when
/// this fails.
async fn settle(
    tx: &mut Transaction,
    site: &str,
    item: &Item<'_>,
    term: &Term,
    pass: &mut TermPass,
    relink: bool,
) -> Result<(), TermsError> {
    let (rows, dropped) = meta::decode_meta(item.meta);
    for note in dropped {
        pass.dropped_meta.push(TermNote {
            source_id: item.source_id,
            name: item.name.to_owned(),
            reason: format!("meta {:?}: {}", note.key, note.reason),
        });
    }
    write_meta(tx, term.term_id, &rows).await?;
    map(tx, site, item.source_id, term.term_id, relink).await
}

/// Records that WordPress term `source_id` became local term `local_id`; with `relink`, the
/// existing mapping is changed instead, because its row was deleted.
async fn map(
    tx: &mut Transaction,
    site: &str,
    source_id: i64,
    local_id: i64,
    relink: bool,
) -> Result<(), TermsError> {
    if relink {
        ledger::relink(&mut *tx, SourceKind::Term, site, source_id, local_id).await?;
    } else {
        ledger::record(&mut *tx, SourceKind::Term, site, source_id, local_id).await?;
    }
    Ok(())
}

async fn write_meta(
    tx: &mut Transaction,
    term_id: i64,
    rows: &[DecodedMeta],
) -> Result<(), TermsError> {
    for row in rows {
        meta::add_term_meta(&mut *tx, term_id, &row.key, &row.json).await?;
    }
    Ok(())
}

/// Whether a `terms` row with this id is still there.
async fn term_row_exists(tx: &mut Transaction, id: i64) -> Result<bool, Error> {
    let row: Option<(i64,)> = raw::fetch_optional(
        &mut *tx,
        "SELECT id FROM terms WHERE id = ?",
        &[Value::Int(id)],
    )
    .await?;
    Ok(row.is_some())
}

/// The order to create terms in: each term after its parent, by index into `slugs`. A parent is
/// found by slug within the taxonomy; a term whose parent is absent, or whose parents form a
/// loop, comes where the walk reaches it. Every index appears once.
fn parents_first(slugs: &[&str], parents: &[Option<&str>]) -> Vec<usize> {
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, slug) in slugs.iter().enumerate() {
        index.entry(slug).or_insert(i);
    }
    // 0: not reached, 1: on the walk, 2: placed.
    let mut state = vec![0u8; slugs.len()];
    let mut order = Vec::with_capacity(slugs.len());
    for start in 0..slugs.len() {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, false)];
        while let Some((i, placed)) = stack.pop() {
            if placed {
                state[i] = 2;
                order.push(i);
                continue;
            }
            if state[i] != 0 {
                continue;
            }
            state[i] = 1;
            stack.push((i, true));
            if let Some(&p) = parents[i].and_then(|parent| index.get(parent))
                && state[p] == 0
            {
                stack.push((p, false));
            }
        }
    }
    order
}
