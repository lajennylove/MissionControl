//! A field group field's value in post meta, as ACF writes it (MC-T09, decision Q1).
//!
//! ACF stores a value under the field's **name** and a reference under `_` plus the name, holding
//! the field's **key** (`acf_update_value`). A repeater is stored as its row count under its name,
//! and each sub-field of each row as a value row `name_{i}_{sub}` (0-based) with its own reference
//! row `_name_{i}_{sub}` (`class-acf-field-repeater.php`, `update_row` and `load_value`). Nested
//! repeaters concatenate the names, as ACF does.
//!
//! Every other kind keeps one JSON row under its name, as before. A repeater saved before this
//! layout, as one JSON list under its name, is read as it is and becomes a row count on its next
//! save (the conversion is done as the rows are saved; there is no separate migration).

use serde_json::{Map, Value, json};

use super::definition::{FieldDef, FieldKindDef};
use crate::content::{MetaError, delete_post_meta, get_post_meta, set_post_meta};
use crate::seo::meta::stored_value;

/// The meta key of a field value: `prefix` (empty at the top level, `name_{i}_` in a row) plus the
/// field's name.
fn meta_name(prefix: &str, def: &FieldDef) -> String {
    format!("{prefix}{}", def.name)
}

/// The rows a repeater value holds: a list, or the JSON text of one as the form sends it. Anything
/// else is no rows.
fn rows_of(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(rows) => rows.clone(),
        Value::String(text) => serde_json::from_str::<Vec<Value>>(text).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The number of rows a repeater's count row holds; `0` when it holds no count.
fn row_count(stored: Option<&Value>) -> u64 {
    stored.and_then(Value::as_u64).unwrap_or(0)
}

/// Saves `value` as the field `def` of post `post_id`, with the `prefix` of its row (see
/// [`meta_name`]): the value row and the reference row, and for a repeater the count, the rows
/// and the sub-fields of each row. Rows beyond the new count are removed first.
///
/// # Errors
///
/// The meta store's error.
pub(crate) async fn save_field(
    db: &orbit_orm::Database,
    post_id: i64,
    def: &FieldDef,
    prefix: &str,
    value: &Value,
) -> Result<(), MetaError> {
    let name = meta_name(prefix, def);
    let reference = format!("_{name}");
    if let FieldKindDef::Repeater(_) = def.kind {
        let rows = rows_of(value);
        let old = row_count(get_post_meta(db, post_id, &name).await?.as_ref());
        for index in (rows.len() as u64)..old {
            Box::pin(delete_row(db, post_id, def, &format!("{name}_{index}_"))).await?;
        }
        set_post_meta(db, post_id, &name, &json!(rows.len())).await?;
        set_post_meta(db, post_id, &reference, &json!(def.key)).await?;
        for (index, row) in rows.iter().enumerate() {
            for sub in &def.sub_fields {
                let sub_value = row.get(&sub.name).cloned().unwrap_or(Value::Null);
                let row_prefix = format!("{name}_{index}_");
                Box::pin(save_field(db, post_id, sub, &row_prefix, &sub_value)).await?;
            }
        }
        return Ok(());
    }
    let stored = stored_value(&name, super::resource::meta_value(&def.kind, value));
    set_post_meta(db, post_id, &name, &stored).await?;
    set_post_meta(db, post_id, &reference, &json!(def.key)).await
}

/// Removes the row `prefix` of a repeater `def`: each sub-field's value and reference rows, and
/// for a nested repeater its own rows.
async fn delete_row(
    db: &orbit_orm::Database,
    post_id: i64,
    def: &FieldDef,
    prefix: &str,
) -> Result<(), MetaError> {
    for sub in &def.sub_fields {
        Box::pin(delete_field(db, post_id, sub, prefix)).await?;
    }
    Ok(())
}

/// Removes the field `def` with the `prefix` of its row, with its reference row and, for a
/// repeater, every row it holds.
pub(crate) async fn delete_field(
    db: &orbit_orm::Database,
    post_id: i64,
    def: &FieldDef,
    prefix: &str,
) -> Result<(), MetaError> {
    let name = meta_name(prefix, def);
    if let FieldKindDef::Repeater(_) = def.kind {
        let count = row_count(get_post_meta(db, post_id, &name).await?.as_ref());
        for index in 0..count {
            Box::pin(delete_row(db, post_id, def, &format!("{name}_{index}_"))).await?;
        }
    }
    delete_post_meta(db, post_id, &name).await?;
    delete_post_meta(db, post_id, &format!("_{name}")).await?;
    Ok(())
}

/// Reads the field `def` with the `prefix` of its row: its stored value, or for a repeater the
/// rows, each an object keyed by the sub-field's name (the form's shape). `None` when nothing is
/// stored under the name.
///
/// # Errors
///
/// The meta store's error.
pub(crate) async fn load_field(
    db: &orbit_orm::Database,
    post_id: i64,
    def: &FieldDef,
    prefix: &str,
) -> Result<Option<Value>, MetaError> {
    let name = meta_name(prefix, def);
    let Some(stored) = get_post_meta(db, post_id, &name).await? else {
        return Ok(None);
    };
    if !matches!(def.kind, FieldKindDef::Repeater(_)) || !stored.is_number() {
        // A leaf value, or a repeater in the list layout (before the row layout): as stored.
        return Ok(Some(stored));
    }
    let mut rows = Vec::new();
    for index in 0..row_count(Some(&stored)) {
        let mut row = Map::new();
        for sub in &def.sub_fields {
            let row_prefix = format!("{name}_{index}_");
            let value = Box::pin(load_field(db, post_id, sub, &row_prefix))
                .await?
                .unwrap_or(Value::Null);
            row.insert(sub.name.clone(), value);
        }
        rows.push(Value::Object(row));
    }
    Ok(Some(Value::Array(rows)))
}
