//! The schemas of a request, for the page head: what the post or term stored, as JSON-LD tags.

use std::sync::Arc;

use orbit_orm::{Database, Error};
use serde_json::Value;

use super::auto;
use super::context::SchemaContext;
use super::local::Local;
use super::schema::{
    SCHEMAS_META, SchemaRow, build_schemas, rows_from_field, schema_fields, script_tags,
};
use crate::content::{MetaError, get_term_meta};
use crate::front::HeadArgs;
use crate::hooks::names::MC_HEAD;
use crate::hooks::{Hooks, Owner};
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

/// The schemas the post or term itself stores. A post's are read through the field storage, as
/// its flexible content rows; a term's are its own meta, as before.
pub async fn stored_rows(db: &Database, subject: &Subject) -> Result<Vec<SchemaRow>, Error> {
    Ok(match subject {
        Subject::Post { id, .. } => {
            let Some(def) = schema_fields().into_iter().next() else {
                return Ok(Vec::new());
            };
            let location = crate::types::FieldLocation::Post(*id);
            let value =
                readable(crate::types::field_storage::load_field(db, &location, &def, "").await)?;
            value.map(|v| rows_from_field(&v)).unwrap_or_default()
        }
        Subject::Term { term_id, .. } => {
            let value = readable(get_term_meta(db, *term_id, SCHEMAS_META).await)?;
            value.map(|v| SchemaRow::from_value(&v)).unwrap_or_default()
        }
        Subject::Other => Vec::new(),
    })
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

/// What the head's JSON-LD is made from, kept in [`PageInfo::schema`](crate::front::PageInfo):
/// the subject of the page and its context.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSchema {
    /// The post or term the schemas are for.
    pub subject: Subject,
    /// What the page knows: the site, the page, the post's fields.
    pub ctx: SchemaContext,
}

/// The priority of the SEO feature's `mc_head` callback: after the robots tag (1) and the
/// styles (8), as WordPress prints the structured data last.
pub const HEAD_PRIORITY: i32 = 10;

/// Registers the SEO head output as an `mc_head` callback, at startup: it prints
/// [`head_tags`] for the page's [`PageInfo::schema`](crate::front::PageInfo). A page with no
/// schema prints nothing; a database error is logged and prints nothing, as a callback cannot
/// fail the page. The callback is owned by [`Owner::Frontend`], so it is replaced when the
/// front end is built again (for example with a new registry).
pub fn register_head(hooks: &Hooks, db: Arc<Database>, registry: Option<Arc<Registry>>) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_HEAD,
        move |args: Arc<HeadArgs>| {
            let db = Arc::clone(&db);
            let registry = registry.clone();
            async move {
                let Some(schema) = args.page.schema.as_ref() else {
                    return;
                };
                match head_tags(&db, registry.as_deref(), &schema.subject, &schema.ctx).await {
                    Ok(tags) => args.out.print(tags),
                    Err(e) => log::error!("the JSON-LD of {} failed: {e}", args.page.path),
                }
            }
        },
        HEAD_PRIORITY,
    );
}
