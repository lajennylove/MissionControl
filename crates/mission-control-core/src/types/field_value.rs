//! Reading a field's value in code, typed: ACF's `get_field` (design 5.3).
//!
//! [`get_field`] does what ACF's `get_field` does through `acf_get_field` and
//! `acf_get_value`, and decodes the value into the type the caller asks for, so a theme writes
//! `get_field::<String>(db, &registry, &post, "venue")` where ACF writes
//! `get_field('venue', $post)`:
//!
//! 1. It reads the post meta stored under the name (its first value, if the key repeats).
//! 2. When the post has no value, it resolves the field by name across **all** the field
//!    groups in use ([`Registry::all_field_groups`]), as `acf_get_field($name)` does: no
//!    location check, so the group need not apply to the post, and an inactive group's field
//!    counts too. The first top-level field with the name wins, the groups taken in ACF's
//!    order of groups: `menu_order`, then title, then key (the key makes the order stable).
//! 3. When that field has a `default_value`, it gives the default, as `acf_get_value` does,
//!    first made the type the field's kind stores ([`FieldDef::typed_default`]): a
//!    `true_false` default of `0` or `"1"` is a boolean, a number's `"100"` is a number, a
//!    select's `false` is none. A stored value, `null` included, wins over the default.
//! 4. When no group defines the name, or its field has no default, it gives `None`.
//!
//! A value that does not decode into `T` is a [`FieldError::Type`], the default included.
//!
//! The registry is an argument the plan's sketch (`get_field::<T>(post, "name")`) does not
//! have: ACF finds the groups through its global store, which Mission Control passes
//! explicitly (Ruling R93).
//!
//! Formatting is ACF's `format_value` for the kinds in [`super::field_format`] (a select's
//! `return_format`, a date's, an image's, a textarea's `new_lines`, and the rows of a repeater);
//! [`get_field_with`] turns it off. [`get_field`] formats by default, as ACF's does, and decodes
//! the result. An empty-string `default_value`, which ACF writes for a field without one, counts as
//! none (Ruling R96), where ACF would return `""`.

use std::any::type_name;
use std::fmt;

use orbit_orm::{Database, Error};
use serde::de::DeserializeOwned;

use serde_json::Value;

use super::clones::resolve_clones;
use super::definition::FieldDef;
use super::field_format::{Formatting, escape_value, format_value, home_url};
use super::field_storage::{FieldLocation, is_structured, load_field};
use super::registry::Registry;
use crate::content::{MetaError, Post};
use crate::hooks::names::{MC_ACF_FORMAT_VALUE, MC_ACF_LOAD_VALUE};
use crate::hooks::payloads::FieldFilterArgs;

/// Why a field's value was not read.
#[derive(Debug)]
#[non_exhaustive]
pub enum FieldError {
    /// The value is there, but is not the type asked for.
    Type {
        /// The field's name.
        field: String,
        /// The type asked for, as Rust names it (`i64`, `alloc::string::String`, ...).
        expected: &'static str,
        /// Why the value does not decode.
        source: serde_json::Error,
    },
    /// The stored text is not JSON, so the value was not written by Mission Control.
    InvalidJson(serde_json::Error),
    /// The database refused the query.
    Database(Error),
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type {
                field,
                expected,
                source,
            } => write!(f, "the field `{field}` is not a `{expected}`: {source}"),
            Self::InvalidJson(e) => write!(f, "the field's stored value is not valid JSON: {e}"),
            Self::Database(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FieldError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Type { source, .. } | Self::InvalidJson(source) => Some(source),
            Self::Database(e) => Some(e),
        }
    }
}

impl From<Error> for FieldError {
    fn from(e: Error) -> Self {
        Self::Database(e)
    }
}

impl From<MetaError> for FieldError {
    fn from(e: MetaError) -> Self {
        match e {
            MetaError::InvalidJson(e) => Self::InvalidJson(e),
            MetaError::Database(e) => Self::Database(e),
        }
    }
}

/// The post whose field is read: its id, or the post. ACF's `$post_id` argument, for posts.
pub trait FieldOwner {
    /// The post's id.
    fn post_id(&self) -> i64;

    /// The record the value is stored on: the post, unless the owner is another location.
    fn location(&self) -> FieldLocation {
        FieldLocation::Post(self.post_id())
    }
}

impl FieldOwner for FieldLocation {
    fn post_id(&self) -> i64 {
        match self {
            FieldLocation::Post(id) => *id,
            _ => 0,
        }
    }

    fn location(&self) -> FieldLocation {
        self.clone()
    }
}

impl FieldOwner for i64 {
    fn post_id(&self) -> i64 {
        *self
    }
}

impl FieldOwner for Post {
    fn post_id(&self) -> i64 {
        self.id
    }
}

impl<T: FieldOwner + ?Sized> FieldOwner for &T {
    fn post_id(&self) -> i64 {
        (**self).post_id()
    }

    fn location(&self) -> FieldLocation {
        (**self).location()
    }
}

/// How a field's value is read (ACF's `$format_value` and `$escape_html`).
///
/// `format` is on by default, as ACF's `get_field` is: the value is the one the field's
/// `return_format` and `new_lines` give ([`super::field_format`]). `escape` needs `format`; ACF's
/// `get_field` returns `false` when it is asked without it, and so does [`get_field_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldOptions {
    /// Whether the value is formatted by the field's settings.
    pub format: bool,
    /// Whether the formatted value is escaped for printing.
    pub escape: bool,
}

