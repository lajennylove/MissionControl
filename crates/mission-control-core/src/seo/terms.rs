//! The SEO fields of the term screens (Categories, Tags and the custom taxonomies' screens):
//! the schemas, kept in term meta as a post keeps them in post meta.

use ignite_core::Row;
use orbit_orm::{Database, Error};
use serde_json::Value;

use super::front::readable;
use super::schema::{SCHEMAS_FIELD_KEY, SCHEMAS_META, schema_fields};
use crate::content::{MetaError, delete_term_meta, get_term_meta, set_term_meta};

/// The fields the term forms add: the schemas.
pub fn fields() -> Vec<ignite_core::FieldDef> {
    schema_fields()
        .iter()
        .map(|def| {
            // The form's name is the field's key, as the post screens name it.
            let mut field = def.to_ignite();
            field.name = SCHEMAS_FIELD_KEY.to_owned();
            field
        })
        .collect()
}

/// The names of the fields of [`fields`].
pub fn field_names() -> Vec<String> {
    fields().into_iter().map(|f| f.name).collect()
}

fn meta_error(e: MetaError) -> Error {
    match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => {
            Error::Database(orbit_orm::__sqlx::Error::Protocol(e.to_string()))
        }
    }
}

/// The values the term's form starts with, by field name: the schemas as the field's JSON text.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn form_values(db: &Database, term_id: i64) -> Result<Vec<(String, Value)>, Error> {
    let stored = readable(get_term_meta(db, term_id, SCHEMAS_META).await)?;
    let text = match stored {
        Some(Value::String(text)) => text,
        Some(other) => other.to_string(),
        None => String::new(),
    };
    Ok(vec![(SCHEMAS_FIELD_KEY.to_owned(), Value::String(text))])
}

/// Saves the SEO fields a term's form sent. A field the form did not send is left as it is; an
/// empty list of schemas removes the meta.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save(db: &Database, term_id: i64, input: &Row) -> Result<(), Error> {
    let Some(value) = input.get(SCHEMAS_FIELD_KEY) else {
        return Ok(());
    };
    let rows = match value {
        Value::String(text) if text.trim().is_empty() => Value::Array(Vec::new()),
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    match rows {
        Value::Array(items) if items.is_empty() => {
            delete_term_meta(db, term_id, SCHEMAS_META)
                .await
                .map_err(meta_error)?;
        }
        Value::Array(items) => {
            set_term_meta(db, term_id, SCHEMAS_META, &Value::Array(items))
                .await
                .map_err(meta_error)?;
        }
        _ => {}
    }
    Ok(())
}
