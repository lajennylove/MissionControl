//! The developer methods for field values, as ACF's API has them (MC-T09, decision c).
//!
//! - Reads: [`get_fields`] (every field the post has a value for, by name), [`get_field_object`]
//!   (the field's definition with its value) and the row loop, [`get_rows`] with
//!   [`FieldRow::get_sub_field`]. Rows are numbered from 1, as ACF numbers them by default.
//! - Writes: [`update_field`], [`add_row`], [`update_row`] and [`delete_row`]. Row numbers are
//!   1-based, as ACF's `update_row` and `delete_row` take them. A write rewrites the whole value
//!   through the storage in [`super::field_storage`], so the rows stay numbered and no row
//!   outlives its place in the list.
//!
//! ACF's loop state (`have_rows`, `the_row`) has no equivalent: [`FieldRows`] is the loop.
//! ACF's `get_fields` gives `false` when a post has no fields; here it is an empty map.

use orbit_orm::Database;
use serde_json::{Map, Value};

use super::definition::{FieldDef, FieldKindDef};
use super::field_storage::{FieldLocation, delete_field, load_field, save_field};
use super::field_value::{
    FieldError, FieldOptions, FieldOwner, field_for, get_field_with, top_level_fields,
};
use super::registry::Registry;
use crate::hooks::names::MC_ACF_UPDATE_VALUE;
use crate::hooks::payloads::FieldFilterArgs;

/// A field's definition and its value, as ACF's `get_field_object` gives them.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldObject {
    /// The field's definition: its key, name, label, kind, default and settings.
    pub field: FieldDef,
    /// The value, read with the options asked for (`null` when there is none).
    pub value: Value,
}

/// The rows of a repeater, in order, from 1.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FieldRows {
    rows: Vec<FieldRow>,
}

impl FieldRows {
    /// The rows, in order.
    pub fn rows(&self) -> &[FieldRow] {
        &self.rows
    }

    /// How many rows there are.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl IntoIterator for FieldRows {
    type Item = FieldRow;
    type IntoIter = std::vec::IntoIter<FieldRow>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.into_iter()
    }
}

/// One row of a repeater: its number (from 1) and its sub-fields' values by name.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldRow {
    index: usize,
    values: Map<String, Value>,
}

impl FieldRow {
    /// The row's number, from 1 (ACF's `get_row_index`).
    pub fn index(&self) -> usize {
        self.index
    }

    /// The value of the sub-field `name` in this row (ACF's `get_sub_field`), or `None` when the
    /// row has no such sub-field.
    pub fn get_sub_field(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }
}

/// The repeater named `name` of `post`, or `None` when the name is not a repeater.
/// The field `name` of `owner` when it has rows: a repeater, or a flexible content field, whose
/// rows the row methods read and write. A group has none, as ACF's row functions leave it alone.
async fn row_field(
    db: &Database,
    registry: &Registry,
    owner: &FieldLocation,
    name: &str,
) -> Result<Option<FieldDef>, FieldError> {
    Ok(field_for(db, registry, owner, name).await?.filter(|def| {
        matches!(
            def.kind,
            FieldKindDef::Repeater(_) | FieldKindDef::FlexibleContent(_)
        )
    }))
}

/// The sub-fields a row of `def` holds: the repeater's, or for a flexible content field the
/// layout the row names (`acf_fc_layout`). `None` when a flexible row names no layout the field
/// has, which ACF refuses.
fn row_sub_fields(def: &FieldDef, row: &Value) -> Option<Vec<FieldDef>> {
    match &def.kind {
        FieldKindDef::FlexibleContent(_) => {
            let name = row.get("acf_fc_layout").and_then(Value::as_str)?;
            def.layouts
                .iter()
                .find(|layout| layout.name == name)
                .map(|layout| layout.sub_fields.clone())
        }
        _ => Some(def.sub_fields.clone()),
    }
}

/// The rows a repeater holds, as stored (unformatted), or none.
async fn stored_rows(
    db: &Database,
    owner: &FieldLocation,
    def: &FieldDef,
) -> Result<Vec<Value>, FieldError> {
    Ok(match load_field(db, owner, def, "").await? {
        Some(Value::Array(rows)) => rows,
        _ => Vec::new(),
    })
}

/// Every field of the groups in use that `post` has a value for, by name, read with `options`
/// (ACF's `get_fields`). A field is included when its reference row is there.
///
/// # Errors
///
/// [`FieldError`] from the reads.
pub async fn get_fields(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    options: FieldOptions,
) -> Result<Map<String, Value>, FieldError> {
    let owner = post.location();
    let mut values = Map::new();
    for field in top_level_fields(registry) {
        if values.contains_key(&field.name) {
            continue;
        }
        if owner.get(db, &format!("_{}", field.name)).await?.is_none() {
            continue;
        }
        if let Some(value) = get_field_with(db, registry, &owner, &field.name, options).await? {
            values.insert(field.name.clone(), value);
        }
    }
    Ok(values)
}

/// The definition of the field `name` of `post` and its value, read with `options` (ACF's
/// `get_field_object`), or `None` when no group defines the name.
///
/// # Errors
///
/// [`FieldError`] from the reads.
pub async fn get_field_object(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    options: FieldOptions,
) -> Result<Option<FieldObject>, FieldError> {
    let owner = post.location();
    let Some(field) = field_for(db, registry, &owner, name).await? else {
        return Ok(None);
    };
    let value = get_field_with(db, registry, &owner, name, options)
        .await?
        .unwrap_or(Value::Null);
    Ok(Some(FieldObject { field, value }))
}

