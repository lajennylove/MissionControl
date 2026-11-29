//! The SEO fields of the term screens (Categories, Tags and the custom taxonomies' screens):
//! the SEO metadata ([`super::meta`]) and the schemas, kept in term meta as a post keeps them in
//! post meta.

use ignite_core::Row;
use orbit_orm::{Database, Error};
use serde_json::Value;

use super::breadcrumbs::{HIDDEN_META, TITLE_META};
use super::front::readable;
use super::schema::{SCHEMAS_FIELD_KEY, SCHEMAS_META, schema_fields};
use crate::content::{MetaError, delete_term_meta, get_term_meta, set_term_meta};

/// The form name of the term's breadcrumb title.
pub const BREADCRUMB_TITLE_FIELD: &str = "mc_seo_breadcrumb_title";

/// The form name of the checkbox that leaves the term out of the breadcrumbs.
pub const BREADCRUMB_HIDDEN_FIELD: &str = "mc_seo_breadcrumb_hidden";

/// The fields the term forms add: the schemas, and the term's breadcrumb title and whether it is
/// left out of the trail.
pub fn fields() -> Vec<ignite_core::FieldDef> {
    let mut fields = super::meta::term_fields();
    fields.extend(schema_fields().iter().map(|def| {
        // The form's name is the field's key, as the post screens name it.
        let mut field = def.to_ignite();
        field.name = SCHEMAS_FIELD_KEY.to_owned();
        field
    }));
    let plain = |name: &str, label: &str, kind| ignite_core::FieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required: false,
    };
    fields.push(plain(
        BREADCRUMB_TITLE_FIELD,
        "Breadcrumb title",
        ignite_core::FieldKindDef::Text,
    ));
    fields.push(plain(
        BREADCRUMB_HIDDEN_FIELD,
        "Leave this term out of the breadcrumbs",
        ignite_core::FieldKindDef::Checkbox,
    ));
    fields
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
    let title = match readable(get_term_meta(db, term_id, TITLE_META).await)? {
        Some(Value::String(title)) => title,
        _ => String::new(),
    };
    let hidden = readable(get_term_meta(db, term_id, HIDDEN_META).await)?.is_some_and(|v| {
        matches!(&v, Value::Bool(true)) || v.as_i64() == Some(1) || v.as_str() == Some("1")
    });
    let mut values = super::meta::term_form_values(db, term_id).await?;
    values.extend([
        (SCHEMAS_FIELD_KEY.to_owned(), Value::String(text)),
        (BREADCRUMB_TITLE_FIELD.to_owned(), Value::String(title)),
        (BREADCRUMB_HIDDEN_FIELD.to_owned(), Value::Bool(hidden)),
    ]);
    Ok(values)
}

/// Saves the SEO fields a term's form sent. A field the form did not send is left as it is; an
/// empty list of schemas removes the meta.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save(db: &Database, term_id: i64, input: &Row) -> Result<(), Error> {
    super::meta::term_save(db, term_id, input).await?;
    if let Some(title) = input.get(BREADCRUMB_TITLE_FIELD) {
        let title = match title {
            Value::String(s) => crate::content::sanitize_text_field(s),
            _ => String::new(),
        };
        if title.is_empty() {
            delete_term_meta(db, term_id, TITLE_META)
                .await
                .map_err(meta_error)?;
        } else {
            set_term_meta(db, term_id, TITLE_META, &Value::String(title))
                .await
                .map_err(meta_error)?;
        }
    }
    // An unticked checkbox sends nothing, so the form's field marks (`_ignite_shown`) are not
    // read here: a form that sent the title is a form that has the checkbox.
    if input.contains_key(BREADCRUMB_TITLE_FIELD) || input.contains_key(BREADCRUMB_HIDDEN_FIELD) {
        let hidden = match input.get(BREADCRUMB_HIDDEN_FIELD) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => matches!(s.trim(), "1" | "on" | "true"),
            _ => false,
        };
        if hidden {
            set_term_meta(db, term_id, HIDDEN_META, &Value::Bool(true))
                .await
                .map_err(meta_error)?;
        } else {
            delete_term_meta(db, term_id, HIDDEN_META)
                .await
                .map_err(meta_error)?;
        }
    }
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
