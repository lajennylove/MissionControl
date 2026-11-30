//! A field group field's value in post meta, as ACF writes it (MC-T09, decision Q1).
//!
//! ACF stores a value under the field's **name** and a reference under `_` plus the name, holding
//! the field's **key** (`acf_update_value`). A repeater is stored as its row count under its name,
//! and each sub-field of each row as a value row `name_{i}_{sub}` (0-based) with its own reference
//! row `_name_{i}_{sub}` (`class-acf-field-repeater.php`, `update_row` and `load_value`). Nested
//! repeaters concatenate the names, as ACF does.
//!
//! A group has no value of its own (ACF's `group`): each sub-field is saved as `group_sub` with
//! its own reference row, and a read gives the object of those values. A flexible content field
//! stores its layout names as a list under its name (ACF's layout list), and each row's values as
//! `name_{i}_{sub}` with reference rows `_name_{i}_{sub}`; a read gives the rows, each with its
//! `acf_fc_layout`. Every other kind keeps one JSON row under its name.
//!
//! A repeater, group or flexible content value saved before this layout, as one JSON list or
//! object under its name, is read as it is and is converted on its next save (there is no separate
//! migration).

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

/// The setting that keeps a flexible content field's value as the one JSON list it was before
/// (Mission Control's own fields, such as SEO's schemas, set it; ACF has no such setting).
pub(crate) const JSON_STORAGE_SETTING: &str = "mc_storage";

/// Whether a flexible content field keeps its value as one JSON list, not as ACF's layout.
fn stored_as_json(def: &FieldDef) -> bool {
    def.settings
        .get(JSON_STORAGE_SETTING)
        .and_then(Value::as_str)
        == Some("json")
}

/// Whether a field is stored as rows or as sub-fields, so it is read and removed through its
/// sub-fields: a repeater, a group, or a flexible content field stored as ACF's layout.
pub(crate) fn is_structured(def: &FieldDef) -> bool {
    match def.kind {
        FieldKindDef::Repeater(_) | FieldKindDef::Group(_) => true,
        FieldKindDef::FlexibleContent(_) => !stored_as_json(def),
        _ => false,
    }
}

/// The object a group value is: an object, or the JSON text of one as the form sends it. Anything
/// else is no values.
fn object_of(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object.clone(),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(object)) => object,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

/// Whether `def` is a flexible content field stored as ACF's layout (not as one JSON list).
fn is_structured_flexible(def: &FieldDef) -> bool {
    matches!(def.kind, FieldKindDef::FlexibleContent(_)) && !stored_as_json(def)
}

/// The layout names a flexible content value holds, in row order (the list ACF stores).
fn layout_names(stored: Option<&Value>) -> Vec<String> {
    match stored {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// The number of rows a flexible content value holds: its layout names, or a list of rows saved
/// before the layout names (converted on the next save).
fn flexible_count(stored: Option<&Value>) -> u64 {
    match stored {
        Some(Value::Array(items)) => items.len() as u64,
        _ => 0,
    }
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
    if let FieldKindDef::Group(_) = def.kind {
        // A group has no value of its own: one saved as an object before is removed, and each
        // sub-field is saved under `name_sub`.
        delete_post_meta(db, post_id, &name).await?;
        delete_post_meta(db, post_id, &reference).await?;
        let object = object_of(value);
        for sub in &def.sub_fields {
            let sub_value = object.get(&sub.name).cloned().unwrap_or(Value::Null);
            Box::pin(save_field(
                db,
                post_id,
                sub,
                &format!("{name}_"),
                &sub_value,
            ))
            .await?;
        }
        return Ok(());
    }
    if is_structured_flexible(def) {
        let rows = rows_of(value);
        // The rows of the old layout are removed first, whatever layout they had.
        let old = flexible_count(get_post_meta(db, post_id, &name).await?.as_ref());
        for index in 0..old {
            for layout in &def.layouts {
                for sub in &layout.sub_fields {
                    Box::pin(delete_field(db, post_id, sub, &format!("{name}_{index}_"))).await?;
                }
            }
        }
        let names: Vec<Value> = rows
            .iter()
            .filter_map(|row| row.get("acf_fc_layout").and_then(Value::as_str))
            .map(|layout| json!(layout))
            .collect();
        set_post_meta(db, post_id, &name, &Value::Array(names)).await?;
        set_post_meta(db, post_id, &reference, &json!(def.key)).await?;
        for (index, row) in rows.iter().enumerate() {
            let Some(layout) = row
                .get("acf_fc_layout")
                .and_then(Value::as_str)
                .and_then(|layout| def.layouts.iter().find(|l| l.name == layout))
            else {
                continue;
            };
            for sub in &layout.sub_fields {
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
    match &def.kind {
        FieldKindDef::Repeater(_) => {
            let count = row_count(get_post_meta(db, post_id, &name).await?.as_ref());
            for index in 0..count {
                Box::pin(delete_row(db, post_id, def, &format!("{name}_{index}_"))).await?;
            }
        }
        FieldKindDef::Group(_) => {
            for sub in &def.sub_fields {
                Box::pin(delete_field(db, post_id, sub, &format!("{name}_"))).await?;
            }
        }
        FieldKindDef::FlexibleContent(_) if is_structured_flexible(def) => {
            let count = flexible_count(get_post_meta(db, post_id, &name).await?.as_ref());
            for index in 0..count {
                for layout in &def.layouts {
                    for sub in &layout.sub_fields {
                        Box::pin(delete_field(db, post_id, sub, &format!("{name}_{index}_")))
                            .await?;
                    }
                }
            }
        }
        _ => {}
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
    if let FieldKindDef::Group(_) = def.kind {
        // A group saved as one object before is read as it is.
        if let Some(legacy @ Value::Object(_)) = get_post_meta(db, post_id, &name).await? {
            return Ok(Some(legacy));
        }
        let mut object = Map::new();
        for sub in &def.sub_fields {
            let row_prefix = format!("{name}_");
            if let Some(value) = Box::pin(load_field(db, post_id, sub, &row_prefix)).await? {
                object.insert(sub.name.clone(), value);
            }
        }
        return Ok((!object.is_empty()).then_some(Value::Object(object)));
    }
    let Some(stored) = get_post_meta(db, post_id, &name).await? else {
        return Ok(None);
    };
    if is_structured_flexible(def) {
        // Layout names are read with each row's values; rows saved before (objects) are read as
        // they are.
        let Value::Array(items) = &stored else {
            return Ok(Some(stored));
        };
        if items.iter().any(|item| !item.is_string()) {
            return Ok(Some(stored));
        }
        let mut rows = Vec::new();
        for (index, layout_name) in layout_names(Some(&stored)).into_iter().enumerate() {
            let mut row = Map::new();
            row.insert("acf_fc_layout".to_owned(), json!(layout_name));
            if let Some(layout) = def.layouts.iter().find(|l| l.name == layout_name) {
                for sub in &layout.sub_fields {
                    let row_prefix = format!("{name}_{index}_");
                    let value = Box::pin(load_field(db, post_id, sub, &row_prefix))
                        .await?
                        .unwrap_or(Value::Null);
                    row.insert(sub.name.clone(), value);
                }
            }
            rows.push(Value::Object(row));
        }
        return Ok(Some(Value::Array(rows)));
    }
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
