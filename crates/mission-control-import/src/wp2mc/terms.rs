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

use std::collections::HashMap;

use mission_control_core::content::{NewTerm, Taxonomy, Term, TermError};
use orbit_orm::{Database, Error, Value, raw};

use crate::ledger::{self, LedgerError, SourceKind};
use crate::wp2mc::meta::{self, DecodedMeta};
use crate::wxr::{Meta, Wxr};

/// What the pass did. Counts are per term; `skipped`, `parent_missing` and `dropped_meta` list
/// the items with their reasons.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TermPass {
    /// Terms created.
    pub imported: usize,
    /// Terms the ledger already maps to an existing row. Not touched.
    pub already_imported: usize,
    /// Terms mapped to a term that already had the same slug in its taxonomy.
    pub mapped_existing: usize,
    /// Terms the ledger mapped to a row that was deleted, and that were imported again.
    pub reimported: usize,
    /// Terms not imported, with the reason.
    pub skipped: Vec<TermNote>,
    /// Terms imported at the top level because their parent was neither in the file nor local.
    pub parent_missing: Vec<TermNote>,
    /// Meta rows not written, with the reason, under the term they belong to.
    pub dropped_meta: Vec<TermNote>,
}

/// One term in a pass's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermNote {
    /// The WordPress `term_id`.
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

/// Imports the categories, tags and custom terms of `wxr` for the site `site`.
///
/// Categories come first, then tags, then each custom taxonomy in the order the file first names
/// it. Within a taxonomy, parents come before children.
///
/// # Errors
///
/// The ledger or the database failed. A term that cannot be created is skipped and reported
/// instead; if its row or meta fails after creation, the term is deleted again first.
pub async fn import_terms(db: &Database, site: &str, wxr: &Wxr) -> Result<TermPass, TermsError> {
    let mut pass = TermPass::default();
    for group in groups(wxr, &mut pass) {
        import_group(db, site, group, &mut pass).await?;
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

/// Imports one taxonomy's terms, parents first.
async fn import_group(
    db: &Database,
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
        let taxonomy = &group.taxonomy;

        if let Some(local_id) = ledger::find(db, SourceKind::Term, site, item.source_id).await? {
            if term_row_exists(db, local_id).await? {
                pass.already_imported += 1;
                local.insert(item.slug, local_id);
                continue;
            }
            // The mapped row was deleted: import again, and point the mapping at the new row.
            let term = match create_term(db, taxonomy, item, &local, pass).await? {
                Some(term) => term,
                None => continue,
            };
            settle(db, site, item, &term, pass, true).await?;
            pass.reimported += 1;
            local.insert(item.slug, term.term_id);
            continue;
        }

        if let Some(existing) = Term::find_by_slug(db, taxonomy, item.slug).await? {
            map(db, site, item.source_id, existing.term_id, false).await?;
            pass.mapped_existing += 1;
            local.insert(item.slug, existing.term_id);
            continue;
        }

        let Some(term) = create_term(db, taxonomy, item, &local, pass).await? else {
            continue;
        };
        settle(db, site, item, &term, pass, false).await?;
        pass.imported += 1;
        local.insert(item.slug, term.term_id);
    }
    Ok(())
}

/// Creates the term for `item`, with its parent resolved. `None` when the term was refused; the
/// refusal is in `pass.skipped`.
async fn create_term(
    db: &Database,
    taxonomy: &Taxonomy,
    item: &Item<'_>,
    local: &HashMap<&str, i64>,
    pass: &mut TermPass,
) -> Result<Option<Term>, TermsError> {
    let parent_id = match item.parent {
        None => None,
        Some(parent) => match local.get(parent) {
            Some(id) => Some(*id),
            None => match Term::find_by_slug(db, taxonomy, parent).await? {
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
    match Term::create(db, taxonomy, new).await {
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

/// Writes the meta of a created term and records its mapping. If either fails, the term is
/// deleted again, so a re-run imports it once rather than twice.
async fn settle(
    db: &Database,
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
    let written = write_meta(db, term.term_id, &rows).await;
    let recorded = match written {
        Ok(()) => map(db, site, item.source_id, term.term_id, relink).await,
        Err(e) => Err(e),
    };
    if let Err(e) = recorded {
        // Best effort: a delete that fails leaves the term, which a re-run then maps.
        let _ = term.delete(db).await;
        return Err(e);
    }
    Ok(())
}

/// Records that WordPress term `source_id` became local term `local_id`; with `relink`, the
/// existing mapping is changed instead, because its row was deleted.
async fn map(
    db: &Database,
    site: &str,
    source_id: i64,
    local_id: i64,
    relink: bool,
) -> Result<(), TermsError> {
    if relink {
        ledger::relink(db, SourceKind::Term, site, source_id, local_id).await?;
    } else {
        ledger::record(db, SourceKind::Term, site, source_id, local_id).await?;
    }
    Ok(())
}

async fn write_meta(db: &Database, term_id: i64, rows: &[DecodedMeta]) -> Result<(), TermsError> {
    for row in rows {
        meta::add_term_meta(db, term_id, &row.key, &row.json).await?;
    }
    Ok(())
}

/// Whether a `terms` row with this id is still there.
async fn term_row_exists(db: &Database, id: i64) -> Result<bool, Error> {
    let row: Option<(i64,)> =
        raw::fetch_optional(db, "SELECT id FROM terms WHERE id = ?", &[Value::Int(id)]).await?;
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
            if let Some(&p) = parents[i].and_then(|parent| index.get(parent)) {
                if state[p] == 0 {
                    stack.push((p, false));
                }
            }
        }
    }
    order
}
