//! The schemas of a request, for the page head: what the post or term stored, as JSON-LD tags.

use orbit_orm::{Database, Error};
use serde_json::Value;

use super::auto;
use super::context::SchemaContext;
use super::local::Local;
use super::schema::{SCHEMAS_META, SchemaRow, build_schemas, script_tags};
use crate::content::{MetaError, get_post_meta, get_term_meta};
use crate::types::Registry;

/// What the schemas are for: the post or term of the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// A post, page or entry of a custom post type.
    Post {
        /// The post's id.
        id: i64,
        /// The post's type.
        post_type: String,
    },
    /// A term's archive.
    Term {
        /// The term's `terms` id.
        term_id: i64,
        /// The term's taxonomy.
        taxonomy: String,
    },
    /// Another page (the front page, a search, a date archive): it has no schemas of its own.
    Other,
}

/// A meta read that keeps a stored value which is not JSON from stopping the page: it is read
/// as if it were not there.
pub(crate) fn readable<T>(read: Result<Option<T>, MetaError>) -> Result<Option<T>, Error> {
    match read {
        Ok(value) => Ok(value),
        Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// The schemas the post or term itself stores.
pub async fn stored_rows(db: &Database, subject: &Subject) -> Result<Vec<SchemaRow>, Error> {
    let value = match subject {
        Subject::Post { id, .. } => readable(get_post_meta(db, *id, SCHEMAS_META).await)?,
        Subject::Term { term_id, .. } => readable(get_term_meta(db, *term_id, SCHEMAS_META).await)?,
        Subject::Other => None,
    };
    Ok(value.map(|v| SchemaRow::from_value(&v)).unwrap_or_default())
}

/// The JSON-LD of the page: the schemas of `subject` and the automatic ones ([`auto`]), built
/// for `ctx`.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn json_ld(
    db: &Database,
    registry: Option<&Registry>,
    subject: &Subject,
    ctx: &SchemaContext,
) -> Result<Vec<Value>, Error> {
    let manual = stored_rows(db, subject).await?;
    let mut automatic = auto::rows_for(db, registry, subject).await?;
    // Local SEO: the front page prints the locations; a LocalBusiness schema may take one.
    let wants_locations = ctx.is_front_page
        || manual.iter().any(|r| r.kind == "local_business")
        || automatic.iter().any(|r| r.kind == "local_business");
    let mut ctx = ctx.clone();
    if wants_locations {
        let local = Local::load(db).await?;
        ctx.locations = local.location_data();
        if ctx.is_front_page {
            automatic.extend(local.front_rows());
        }
    }
    Ok(build_schemas(&auto::merge(manual, automatic), &ctx))
}

/// The JSON-LD tags for the head of the page ([`json_ld`], written by
/// [`script_tags`](super::script_tags)); empty when the page has no schema.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn head_tags(
    db: &Database,
    registry: Option<&Registry>,
    subject: &Subject,
    ctx: &SchemaContext,
) -> Result<String, Error> {
    Ok(script_tags(&json_ld(db, registry, subject, ctx).await?))
}