/// The rows of the repeater `name` of `post`, read with `options` (the loop ACF runs with
/// `have_rows`). `None` when the name is not a repeater; no rows is an empty list.
///
/// # Errors
///
/// [`FieldError`] from the reads.
pub async fn get_rows(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    options: FieldOptions,
) -> Result<Option<FieldRows>, FieldError> {
    let owner = post.location();
    if row_field(db, registry, &owner, name).await?.is_none() {
        return Ok(None);
    }
    let value = get_field_with(db, registry, &owner, name, options)
        .await?
        .unwrap_or(Value::Array(Vec::new()));
    let rows = match value {
        Value::Array(rows) => rows,
        _ => Vec::new(),
    };
    let rows = rows
        .into_iter()
        .enumerate()
        .map(|(position, row)| FieldRow {
            index: position + 1,
            values: match row {
                Value::Object(values) => values,
                _ => Map::new(),
            },
        })
        .collect();
    Ok(Some(FieldRows { rows }))
}

/// Writes `value` to the field `name` of `post` (ACF's `update_field`): a value is stored as the
/// field stores it, `null` deletes it. `false` when no group defines the name.
///
/// # Errors
///
/// [`FieldError`] from the writes.
pub async fn update_field(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    value: Value,
) -> Result<bool, FieldError> {
    let owner = post.location();
    let Some(def) = field_for(db, registry, &owner, name).await? else {
        return Ok(false);
    };
    let value = update_filter(registry.hooks(), &def, &owner, value).await;
    if value.is_null() {
        delete_field(db, &owner, &def, "").await?;
    } else {
        save_field(db, &owner, &def, "", &value).await?;
    }
    Ok(true)
}

/// Runs `mc_acf_update_value` (ACF's `acf/update_value`) on `value`, the value field `def` of
/// `owner` is about to be saved with, and gives the value to save. `hooks` `None` gives `value`.
pub(crate) async fn update_filter(
    hooks: Option<&crate::hooks::Hooks>,
    def: &FieldDef,
    owner: &FieldLocation,
    value: Value,
) -> Value {
    match hooks {
        Some(hooks) => {
            let args = FieldFilterArgs::new(&def.name, &def.key, &owner.acf_id());
            hooks
                .mc_apply_filter(MC_ACF_UPDATE_VALUE, value, args)
                .await
        }
        None => value,
    }
}

/// The sub-field values of `row` through `mc_acf_update_value`, each as its sub-field: ACF runs
/// the filter on each sub-field's value when a row is written.
async fn update_row_filter(
    hooks: Option<&crate::hooks::Hooks>,
    sub_fields: &[FieldDef],
    owner: &FieldLocation,
    row: Value,
) -> Value {
    let Value::Object(mut map) = row else {
        return row;
    };
    for sub in sub_fields {
        if let Some(value) = map.remove(&sub.name) {
            let value = update_filter(hooks, sub, owner, value).await;
            map.insert(sub.name.clone(), value);
        }
    }
    Value::Object(map)
}

/// Appends `row` to the repeater `name` of `post` (ACF's `add_row`). Gives the new row count, or
/// `None` when the name is not a repeater.
///
/// # Errors
///
/// [`FieldError`] from the reads and writes.
pub async fn add_row(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    row: Value,
) -> Result<Option<usize>, FieldError> {
    let owner = post.location();
    let Some(def) = row_field(db, registry, &owner, name).await? else {
        return Ok(None);
    };
    let Some(sub_fields) = row_sub_fields(&def, &row) else {
        return Ok(None);
    };
    let row = update_row_filter(registry.hooks(), &sub_fields, &owner, row).await;
    let mut rows = stored_rows(db, &owner, &def).await?;
    rows.push(row);
    save_field(db, &owner, &def, "", &Value::Array(rows.clone())).await?;
    Ok(Some(rows.len()))
}

/// Replaces row `index` (from 1) of the repeater `name` of `post` with `row` (ACF's `update_row`).
/// `false` when the name is not a repeater or there is no such row.
///
/// # Errors
///
/// [`FieldError`] from the reads and writes.
pub async fn update_row(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    index: usize,
    row: Value,
) -> Result<bool, FieldError> {
    let owner = post.location();
    let Some(def) = row_field(db, registry, &owner, name).await? else {
        return Ok(false);
    };
    let Some(sub_fields) = row_sub_fields(&def, &row) else {
        return Ok(false);
    };
    let row = update_row_filter(registry.hooks(), &sub_fields, &owner, row).await;
    let mut rows = stored_rows(db, &owner, &def).await?;
    let Some(slot) = index.checked_sub(1).and_then(|i| rows.get_mut(i)) else {
        return Ok(false);
    };
    *slot = row;
    save_field(db, &owner, &def, "", &Value::Array(rows)).await?;
    Ok(true)
}

/// Removes row `index` (from 1) of the repeater `name` of `post`, and the rows after it move up
/// one place (ACF's `delete_row`). `false` when the name is not a repeater or there is no such row.
///
/// # Errors
///
/// [`FieldError`] from the reads and writes.
pub async fn delete_row(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    index: usize,
) -> Result<bool, FieldError> {
    let owner = post.location();
    let Some(def) = row_field(db, registry, &owner, name).await? else {
        return Ok(false);
    };
    let mut rows = stored_rows(db, &owner, &def).await?;
    if index == 0 || index > rows.len() {
        return Ok(false);
    }
    rows.remove(index - 1);
    save_field(db, &owner, &def, "", &Value::Array(rows)).await?;
    Ok(true)
}
