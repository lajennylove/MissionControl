//! The `acf` key of a post or a term (Task 10.6), as ACF's REST output gives it: every field of
//! the field groups that match the object, keyed by the field's name, with its stored value, or
//! `null` when the field has none. ACF's `light` format (its `rest_api_format` default) gives the
//! stored value, so the values are read without `format_value`.
//!
//! An object that no group matches has an empty object. Groups that show in REST only, which ACF
//! checks with `show_in_rest`, are not a setting of Mission Control's groups yet, so every
//! matching group is shown.

use orbit_orm::Database;
use serde_json::{Map, Value};

use super::RestError;
use super::shared::database_error;
use crate::types::{
    FieldError, FieldLocation, FieldOptions, Registry, ScreenContext, get_field_with,
};

/// The `acf` values of the object at `location`, for the groups `context` matches.
///
/// # Errors
///
/// [`RestError`] when the database refuses a read. A stored value that cannot be read is left out
/// and logged, as the field's `null`.
pub(crate) async fn values(
    db: &Database,
    registry: &Registry,
    location: FieldLocation,
    context: &ScreenContext,
) -> Result<Map<String, Value>, RestError> {
    let options = FieldOptions {
        format: false,
        escape: false,
    };
    let mut values = Map::new();
    for group in registry.groups_for(context) {
        for def in &group.fields {
            let value =
                match get_field_with(db, registry, location.clone(), &def.name, options).await {
                    Ok(value) => value.unwrap_or(Value::Null),
                    Err(FieldError::Database(e)) => return Err(database_error(&e)),
                    Err(e) => {
                        log::warn!(
                            "the field `{}` of {location:?} is unreadable: {e}",
                            def.name
                        );
                        Value::Null
                    }
                };
            values.insert(def.name.clone(), value);
        }
    }
    Ok(values)
}
