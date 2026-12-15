//! Field group fields on the screens of a user, a term and the options page (MC-T09, gaps 1 and
//! 2), and on a post's screens. A group's fields show on a screen when the group's location
//! rules match it, and a value is saved on the record the screen edits, as ACF's `update_field`
//! saves it on `user_5`, `term_3` or `option`: the user's and the term's values are their meta,
//! and the options page's are options (see [`FieldLocation`]).
//!
//! A field's form input is named by its key, as the post screens name theirs ([`field_name`]).
//!
//! **Groups that depend on the post (Task A7, G47).** A group with a rule on the post being
//! edited or on the signed-in user (`post_status`, `post_template`, `page_template`,
//! `current_user_role`, see [`depends_on_post`]) cannot be decided once for a post type, so it
//! is not one of the Ignite fields of the post screens. As WordPress builds the edit screen on
//! the server and ACF's `ACF_Form_Post::add_meta_boxes` adds a box for each group
//! `acf_get_field_groups` returns for the post (`post_id`, `post_type`), Mission Control
//! evaluates these groups for the post (its stored status, `auto-draft` read as `draft`, and
//! its stored `_wp_page_template`) and the signed-in user's roles each time the form is built,
//! and renders the matching groups as boxes of its own ([`post_boxes_html`]). Their inputs are
//! named as ACF names them, `acf[<field key>]`; Ignite's form parser collects them into one JSON
//! object under [`ACF_INPUT`], the one field the post resource declares for them, and the save
//! stores the fields of the groups located on the post as it was when the form was built
//! ([`save_post_boxes`]), as `ACF_Form_Post::save_post` accepts only the fields rendered for the
//! post or of groups located on it. A status or template changed by a save shows its groups on
//! the next load: ACF's browser check (`acf.screen`) does not watch the status; it does watch the
//! template, which Mission Control re-checks only on the next load.
//!
//! The boxes render the scalar kinds (text, textarea, number, email, URL, colour, select, radio,
//! true/false); a field of another kind in such a group is left out with a log line.
//! The field is skipped, with a log line, when the screen cannot show it: a layout-only field
//! (a tab, accordion, message or separator, which store nothing), a password or lookup field (no
//! ACF equivalent for the form), a key that is no valid name, or a name another field has.

use std::collections::HashSet;

use ignite_core::{FieldDef as IgniteFieldDef, Row};
use orbit_orm::{Database, Error, Model};
use serde_json::Value;

use crate::content::{MetaError, Post, get_post_meta};
use crate::hooks::Hooks;
use crate::types::field_methods::update_filter;
use crate::types::field_storage::{FieldLocation, load_field, save_field, storage_rows};
use crate::types::resource::custom_field_name;
use crate::types::{
    FieldDef, FieldGroupDef, FieldKindDef, Registry, Rule, ScreenContext, depends_on_post, matches,
    may_show_on_post_type, resolve_clones,
};

/// One field group field a screen shows: where its value is stored and the form input it is
/// edited through.
#[derive(Debug, Clone)]
pub struct LocationField {
    /// The key of the group the field is in.
    pub group: String,
    /// The form input's name: the field's key, as [`custom_field_name`] makes it.
    pub field: String,
    /// The field as its group defines it: its `name` is the meta key.
    pub def: FieldDef,
}

/// Why a field of a screen is left out of its form, or `None` when the field is shown. `names`
/// holds the names the screen's other fields have; a shown field's name is added to it.
fn field_name(def: &FieldDef, names: &mut HashSet<String>) -> Result<String, &'static str> {
    if def.is_layout_only() {
        // A tab, accordion, message or separator stores nothing and is no field to edit.
        return Err("it is a layout field, which stores nothing");
    }
    match def.kind {
        FieldKindDef::Password => {
            return Err(
                "ACF stores a password field as text and Ignite's password kind stores a hash",
            );
        }
        FieldKindDef::Lookup => return Err("ACF has no lookup field"),
        _ => {}
    }
    let Some(name) = custom_field_name(&def.key) else {
        return Err("its key is not a name Ignite accepts");
    };
    if !names.insert(name.clone()) {
        return Err("another field's key also maps to this name");
    }
    Ok(name)
}

