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
//! A relationship prints its posts' titles, a taxonomy its term names, a user its display name, a
//! file a link to it and a gallery its images (as their formatted values give them). A sub-field
//! that holds rows (a repeater, group or flexible content field) is listed by its rows at any
//! depth (`CellView::rows`); a theme's partial decides how deep it prints them.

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

/// One row of a repeater, a flexible content field or a group: its sub-fields that have a value.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RowView {
    /// A flexible content row's layout name (ACF's `acf_fc_layout`); `None` for a repeater's row
    /// and for a group, which has one row.
    pub(crate) layout: Option<String>,
    /// The row's sub-fields, in the order of the field.
    pub(crate) cells: Vec<CellView>,
}

/// One sub-field of a row: its label, its escaped HTML, and for a sub-field that holds rows (a
/// repeater, group or flexible content field) its rows, at any depth.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CellView {
    /// The sub-field's label.
    pub(crate) label: String,
    /// The value as escaped HTML; empty for a sub-field that holds rows.
    pub(crate) html: String,
    /// The sub-field's rows; empty for any other sub-field.
    pub(crate) rows: Vec<RowView>,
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
            let value =
                match get_field_with(db, registry, post_id, &def.name, FieldOptions::default())
                    .await
                {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(FieldError::Database(e)) => return Err(e.into()),
                    Err(e) => {
                        log::warn!(
                            "the field `{}` of post {post_id} is unreadable: {e}",
                            def.name
                        );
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
    if holds_rows(def) {
        let rows = rows_of(def, &value);
        return (!rows.is_empty()).then_some(FieldView {
            name: def.name.clone(),
            label: def.label.clone(),
            html: String::new(),
            rows,
        });
    }
    let html = html_of(def, &value)?;
    Some(FieldView {
        name: def.name.clone(),
        label: def.label.clone(),
        html,
        rows: Vec::new(),
    })
}

/// Whether a field holds rows: a repeater, a group (one row) or a flexible content field.
fn holds_rows(def: &FieldDef) -> bool {
    matches!(
        def.kind,
        FieldKindDef::Repeater(_) | FieldKindDef::Group(_) | FieldKindDef::FlexibleContent(_)
    )
}

/// The rows of a field that holds rows, as ACF's loops read them: a repeater's rows, a group's
/// one row, a flexible content field's rows with their layout. Each row keeps the sub-fields that
/// have a value, and a sub-field's own rows are listed the same way, at any depth.
fn rows_of(def: &FieldDef, value: &Value) -> Vec<RowView> {
    match &def.kind {
        FieldKindDef::Group(_) => {
            let cells = row_cells(&def.sub_fields, value);
            (!cells.is_empty())
                .then_some(RowView {
                    layout: None,
                    cells,
                })
                .into_iter()
                .collect()
        }
        FieldKindDef::FlexibleContent(_) => value
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        let layout_name = row.get("acf_fc_layout").and_then(Value::as_str)?;
                        let layout = def.layouts.iter().find(|l| l.name == layout_name)?;
                        let cells = row_cells(&layout.sub_fields, row);
                        (!cells.is_empty()).then(|| RowView {
                            layout: Some(layout_name.to_owned()),
                            cells,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => value
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        let cells = row_cells(&def.sub_fields, row);
                        (!cells.is_empty()).then_some(RowView {
                            layout: None,
                            cells,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// The cells of `row` for `fields` (a repeater's, a group's or a layout's sub-fields) that have a
/// value, in the order of `fields`. A sub-field that holds rows gives its rows, as a field does.
fn row_cells(fields: &[FieldDef], row: &Value) -> Vec<CellView> {
    let Some(object) = row.as_object() else {
        return Vec::new();
    };
    fields
        .iter()
        .filter_map(|sub| {
            let value = object.get(&sub.name)?;
            if holds_rows(sub) {
                let rows = rows_of(sub, value);
                return (!rows.is_empty()).then(|| CellView {
                    label: sub.label.clone(),
                    html: String::new(),
                    rows,
                });
            }
            Some(CellView {
                label: sub.label.clone(),
                html: html_of(sub, value)?,
                rows: Vec::new(),
            })
        })
        .collect()
}

/// The escaped HTML of `value` for `def`, or `None` when there is nothing to print. An array of
/// items (other than a repeater's rows) prints each item, joined with ", ".
fn html_of(def: &FieldDef, value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(true) => Some("1".to_owned()),
        Value::Bool(false) => None,
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => (!text.is_empty()).then(|| kses_post(text)),
        Value::Array(items) => match def.kind {
            FieldKindDef::Repeater(_) => {
                let rows: Vec<String> = rows_of(def, value)
                    .into_iter()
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
                let texts: Vec<String> =
                    items.iter().filter_map(|item| html_of(def, item)).collect();
                (!texts.is_empty()).then(|| texts.join(", "))
            }
        },
        Value::Object(object) => object_html(object),
    }
}

/// The escaped HTML of one object a field formats to: a link, an attachment (an image, or a file's
/// link), a post's or a term's title or name, a user's name, or a choice's label. `None` for an
/// object of none of these shapes.
fn object_html(object: &serde_json::Map<String, Value>) -> Option<String> {
    let text = |key: &str| object.get(key).and_then(Value::as_str).unwrap_or_default();
    if object.contains_key("target") {
        // A link: its address (already made safe) and its text.
        let url = text("url");
        let title = text("title");
        if url.is_empty() {
            return (!title.is_empty()).then(|| kses_post(title));
        }
        let shown = if title.is_empty() { url } else { title };
        let target = object
            .get("target")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| format!(" target=\"{}\"", escape_html(t)))
            .unwrap_or_default();
        return Some(format!(
            "<a href=\"{}\"{target}>{}</a>",
            escape_html(url),
            kses_post(shown)
        ));
    }
    if let Some(mime) = object.get("mime_type").and_then(Value::as_str) {
        // An attachment from the media library: an image by its address and alt text, any other
        // file as a link to it.
        let url = text("url");
        if url.is_empty() {
            return None;
        }
        if mime.starts_with("image/") {
            return Some(format!(
                "<img src=\"{}\" alt=\"{}\">",
                escape_html(url),
                escape_html(text("alt"))
            ));
        }
        let shown = [text("title"), text("filename")]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or(url);
        return Some(format!(
            "<a href=\"{}\">{}</a>",
            escape_html(url),
            kses_post(shown)
        ));
    }
    if object.contains_key("post_title") {
        return (!text("post_title").is_empty()).then(|| kses_post(text("post_title")));
    }
    if object.contains_key("term_id") {
        return (!text("name").is_empty()).then(|| kses_post(text("name")));
    }
    if object.contains_key("user_login") {
        let shown = [text("display_name"), text("user_login")]
            .into_iter()
            .find(|t| !t.is_empty())?;
        return Some(kses_post(shown));
    }
    object
        .get("label")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .map(kses_post)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::types::LayoutDef;

    fn def(kind: FieldKindDef) -> FieldDef {
        FieldDef::new("field_x", "x", "X", kind)
    }

    /// Gap 9: a repeater nested three levels deep is listed by its rows at every level, each cell
    /// carrying its nested rows, as ACF's `get_sub_field` and `have_rows` loops reach it.
    #[test]
    fn a_repeater_nested_three_levels_deep_is_listed_by_its_rows_at_every_level() {
        let leaf = FieldDef::new("field_d", "d", "D", FieldKindDef::Text);
        let c = FieldDef::new("field_c", "c", "C", FieldKindDef::Repeater(Vec::new()))
            .with_sub_fields(vec![leaf]);
        let b = FieldDef::new("field_b", "b", "B", FieldKindDef::Repeater(Vec::new()))
            .with_sub_fields(vec![c]);
        let a = FieldDef::new("field_a", "a", "A", FieldKindDef::Repeater(Vec::new()))
            .with_sub_fields(vec![b]);
        let view = field_view(&a, json!([{"b": [{"c": [{"d": "deep"}]}]}]))
            .expect("the field has a value");
        let deep = &view.rows[0].cells[0].rows[0].cells[0].rows[0].cells[0];
        assert_eq!(deep.label, "D");
        assert_eq!(deep.html, "deep");
    }

    #[test]
    fn a_relationship_prints_its_post_titles_joined() {
        let posts = json!([
            {"ID": 1, "post_title": "Dune"},
            {"ID": 2, "post_title": "Emma"},
        ]);
        assert_eq!(
            html_of(&def(FieldKindDef::Relationship), &posts).as_deref(),
            Some("Dune, Emma")
        );
    }

    #[test]
    fn a_taxonomy_term_prints_its_name_and_a_user_its_display_name() {
        let term = json!({"term_id": 3, "name": "Science Fiction", "slug": "sf"});
        assert_eq!(
            html_of(&def(FieldKindDef::Taxonomy), &term).as_deref(),
            Some("Science Fiction")
        );
        let user = json!({"ID": 1, "user_login": "ada", "display_name": "Ada"});
        assert_eq!(
            html_of(&def(FieldKindDef::User), &user).as_deref(),
            Some("Ada")
        );
    }

    #[test]
    fn a_file_prints_a_link_and_an_image_an_img() {
        let file = json!({"url": "https://x.test/a.pdf", "title": "Guide", "mime_type": "application/pdf"});
        assert_eq!(
            html_of(&def(FieldKindDef::File), &file).as_deref(),
            Some("<a href=\"https://x.test/a.pdf\">Guide</a>")
        );
        let gallery = json!([
            {"url": "https://x.test/a.jpg", "alt": "A", "mime_type": "image/jpeg"},
            {"url": "https://x.test/b.png", "alt": "B", "mime_type": "image/png"},
        ]);
        assert_eq!(
            html_of(&def(FieldKindDef::Gallery), &gallery).as_deref(),
            Some(
                "<img src=\"https://x.test/a.jpg\" alt=\"A\">, <img src=\"https://x.test/b.png\" alt=\"B\">"
            )
        );
    }

    #[test]
    fn a_group_is_one_row_and_a_flexible_content_field_a_row_per_layout() {
        let mut group = def(FieldKindDef::Group(Vec::new()));
        group.sub_fields = vec![FieldDef::new(
            "field_city",
            "city",
            "City",
            FieldKindDef::Text,
        )];
        let view = field_view(&group, json!({"city": "Paris"})).unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].layout, None);
        assert_eq!(view.rows[0].cells[0].html, "Paris");

        let mut flexible = def(FieldKindDef::FlexibleContent(Vec::new()));
        flexible.layouts = vec![LayoutDef {
            key: "layout_image".into(),
            name: "image".into(),
            label: "Image".into(),
            sub_fields: vec![FieldDef::new(
                "field_caption",
                "caption",
                "Caption",
                FieldKindDef::Text,
            )],
            settings: serde_json::Map::new(),
        }];
        let view = field_view(
            &flexible,
            json!([{"acf_fc_layout": "image", "caption": "Rocket"}, {"acf_fc_layout": "gone"}]),
        )
        .unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].layout.as_deref(), Some("image"));
        assert_eq!(view.rows[0].cells[0].label, "Caption");
    }

    #[test]
    fn a_wysiwyg_value_is_escaped_as_the_content_is_kept() {
        assert_eq!(
            html_of(
                &def(FieldKindDef::Wysiwyg),
                &json!("<p>Hi <script>x</script></p>")
            )
            .as_deref(),
            Some(kses_post("<p>Hi <script>x</script></p>").as_str())
        );
    }
}
