//! A singular post's ACF fields for the theme (`post.field_groups`), as ACF's `get_fields` and
//! `the_field` give them (MC-T09, owner decision: no field is named by the code).
//!
//! The groups are the ones that show on the post's type (their location rules, as ACF's
//! `acf_get_field_groups` for the post). Each field of those groups that has a value is listed,
//! formatted as `get_field` formats it, and given as HTML already escaped the way `the_field`
//! escapes it: a string through `kses_post` (ACF's `acf_esc_html`), an attribute through
//! `escape_html`, a link's address through the menu rule (`safe_url`), so a template prints
//! `html` with `{!! !!}` and labels with `{{ }}`. A repeater is listed by its rows, each row by
//! its sub-fields. Fields without a value are not listed (`get_fields` gives none for them).
//!
//! Not built: `the_field`'s per-kind output of a relationship's posts, a taxonomy's terms, a
//! user's name, a file's link, and a gallery's images (they are shown as their stored value, or
//! not at all); a repeater nested more than two levels deep is shown as text inside its row.

use orbit_orm::Database;
use serde::Serialize;
use serde_json::Value;

use super::render::{FrontError, safe_urls};
use crate::content::kses_post;
use crate::text::escape_html;
use crate::types::{
    FieldDef, FieldError, FieldKindDef, FieldOptions, Registry, ScreenContext, get_field_with,
};

/// A group that shows on the post's type and has at least one listed field.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FieldGroupView {
    /// The group's title.
    pub(crate) title: String,
    /// The listed fields, in the group's order.
    pub(crate) fields: Vec<FieldView>,
}

/// A field with a value: its label, its HTML (a repeater has none) and its rows (a repeater only).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FieldView {
    /// The field's name.
    pub(crate) name: String,
    /// The field's label.
    pub(crate) label: String,
    /// The value as escaped HTML; empty for a repeater.
    pub(crate) html: String,
    /// A repeater's rows; empty for any other field.
    pub(crate) rows: Vec<RowView>,
}

/// One row of a repeater: its sub-fields that have a value.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RowView {
    /// The row's sub-fields, in the order of the field.
    pub(crate) cells: Vec<CellView>,
}

/// One sub-field of a row: its label and its escaped HTML.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CellView {
    /// The sub-field's label.
    pub(crate) label: String,
    /// The value as escaped HTML.
    pub(crate) html: String,
}

/// The groups that show on the post `post_id` of `post_type`, with their fields that have a value.
///
/// # Errors
///
/// The database's error, when a read fails for that reason; a stored value that cannot be read is
/// left out and logged.
pub(crate) async fn field_groups(
    db: &Database,
    registry: &Registry,
    post_type: &str,
    post_id: i64,
) -> Result<Vec<FieldGroupView>, FrontError> {
    let context = ScreenContext {
        post_type: Some(post_type.to_owned()),
        ..ScreenContext::default()
    };
    let mut groups = Vec::new();
    for group in registry.groups_for(&context) {
        let mut fields = Vec::new();
        for def in &group.fields {
            let value = match get_field_with(db, registry, post_id, &def.name, FieldOptions::default())
                .await
            {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(FieldError::Database(e)) => return Err(e.into()),
                Err(e) => {
                    log::warn!("the field `{}` of post {post_id} is unreadable: {e}", def.name);
                    continue;
                }
            };
            if let Some(view) = field_view(def, value) {
                fields.push(view);
            }
        }
        if !fields.is_empty() {
            groups.push(FieldGroupView {
                title: group.title.clone(),
                fields,
            });
        }
    }
    Ok(groups)
}

/// The view of `def` with the formatted `value`, or `None` when it has nothing to show.
fn field_view(def: &FieldDef, mut value: Value) -> Option<FieldView> {
    safe_urls(&mut value);
    let label = def.label.clone();
    let name = def.name.clone();
    if let FieldKindDef::Repeater(_) = def.kind {
        let rows: Vec<RowView> = value
            .as_array()?
            .iter()
            .filter_map(|row| row_view(def, row))
            .collect();
        return (!rows.is_empty()).then_some(FieldView {
            name,
            label,
            html: String::new(),
            rows,
        });
    }
    let html = html_of(def, &value)?;
    Some(FieldView {
        name,
        label,
        html,
        rows: Vec::new(),
    })
}

/// The row of repeater `def` with the sub-fields of `row` that have a value.
fn row_view(def: &FieldDef, row: &Value) -> Option<RowView> {
    let object = row.as_object()?;
    let cells: Vec<CellView> = def
        .sub_fields
        .iter()
        .filter_map(|sub| {
            let value = object.get(&sub.name)?;
            Some(CellView {
                label: sub.label.clone(),
                html: html_of(sub, value)?,
            })
        })
        .collect();
    (!cells.is_empty()).then_some(RowView { cells })
}

/// The escaped HTML of `value` for `def`, or `None` when there is nothing to print.
fn html_of(def: &FieldDef, value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(true) => Some("1".to_owned()),
        Value::Bool(false) => None,
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => (!text.is_empty()).then(|| kses_post(text)),
        Value::Array(items) => match def.kind {
            FieldKindDef::Repeater(_) => {
                let rows: Vec<String> = items
                    .iter()
                    .filter_map(|row| row_view(def, row))
                    .map(|row| {
                        row.cells
                            .iter()
                            .map(|cell| format!("{}: {}", escape_html(&cell.label), cell.html))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .collect();
                (!rows.is_empty()).then(|| rows.join("; "))
            }
            _ => {
                let texts: Vec<String> = items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(text) => Some(kses_post(text)),
                        Value::Object(object) => object
                            .get("label")
                            .and_then(Value::as_str)
                            .map(kses_post),
                        _ => None,
                    })
                    .collect();
                (!texts.is_empty()).then(|| texts.join(", "))
            }
        },
        Value::Object(object) => {
            if object.contains_key("target") {
                // A link: its address (already made safe) and its text.
                let url = object.get("url").and_then(Value::as_str).unwrap_or_default();
                let title = object.get("title").and_then(Value::as_str).unwrap_or_default();
                if url.is_empty() {
                    return (!title.is_empty()).then(|| kses_post(title));
                }
                let text = if title.is_empty() { url } else { title };
                let target = object
                    .get("target")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
                    .map(|t| format!(" target=\"{}\"", escape_html(t)))
                    .unwrap_or_default();
                Some(format!(
                    "<a href=\"{}\"{target}>{}</a>",
                    escape_html(url),
                    kses_post(text)
                ))
            } else if object.contains_key("mime_type") {
                // An image from the media library: its address, alt text and size.
                let url = object.get("url").and_then(Value::as_str).unwrap_or_default();
                if url.is_empty() {
                    return None;
                }
                let alt = object.get("alt").and_then(Value::as_str).unwrap_or_default();
                Some(format!(
                    "<img src=\"{}\" alt=\"{}\">",
                    escape_html(url),
                    escape_html(alt)
                ))
            } else {
                object
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|label| !label.is_empty())
                    .map(kses_post)
            }
        }
    }
}
