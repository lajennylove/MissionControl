//! The import ledger (plan section 6): which WordPress item became which local row. The table
//! `wp2mc_import_map` is created by the core migrations. A run reads it before it writes an item,
//! so a second run finds the rows of the first.

use orbit_orm::{Error, Executor, Value, raw};

/// The longest site address the ledger keeps: the column's length.
pub const SITE_MAX: usize = 255;

/// The kind of WordPress item a mapping is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// A category, tag or custom term.
    Term,
    /// An author.
    User,
    /// A post, page or custom post type item.
    Post,
    /// An attachment (a media item).
    Attachment,
}

impl SourceKind {
    /// The word stored in the ledger.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Term => "term",
            Self::User => "user",
            Self::Post => "post",
            Self::Attachment => "attachment",
        }
    }
}

/// Why a mapping could not be read or written.
#[derive(Debug)]
pub enum LedgerError {
    /// The site address is longer than the column holds (characters, after the key is made).
    SiteTooLong {
        /// The longest address the ledger keeps.
        max: usize,
    },
    /// The database refused the statement. A unique violation means the item is already mapped.
    Database(Error),
}

impl From<Error> for LedgerError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SiteTooLong { max } => {
                write!(f, "the site address is longer than {max} characters")
            }
            Self::Database(err) => write!(f, "the import ledger could not be used: {err}"),
        }
    }
}

impl std::error::Error for LedgerError {}

/// The site address as the ledger keeps it: surrounding spaces and one trailing slash removed, so
/// `https://example.com/` and `https://example.com` are the same site.
pub fn site_key(site: &str) -> String {
    let trimmed = site.trim();
    trimmed.strip_suffix('/').unwrap_or(trimmed).to_string()
}

/// Records that the WordPress item `source_id` of `kind` on `site` became the row `local_id`.
///
/// # Errors
///
/// The site is too long for the column, or the database refused the row. A row for the same
/// kind, site and ID is a unique violation, and the first mapping stays.
pub async fn record(
    db: impl Executor<'_>,
    kind: SourceKind,
    site: &str,
    source_id: i64,
    local_id: i64,
) -> Result<(), LedgerError> {
    let site = checked_site(site)?;
    raw::execute(
        db,
        "INSERT INTO wp2mc_import_map (source_kind, source_site, source_id, local_id, created_at) \
         VALUES (?, ?, ?, ?, ?)",
        &[
            Value::from(kind.as_str()),
            Value::from(site.as_str()),
            Value::Int(source_id),
            Value::Int(local_id),
            Value::DateTime(chrono::Utc::now().naive_utc()),
        ],
    )
    .await?;
    Ok(())
}

/// Points the existing mapping of the WordPress item `source_id` of `kind` on `site` at the row
/// `local_id`. Used when the row a mapping named was deleted and the item is imported again: the
/// unique key allows one mapping per item, so the old one is changed, not added to.
///
/// # Errors
///
/// The site is too long for the column, or the database refused the update.
pub async fn relink(
    db: impl Executor<'_>,
    kind: SourceKind,
    site: &str,
    source_id: i64,
    local_id: i64,
) -> Result<(), LedgerError> {
    let site = checked_site(site)?;
    raw::execute(
        db,
        "UPDATE wp2mc_import_map SET local_id = ? \
         WHERE source_kind = ? AND source_site = ? AND source_id = ?",
        &[
            Value::Int(local_id),
            Value::from(kind.as_str()),
            Value::from(site.as_str()),
            Value::Int(source_id),
        ],
    )
    .await?;
    Ok(())
}

/// The local row the WordPress item became, or `None` when the ledger has no mapping for it.
///
/// # Errors
///
/// The site is too long for the column, or the database could not be read.
pub async fn find(
    db: impl Executor<'_>,
    kind: SourceKind,
    site: &str,
    source_id: i64,
) -> Result<Option<i64>, LedgerError> {
    let site = checked_site(site)?;
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT local_id FROM wp2mc_import_map \
         WHERE source_kind = ? AND source_site = ? AND source_id = ?",
        &[
            Value::from(kind.as_str()),
            Value::from(site.as_str()),
            Value::Int(source_id),
        ],
    )
    .await?;
    Ok(row.map(|(local_id,)| local_id))
}

/// The site key, checked against the column's length.
fn checked_site(site: &str) -> Result<String, LedgerError> {
    let key = site_key(site);
    if key.chars().count() > SITE_MAX {
        return Err(LedgerError::SiteTooLong { max: SITE_MAX });
    }
    Ok(key)
}