impl Default for FieldOptions {
    /// `format` on and `escape` off: ACF's defaults for `get_field`.
    fn default() -> Self {
        Self {
            format: true,
            escape: false,
        }
    }
}

/// The value of the field `name` of `post`, decoded into `T`, as ACF's `get_field` with its
/// defaults ([`FieldOptions::default`]): the formatted value, or `None` (ACF's `null`). See the
/// [module](self) for how the field is resolved and [`get_field_with`] for the options.
///
/// ```ignore
/// use mission_control_core::types::get_field;
///
/// let venue: Option<String> = get_field::<String>(&db, &registry, &post, "venue").await?;
/// let seats = get_field::<i64>(&db, &registry, post.id, "seats").await?.unwrap_or(0);
/// ```
///
/// # Errors
///
/// [`FieldError::Type`] when the value (or the default) is not a `T`, naming the field and the
/// type; [`FieldError::InvalidJson`] when the stored text is not JSON; the database's error.
pub async fn get_field<T: DeserializeOwned>(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
) -> Result<Option<T>, FieldError> {
    let Some(value) = get_field_with(db, registry, post, name, FieldOptions::default()).await?
    else {
        return Ok(None);
    };
    serde_json::from_value(value)
        .map(Some)
        .map_err(|source| FieldError::Type {
            field: name.to_owned(),
            expected: type_name::<T>(),
            source,
        })
}

/// The value of the field `name` of `post` as JSON, read with `options`: the stored value, or the
/// default of the field, then formatted and escaped as asked. `None` is ACF's `null`, and also
/// `escape` without `format` (ACF's `false`, with a warning in the log).
///
/// # Errors
///
/// [`FieldError::InvalidJson`] when the stored text is not JSON; the database's error.
pub async fn get_field_with(
    db: &Database,
    registry: &Registry,
    post: impl FieldOwner,
    name: &str,
    options: FieldOptions,
) -> Result<Option<Value>, FieldError> {
    if options.escape && !options.format {
        log::warn!("get_field(`{name}`): escape_html needs format_value, so there is no value");
        return Ok(None);
    }
    let owner = post.location();
    let def = field_for(db, registry, &owner, name).await?;
    let stored = match &def {
        // A repeater's rows are read from its sub-field values (see `field_storage`).
        Some(def) if is_structured(def) => load_field(db, &owner, def, "").await?,
        _ => owner.get(db, name).await?,
    };
    let value = match stored {
        Some(value) => value,
        None => match def.as_ref().and_then(FieldDef::typed_default) {
            Some(default) => default,
            None => return Ok(None),
        },
    };
    let value = match (&def, registry.hooks()) {
        (Some(def), Some(hooks)) => {
            let args = FieldFilterArgs::new(&def.name, &def.key, &owner.acf_id());
            hooks.mc_apply_filter(MC_ACF_LOAD_VALUE, value, args).await
        }
        _ => value,
    };
    if value.is_null() {
        return Ok(None);
    }
    if !options.format {
        return Ok(Some(value));
    }
    let value = match &def {
        Some(def) => {
            let home = home_url(db).await?;
            let cx = Formatting {
                db,
                home: &home,
                hooks: registry.hooks(),
            };
            match format_value(&cx, def, value).await? {
                // A post, term or user that is gone has no value.
                Value::Null => return Ok(None),
                formatted => formatted,
            }
        }
        None => value,
    };
    let value = match (&def, registry.hooks()) {
        (Some(def), Some(hooks)) => {
            let args = FieldFilterArgs::new(&def.name, &def.key, &owner.acf_id());
            hooks
                .mc_apply_filter(MC_ACF_FORMAT_VALUE, value, args)
                .await
        }
        _ => value,
    };
    Ok(Some(match (&def, options.escape) {
        (Some(def), true) => escape_value(def, value),
        _ => value,
    }))
}

/// The top-level field named `name` of the first group, in ACF's order of groups
/// (`menu_order`, title, key), that has one: any group in use, as `acf_get_field($name)`
/// searches by name.
fn resolve_field(registry: &Registry, name: &str) -> Option<FieldDef> {
    find_field(registry, |field| field.name == name)
}

/// The first top-level field that `matches`, in ACF's order of groups.
fn find_field(registry: &Registry, matches: impl Fn(&FieldDef) -> bool) -> Option<FieldDef> {
    top_level_fields(registry)
        .into_iter()
        .find(|field| matches(field))
}

/// Every top-level field of the groups in use, in ACF's order of groups (`menu_order`, title,
/// key).
pub(crate) fn top_level_fields(registry: &Registry) -> Vec<FieldDef> {
    let mut groups = resolve_clones(&registry.all_field_groups());
    groups.sort_by(|a, b| (a.menu_order, &a.title, &a.key).cmp(&(b.menu_order, &b.title, &b.key)));
    groups.into_iter().flat_map(|group| group.fields).collect()
}

/// The field `name` of `post` resolves to, as ACF's `acf_maybe_get_field` does: the field whose
/// key the post's reference row `_name` holds, else the first field with the name.
pub(crate) async fn field_for(
    db: &Database,
    registry: &Registry,
    owner: &FieldLocation,
    name: &str,
) -> Result<Option<FieldDef>, FieldError> {
    let reference = owner.get(db, &format!("_{name}")).await?;
    if let Some(key) = reference.as_ref().and_then(Value::as_str)
        && let Some(def) = find_field(registry, |field| field.key == key)
    {
        return Ok(Some(def));
    }
    Ok(resolve_field(registry, name))
}
