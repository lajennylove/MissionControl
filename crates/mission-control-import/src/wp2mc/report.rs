//! The run's report (plan section 6, "Errors"): per pass, the imported, already-imported and
//! skipped counts, every skip with its source ID, title and reason, the notes a run does not skip
//! for (a fallback author, a dropped field, a new user with no password), and the dropped fields
//! counted. Printed as text and written as JSON. It never holds a password, a hash, a secret or the
//! database address.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

use serde_json::{Value, json};

/// The whole run. `dry_run` says that nothing was written: the counts are what a run would do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Whether this was a `--dry-run`.
    pub dry_run: bool,
    /// The WordPress site address the ledger keys on.
    pub site: String,
    /// The passes in the order they run: `terms`, `users`, `posts`, `media`.
    pub passes: Vec<PassReport>,
}

/// One pass's counts and lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PassReport {
    /// `terms`, `users`, `posts` or `media`.
    pub name: &'static str,
    /// Created. On a dry run, the number a run would create.
    pub imported: usize,
    /// The ledger already maps the item to a row that exists. Not touched.
    pub already_imported: usize,
    /// Mapped to a row that already existed with the same slug or login. Not changed.
    pub mapped_existing: usize,
    /// Created again because the mapped row had been deleted.
    pub reimported: usize,
    /// Items that were not imported, with the reason.
    pub skipped: Vec<Entry>,
    /// Things that were imported but need the admin's attention, such as a fallback author, a
    /// dropped field, or a new user with no password.
    pub notes: Vec<Entry>,
    /// Fields that were left out of the import, counted by name (`comments`, `sticky`, ...).
    pub dropped: BTreeMap<&'static str, usize>,
    /// Attachments linked to their parent post after the posts pass (media runs before posts).
    pub parents_linked: usize,
    /// Links in post content rewritten to the new site (`--rewrite-urls`). Zero when the flag is off.
    pub links_rewritten: usize,
}

/// One item in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The WordPress ID: a term ID, an author ID or a post ID.
    pub source_id: i64,
    /// The name, title or login, as the file has it.
    pub title: String,
    /// Why, in words the report prints.
    pub reason: String,
}

impl Entry {
    /// An entry for `source_id`, with its title and reason.
    pub fn new(source_id: i64, title: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            source_id,
            title: title.into(),
            reason: reason.into(),
        }
    }
}

impl PassReport {
    /// A pass with no counts yet.
    pub fn named(name: &'static str) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}

impl Report {
    /// The report as JSON. Lists are arrays of `{source_id, title, reason}`; `dropped` is an object
    /// of counts.
    pub fn to_json(&self) -> Value {
        json!({
            "dry_run": self.dry_run,
            "site": self.site,
            "passes": self.passes.iter().map(pass_json).collect::<Vec<Value>>(),
        })
    }

    /// The report as the text the command prints: one block per pass, then each skip.
    pub fn summary(&self) -> String {
        let mut out = String::new();
        if self.dry_run {
            out.push_str("Dry run: nothing was written. Counts are what a run would do.\n");
        }
        for pass in &self.passes {
            let _ = writeln!(
                out,
                "{}: {} imported, {} already imported, {} mapped to existing, {} reimported, {} skipped",
                pass.name,
                pass.imported,
                pass.already_imported,
                pass.mapped_existing,
                pass.reimported,
                pass.skipped.len(),
            );
            for entry in &pass.skipped {
                let _ = writeln!(
                    out,
                    "  skipped {} {:?}: {}",
                    entry.source_id, entry.title, entry.reason
                );
            }
            if pass.links_rewritten > 0 {
                let _ = writeln!(out, "  {} links rewritten", pass.links_rewritten);
            }
            for entry in &pass.notes {
                let _ = writeln!(
                    out,
                    "  note {} {:?}: {}",
                    entry.source_id, entry.title, entry.reason
                );
            }
        }
        out
    }
}

/// Writes the report as pretty JSON to `path`, replacing any file there.
///
/// # Errors
///
/// The file could not be written.
pub fn write_json(report: &Report, path: &Path) -> io::Result<()> {
    let text = serde_json::to_string_pretty(&report.to_json())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, text)
}

/// The JSON of [`Report::to_json`].
pub fn to_json(report: &Report) -> Value {
    report.to_json()
}

fn pass_json(pass: &PassReport) -> Value {
    json!({
        "name": pass.name,
        "imported": pass.imported,
        "already_imported": pass.already_imported,
        "mapped_existing": pass.mapped_existing,
        "reimported": pass.reimported,
        "skipped": pass.skipped.iter().map(entry_json).collect::<Vec<Value>>(),
        "notes": pass.notes.iter().map(entry_json).collect::<Vec<Value>>(),
        "dropped": pass.dropped,
        "parents_linked": pass.parents_linked,
        "links_rewritten": pass.links_rewritten,
    })
}

fn entry_json(entry: &Entry) -> Value {
    json!({
        "source_id": entry.source_id,
        "title": entry.title,
        "reason": entry.reason,
    })
}
