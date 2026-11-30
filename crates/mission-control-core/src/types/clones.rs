//! Clone fields resolved for the screens and the values, as ACF reads them.
//!
//! A clone field reuses the fields of other groups, named by their keys (`field_…`) or the
//! keys of the groups (`group_…`). With ACF's `seamless` display (the default) the reused fields
//! take the clone's place in its group: each keeps its own name, so its value is stored and read
//! under that name, as if it were in the group. With the `group` display the clone stays one
//! field under its own name, and holds the reused fields as its sub-fields.
//!
//! The editor keeps the clone as written (its keys), so [`resolve_clones`] runs only where the
//! fields are read: the post screens, the front end and the values of a post.

use ignite_core::FieldKindDef;
use serde_json::Value;

use super::{FieldDef, FieldGroupDef};

/// The groups with their clone fields resolved (see the [module](self)). A clone that reaches
/// itself through the fields it reuses is dropped; a key that names no field or group adds
/// nothing.
pub fn resolve_clones(groups: &[FieldGroupDef]) -> Vec<FieldGroupDef> {
    groups
        .iter()
        .map(|group| {
            let mut resolved = group.clone();
            resolved.fields = resolve_fields(&group.fields, groups, &mut Vec::new());
            resolved
        })
        .collect()
}

/// Whether `field` is a clone: a clone kind, or one with the keys it reuses.
fn is_clone(field: &FieldDef) -> bool {
    matches!(field.kind, FieldKindDef::Clone(_)) || !field.clone.is_empty()
}

/// The fields of `fields` with their clones resolved; `stack` holds the clone keys being
/// resolved, so a clone reached again is skipped.
fn resolve_fields(
    fields: &[FieldDef],
    groups: &[FieldGroupDef],
    stack: &mut Vec<String>,
) -> Vec<FieldDef> {
    let mut out = Vec::new();
    for field in fields {
        if !is_clone(field) {
            out.push(resolve_children(field, groups, stack));
            continue;
        }
        if stack.contains(&field.key) || reaches(&field.key, field, groups) {
            continue;
        }
        stack.push(field.key.clone());
        let cloned = clone_targets(field, groups, stack);
        stack.pop();
        if setting(field, "display") == Some("group") {
            let mut group = field.clone();
            // ACF's `group` display makes the clone a group of the reused fields: stored and read
            // as a group (each sub-value under `{name}_{sub}`).
            group.kind = FieldKindDef::Group(cloned.iter().map(FieldDef::to_ignite).collect());
            group.sub_fields = cloned;
            out.push(group);
        } else {
            let prefix_name = flag(field, "prefix_name");
            let prefix_label = flag(field, "prefix_label");
            for mut sub in cloned {
                if prefix_name {
                    sub.name = format!("{}_{}", field.name, sub.name);
                }
                if prefix_label {
                    sub.label = format!("{} {}", field.label, sub.label);
                }
                out.push(sub);
            }
        }
    }
    out
}

/// `field` with its sub-fields and layouts resolved.
fn resolve_children(
    field: &FieldDef,
    groups: &[FieldGroupDef],
    stack: &mut Vec<String>,
) -> FieldDef {
    let mut resolved = field.clone();
    if !field.sub_fields.is_empty() {
        let subs = resolve_fields(&field.sub_fields, groups, stack);
        resolved = resolved.with_sub_fields(subs);
    }
    if !field.layouts.is_empty() {
        let layouts = field
            .layouts
            .iter()
            .map(|layout| {
                let mut layout = layout.clone();
                layout.sub_fields = resolve_fields(&layout.sub_fields, groups, stack);
                layout
            })
            .collect();
        resolved = resolved.with_layouts(layouts);
    }
    resolved
}

/// The fields a clone reuses: each group's fields, or the field with the key, resolved.
fn clone_targets(
    field: &FieldDef,
    groups: &[FieldGroupDef],
    stack: &mut Vec<String>,
) -> Vec<FieldDef> {
    let mut out = Vec::new();
    for key in &field.clone {
        if let Some(group) = groups.iter().find(|g| &g.key == key) {
            out.extend(resolve_fields(&group.fields, groups, stack));
        } else if let Some(target) = top_level_field(groups, key) {
            out.extend(resolve_fields(std::slice::from_ref(target), groups, stack));
        }
    }
    out
}

/// The top-level field of any group with `key`.
fn top_level_field<'a>(groups: &'a [FieldGroupDef], key: &str) -> Option<&'a FieldDef> {
    groups
        .iter()
        .flat_map(|g| g.fields.iter())
        .find(|f| f.key == key)
}

/// Whether the clone `field` (`key`) reaches itself through the fields it reuses, directly or
/// through other clones: such a clone adds nothing.
fn reaches(key: &str, field: &FieldDef, groups: &[FieldGroupDef]) -> bool {
    let mut seen: Vec<String> = Vec::new();
    let mut pending: Vec<&FieldDef> = Vec::new();
    let mut keys: Vec<&String> = field.clone.iter().collect();
    while let Some(next) = keys.pop() {
        if seen.contains(next) {
            continue;
        }
        seen.push(next.clone());
        if let Some(group) = groups.iter().find(|g| &g.key == next) {
            pending.extend(group.fields.iter());
        } else if let Some(target) = top_level_field(groups, next) {
            pending.push(target);
        }
        while let Some(target) = pending.pop() {
            if target.key == key {
                return true;
            }
            if is_clone(target) {
                keys.extend(target.clone.iter());
            }
        }
    }
    false
}

/// A setting of `field` as text, if it is set.
fn setting<'a>(field: &'a FieldDef, key: &str) -> Option<&'a str> {
    field.settings.get(key).and_then(Value::as_str)
}

/// Whether a setting of `field` is on.
fn flag(field: &FieldDef, key: &str) -> bool {
    matches!(field.settings.get(key), Some(Value::Bool(true)))
}
