//! Field group fields on the screens of a user, a term and the options page (MC-T09, gaps 1 and
//! 2), and on a post's screens. A group's fields show on a screen when the group's location
//! rules match it, and a value is saved on the record the screen edits, as ACF's `update_field`
//! saves it on `user_5`, `term_3` or `option`: the user's and the term's values are their meta,
//! and the options page's are options (see [`FieldLocation`]).
//!
//! A field's form input is named by its key, as the post screens name theirs ([`field_name`]).
//! The field is skipped, with a log line, when the screen cannot show it: a layout-only field
//! (a tab, accordion, message or separator, which store nothing), a password or lookup field (no
//! ACF equivalent for the form), a key that is no valid name, or a name another field has.

use std::collections::HashSet;

use ignite_core::{FieldDef as IgniteFieldDef, Row};
use orbit_orm::{Database, Error};
use serde_json::Value;

use crate::content::MetaError;
use crate::hooks::Hooks;
use crate::types::field_methods::update_filter;
use crate::types::field_storage::{FieldLocation, load_field, save_field, storage_rows};
use crate::types::resource::custom_field_name;
use crate::types::{FieldDef, FieldGroupDef, FieldKindDef, Registry, Rule, ScreenContext};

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
