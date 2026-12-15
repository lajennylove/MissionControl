//! Meta rows (plan sections 3 and 3.1): WordPress's serialised values become JSON, and each row
//! is written as WordPress's `add_term_meta` writes it, so a key may repeat.

use orbit_orm::{Error, Executor, Value, raw};
use serde_json::Value as Json;

use crate::php_value::{PhpValueError, php_value_to_json};
use crate::wxr::Meta;

/// The longest meta key the column holds (`meta_key` is 255 characters, as WordPress sizes it).
pub const KEY_MAX: usize = 255;

/// A row ready to write: its key and its value as JSON text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedMeta {
    pub key: String,
    pub value: Json,
    /// The value as the JSON text the table stores.
    pub json: String,
}

/// A row the importer does not write, with the reason. The report prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedMeta {
    pub key: String,
    pub reason: String,
}

/// Reads meta rows in order. A row with an empty key is ignored, as WordPress's importer ignores
/// it. A value that is not serialised PHP is kept as text, as WordPress's `maybe_unserialize`
/// keeps it. A value WordPress would make an object of, or too large to read, is dropped and
/// reported: Mission Control refuses objects on purpose (see `php_value`).
pub fn decode_meta(rows: &[Meta]) -> (Vec<DecodedMeta>, Vec<DroppedMeta>) {
    let mut decoded = Vec::with_capacity(rows.len());
    let mut dropped = Vec::new();
    for row in rows {
        if row.key.is_empty() {
            continue;
        }
        if row.key.chars().count() > KEY_MAX {
            dropped.push(DroppedMeta {
                key: row.key.clone(),
                reason: format!("the key is longer than {KEY_MAX} characters"),
            });
            continue;
        }
        match decode_value(&row.value) {
            Ok(value) => match serde_json::to_string(&value) {
                Ok(json) => decoded.push(DecodedMeta {
                    key: row.key.clone(),
                    value,
                    json,
                }),
                Err(e) => dropped.push(DroppedMeta {
                    key: row.key.clone(),
                    reason: format!("the value cannot be stored as JSON: {e}"),
                }),
            },
            Err(reason) => dropped.push(DroppedMeta {
                key: row.key.clone(),
                reason,
            }),
        }
    }
    (decoded, dropped)
}

/// The JSON value of one stored value, or the reason it is refused.
fn decode_value(text: &str) -> Result<Json, String> {
    match php_value_to_json(text.as_bytes()) {
        Ok(value) => Ok(value),
        // Not serialised PHP: WordPress keeps the text as it is.
        Err(PhpValueError::Malformed { .. }) => Ok(Json::String(text.to_owned())),
        Err(e) => Err(e.to_string()),
    }
}

/// Writes one meta row for term `term_id`. A key may repeat: each call adds a row.
///
/// # Errors
///
/// The database refused the row, for example a term that does not exist.
pub async fn add_term_meta(
    db: impl Executor<'_>,
    term_id: i64,
    key: &str,
    json: &str,
) -> Result<(), Error> {
    raw::execute(
        db,
        "INSERT INTO term_meta (term_id, meta_key, meta_value) VALUES (?, ?, ?)",
        &[Value::Int(term_id), Value::from(key), Value::from(json)],
    )
    .await?;
    Ok(())
}