/// The form field of `def` in `group` on the screen `screen`, with what the screen stores for
/// it. `None` when the field is left out (logged, as the post screens log it).
pub fn screen_field(
    screen: &str,
    group: &FieldGroupDef,
    def: FieldDef,
    names: &mut HashSet<String>,
) -> Option<(IgniteFieldDef, LocationField)> {
    let name = match field_name(&def, names) {
        Ok(name) => name,
        Err(reason) => {
            log::warn!(
                "The field `{}` ({}) of the field group `{}` is left out of the {screen} screens: \
                 {reason}.",
                def.name,
                def.key,
                group.key
            );
            return None;
        }
    };
    let mut ignite = def.to_ignite();
    ignite.name = name.clone();
    Some((
        ignite,
        LocationField {
            group: group.key.clone(),
            field: name,
            def,
        },
    ))
}

/// The form fields of `groups` on `screen`, in the groups' order.
pub fn screen_fields(
    screen: &str,
    groups: &[FieldGroupDef],
    names: &mut HashSet<String>,
) -> Vec<(IgniteFieldDef, LocationField)> {
    groups
        .iter()
        .flat_map(|group| {
            group
                .fields
                .iter()
                .filter_map(|def| screen_field(screen, group, def.clone(), names))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The fields of the groups whose location matches a term of `taxonomy`.
pub fn term_fields(
    registry: &Registry,
    taxonomy: &str,
    names: &mut HashSet<String>,
) -> Vec<(IgniteFieldDef, LocationField)> {
    let groups = registry.groups_for(&ScreenContext::term(taxonomy));
    screen_fields(&format!("`{taxonomy}` term"), &groups, names)
}

/// The fields of every group with a user role rule, on the user screen. Which of them show for a
/// user depends on the user's role ([`group_applies_to_user`]).
pub fn user_fields(
    registry: &Registry,
    names: &mut HashSet<String>,
) -> Vec<(IgniteFieldDef, LocationField)> {
    let groups: Vec<FieldGroupDef> = registry
        .all_field_groups()
        .into_iter()
        .filter(|group| {
            group
                .location
                .iter()
                .flatten()
                .any(|rule| matches!(Rule::from_location(rule), Some(Rule::User(_))))
        })
        .collect();
    screen_fields("user", &groups, names)
}

/// Whether the group `key` shows for a user with `roles` (its location rules match the user).
pub fn group_applies_to_user(registry: &Registry, key: &str, roles: &[String]) -> bool {
    let roles: Vec<&str> = roles.iter().map(String::as_str).collect();
    registry
        .groups_for(&ScreenContext::user(&roles))
        .iter()
        .any(|group| group.key == key)
}

fn meta_error(e: MetaError) -> Error {
    match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => Error::Database(orbit_orm::__sqlx::Error::Decode(Box::new(e))),
    }
}

/// The values of `fields` stored on `location`, by form input name (`Null` where nothing is
/// stored). A flexible content field is read in the form's shape.
///
/// # Errors
///
/// The database's error.
pub async fn load_values(
    db: &Database,
    location: &FieldLocation,
    fields: &[LocationField],
) -> Result<Row, Error> {
    let mut row = Row::new();
    for field in fields {
        let value = load_field(db, location, &field.def, "")
            .await
            .map_err(meta_error)?
            .unwrap_or(Value::Null);
        let value = if matches!(field.def.kind, FieldKindDef::FlexibleContent(_)) {
            crate::types::resource::flexible_form_rows(&field.def, value)
        } else {
            value
        };
        row.insert(field.field.clone(), value);
    }
    Ok(row)
}

/// Saves the values of `fields` that `input` carries on `location`. A field the input does not
/// carry is left as it is. The form's flexible rows are stored as ACF lays them out.
///
/// # Errors
///
/// The database's error.
pub async fn save_values(
    db: &Database,
    hooks: Option<&Hooks>,
    location: &FieldLocation,
    fields: &[LocationField],
    input: &Row,
) -> Result<(), Error> {
    for field in fields {
        let Some(value) = input.get(&field.field) else {
            continue;
        };
        let converted;
        let value = if matches!(field.def.kind, FieldKindDef::FlexibleContent(_)) {
            converted = storage_rows(value);
            &converted
        } else {
            value
        };
        // `mc_acf_update_value` runs on each value the user, term and options screens save, as
        // on a post, before the value is stored.
        let value = update_filter(hooks, &field.def, location, value.clone()).await;
        save_field(db, location, &field.def, "", &value)
            .await
            .map_err(meta_error)?;
    }
    Ok(())
}

/// The name of the post resource's field that carries the boxes' inputs: ACF's `acf`, whose
/// `acf[<field key>]` inputs Ignite's form parser collects into one JSON object.
pub const ACF_INPUT: &str = "acf";

/// The key, in the [`ACF_INPUT`] object, of the hidden input that lists the field keys the boxes
/// showed (comma-separated): a field sent blank is dropped by the form's parser, and is cleared
/// because it is listed.
pub const SHOWN_FIELDS: &str = "_fields";

/// The groups whose box depends on the post and that may show on a post of `post_type` (see
/// [`may_show_on_post_type`]), in [`Registry::groups_for`]'s order. Each post's form then shows
/// those that [`matches`] its screen.
pub fn post_dependent_groups(registry: &Registry, post_type: &str) -> Vec<FieldGroupDef> {
    let mut groups: Vec<_> = resolve_clones(&registry.all_field_groups())
        .into_iter()
        .filter(|g| depends_on_post(g) && may_show_on_post_type(g, post_type))
        .collect();
    groups.sort_by(|a, b| (a.menu_order, &a.title, &a.key).cmp(&(b.menu_order, &b.title, &b.key)));
    groups
}

/// The screen of the edit form of post `post_id` of `post_type` (`None`: the New screen, an
/// `auto-draft`), for a signed-in user with `roles`: the post's stored status and page template.
///
/// # Errors
///
/// The database's error.
pub async fn post_screen(
    db: &Database,
    post_type: &str,
    post_id: Option<i64>,
    roles: &[String],
) -> Result<ScreenContext, Error> {
    let roles: Vec<&str> = roles.iter().map(String::as_str).collect();
    let mut screen = ScreenContext::post(post_type).with_current_user_roles(&roles);
    let Some(id) = post_id else {
        return Ok(screen.with_post_status("auto-draft"));
    };
    if let Some(post) = Post::query().find(db, id).await? {
        screen = screen.with_post_status(post.status.as_str());
    }
    let template = match get_post_meta(db, id, "_wp_page_template").await {
        Ok(value) => value.and_then(|v| v.as_str().map(str::to_owned)),
        Err(MetaError::InvalidJson(_)) => None,
        Err(MetaError::Database(e)) => return Err(e),
    };
    Ok(screen.with_page_template(template.as_deref().unwrap_or("")))
}

/// Whether a box renders a field of `kind`.
fn box_kind(kind: &FieldKindDef) -> bool {
    matches!(
        kind,
        FieldKindDef::Text
            | FieldKindDef::Textarea
            | FieldKindDef::Number
            | FieldKindDef::Decimal(_)
            | FieldKindDef::Email
            | FieldKindDef::Url
            | FieldKindDef::Color
            | FieldKindDef::Select(_)
            | FieldKindDef::Radio(_)
            | FieldKindDef::Checkbox
    )
}

/// The fields of `group` its box shows, each with its input name (the key).
fn box_fields(group: &FieldGroupDef) -> Vec<LocationField> {
    group
        .fields
        .iter()
        .filter(|def| !def.is_layout_only())
        .filter_map(|def| {
            let Some(field) = custom_field_name(&def.key).filter(|_| box_kind(&def.kind)) else {
                log::warn!(
                    "The field `{}` ({}) of the field group `{}` is left out of its box on the \
                     post screens: its kind or key is not one the box renders.",
                    def.name,
                    def.key,
                    group.key
                );
                return None;
            };
            Some(LocationField {
                group: group.key.clone(),
                field,
                def: def.clone(),
            })
        })
        .collect()
}

/// `text` with HTML's special characters escaped, for text and attribute values.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A stored value as the text of an input.
fn input_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Whether a stored true/false value is true.
fn is_true(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => matches!(s.trim(), "1" | "true" | "on"),
        _ => false,
    }
}

/// The input of `field`, holding `value`.
fn field_html(field: &LocationField, value: &Value) -> String {
    let def = &field.def;
    let name = escape(&format!("{ACF_INPUT}[{}]", def.key));
    let id = escape(&format!("acf-{}", def.key));
    let label = escape(&def.label);
    let required = if def.required { " *" } else { "" };
    let text = escape(&input_text(value));
    let input = |kind: &str| {
        format!(r#"<input class="ig-input" id="{id}" name="{name}" type="{kind}" value="{text}">"#)
    };
    let control = match &def.kind {
        FieldKindDef::Checkbox => {
            let checked = if is_true(value) { " checked" } else { "" };
            return format!(
                r#"<div class="acf-field" data-key="{key}"><label class="flex items-center gap-2 text-sm font-semibold text-heading"><input type="checkbox" class="h-4 w-4 rounded border-bordergray text-primary focus:ring-primary" id="{id}" name="{name}" value="1"{checked}> {label}</label></div>"#,
                key = escape(&def.key)
            );
        }
        FieldKindDef::Textarea => {
            format!(
                r#"<textarea class="ig-input min-h-32" id="{id}" name="{name}">{text}</textarea>"#
            )
        }
        FieldKindDef::Number => input("number"),
        FieldKindDef::Decimal(_) => format!(
            r#"<input class="ig-input" id="{id}" name="{name}" type="number" step="any" value="{text}">"#
        ),
        FieldKindDef::Email => input("email"),
        FieldKindDef::Url => input("url"),
        FieldKindDef::Color => input("color"),
        FieldKindDef::Select(choices) => {
            let current = input_text(value);
            let mut html = format!(
                r#"<select class="ig-input" id="{id}" name="{name}"><option value="">- Select -</option>"#
            );
            for (choice, text) in choices {
                let selected = if *choice == current { " selected" } else { "" };
                html.push_str(&format!(
                    r#"<option value="{}"{selected}>{}</option>"#,
                    escape(choice),
                    escape(text)
                ));
            }
            html.push_str("</select>");
            html
        }
        FieldKindDef::Radio(choices) => {
            let current = input_text(value);
            let mut html = format!(r#"<div class="grid gap-2" id="{id}" role="radiogroup">"#);
            for (choice, text) in choices {
                let checked = if *choice == current { " checked" } else { "" };
                html.push_str(&format!(
                    r#"<label class="flex items-center gap-2 text-sm"><input type="radio" class="h-4 w-4 border-bordergray text-primary focus:ring-primary" name="{name}" value="{}"{checked}> {}</label>"#,
                    escape(choice),
                    escape(text)
                ));
            }
            html.push_str("</div>");
            html
        }
        _ => input("text"),
    };
    let instructions = if def.instructions.is_empty() {
        String::new()
    } else {
        format!(
            r#"<p class="mt-1.5 mb-0 text-sm">{}</p>"#,
            escape(&def.instructions)
        )
    };
    format!(
        r#"<div class="acf-field" data-key="{key}"><label class="ig-label" for="{id}">{label}{required}</label>{control}{instructions}</div>"#,
        key = escape(&def.key)
    )
}

/// The boxes of the `groups` that match `screen`, as the edit form of post `post_id` shows them
/// (`None`: the New screen, whose fields hold their default values): one card per group, with
/// its title and its fields holding their stored values, and the hidden list of the fields
/// shown ([`SHOWN_FIELDS`]). Empty when no group matches.
///
/// # Errors
///
/// The database's error.
pub async fn post_boxes_html(
    db: &Database,
    groups: &[FieldGroupDef],
    screen: &ScreenContext,
    post_id: Option<i64>,
) -> Result<String, Error> {
    let mut html = String::new();
    let mut shown: Vec<String> = Vec::new();
    for group in groups.iter().filter(|g| matches(g, screen)) {
        let fields = box_fields(group);
        let values = match post_id {
            Some(id) => load_values(db, &FieldLocation::Post(id), &fields).await?,
            None => fields
                .iter()
                .map(|f| (f.field.clone(), f.def.default_value.clone()))
                .collect(),
        };
        html.push_str(&format!(
            r#"<section class="ig-card grid min-w-0 gap-5 acf-postbox" id="acf-{key}" data-mc-field-group="{key}"><header><h2 class="m-0">{title}</h2></header>"#,
            key = escape(&group.key),
            title = escape(&group.title)
        ));
        for field in &fields {
            let value = values.get(&field.field).cloned().unwrap_or(Value::Null);
            html.push_str(&field_html(field, &value));
            shown.push(field.def.key.clone());
        }
        html.push_str("</section>");
    }
    if !html.is_empty() {
        html.push_str(&format!(
            r#"<input type="hidden" name="{ACF_INPUT}[{SHOWN_FIELDS}]" value="{}">"#,
            escape(&shown.join(","))
        ));
    }
    Ok(html)
}

/// The value of `field` from the text the form sent, `None` when it cannot be stored (a number
/// that is not one, a choice that is not offered: the stored value stays).
fn sent_value(field: &LocationField, text: &str) -> Option<Value> {
    let text = text.trim();
    Some(match &field.def.kind {
        FieldKindDef::Checkbox => Value::Bool(matches!(text, "1" | "on" | "true")),
        FieldKindDef::Number | FieldKindDef::Decimal(_) if !text.is_empty() => text
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| text.parse::<f64>().map(Value::from))
            .ok()?,
        FieldKindDef::Select(choices) | FieldKindDef::Radio(choices)
            if !text.is_empty() && !choices.iter().any(|(c, _)| c == text) =>
        {
            return None;
        }
        _ => Value::from(text),
    })
}

/// Saves on post `post_id` the box fields that `sent` (the [`ACF_INPUT`] value: its JSON object,
/// or the object's text) carries, for the `groups` that match `screen` (the post as the form
/// showed it). A field listed in [`SHOWN_FIELDS`] but not sent is saved blank (or false); a
/// field neither sent nor listed is left as stored. The fields of groups that do not match are
/// not saved, whatever is sent.
///
/// # Errors
///
/// The database's error.
pub async fn save_post_boxes(
    db: &Database,
    hooks: Option<&Hooks>,
    post_id: i64,
    groups: &[FieldGroupDef],
    screen: &ScreenContext,
    sent: &Value,
) -> Result<(), Error> {
    let object = match sent {
        Value::Object(object) => object.clone(),
        Value::String(text) if !text.trim().is_empty() => {
            match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(object)) => object,
                _ => return Ok(()),
            }
        }
        _ => return Ok(()),
    };
    let shown: HashSet<&str> = object
        .get(SHOWN_FIELDS)
        .and_then(Value::as_str)
        .map(|list| list.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let mut fields = Vec::new();
    let mut input = Row::new();
    for group in groups.iter().filter(|g| matches(g, screen)) {
        for field in box_fields(group) {
            let text = match object.get(&field.def.key) {
                Some(value) => input_text(value),
                None if shown.contains(field.def.key.as_str()) => String::new(),
                None => continue,
            };
            let Some(value) = sent_value(&field, &text) else {
                log::warn!(
                    "The value sent for the field `{}` of post {post_id} is not one it takes; \
                     its stored value is kept.",
                    field.def.name
                );
                continue;
            };
            input.insert(field.field.clone(), value);
            fields.push(field);
        }
    }
    save_values(db, hooks, &FieldLocation::Post(post_id), &fields, &input).await
}
