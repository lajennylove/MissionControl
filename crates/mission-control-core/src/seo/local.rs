//! Local SEO: the business, its address, phone and opening hours, and several locations, which
//! feed the LocalBusiness schema.
//!
//! The settings are the option [`OPTION`], edited on SEO > Local SEO: what every location shares
//! (the kind of business, its name, logo and profiles elsewhere, and whether the front page
//! prints the schema) and the list of locations, each with its own name, kind, contact details,
//! address, coordinates and opening hours (a row per day). A location's own value wins over
//! what all share, and the site's title is the name when neither has one.
//!
//! Each location is a LocalBusiness schema ([`schema_type`](super::schema_type) `local_business`)
//! with its own `@id` (`<site>/#local-business`, then `-2`, `-3`...): the front page prints
//! them all, and a schema of the editor takes one by its number (the `location` field).

use orbit_orm::{Database, Error};
use serde_json::{Map, Value, json};

use super::front::readable;
use super::schema::SchemaRow;
use crate::content::get_option;

/// The option that holds the settings.
pub const OPTION: &str = "mc_seo_local";

/// The days of the week, as the opening hours name them.
pub const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The fields a location and the shared settings have in common with the schema editor's
/// LocalBusiness block.
const SHARED: [&str; 14] = [
    "business_type",
    "name",
    "image",
    "logo",
    "url",
    "telephone",
    "email",
    "price_range",
    "street",
    "locality",
    "region",
    "postal_code",
    "country",
    "same_as",
];

/// The Local SEO settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Local {
    /// What every location shares, by field name.
    pub shared: Map<String, Value>,
    /// Whether the front page does not print the locations' schemas.
    pub hide_on_front_page: bool,
    /// The locations: their own values, by field name, with their hours.
    pub locations: Vec<Map<String, Value>>,
}

fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true" | "on"),
        Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
        _ => false,
    }
}

fn clean_text(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

fn rows(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(s)) => match serde_json::from_str(s) {
            Ok(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The opening hours of the rows `{day, opens, closes}` as the lines the schema reads
/// (`Monday 09:00-17:00`). A row that lacks the day, the opening time or the closing time is left
/// out: a schema needs all three.
pub fn hours_lines(hours: &[Value]) -> Vec<String> {
    hours
        .iter()
        .filter_map(|row| {
            let day = clean_text(row.get("day"))?;
            let opens = clean_text(row.get("opens"))?;
            let closes = clean_text(row.get("closes"))?;
            DAYS.contains(&day.as_str())
                .then(|| format!("{day} {opens}-{closes}"))
        })
        .collect()
}

impl Local {
    /// The settings of the option's value.
    pub fn from_value(value: &Value) -> Self {
        let Some(object) = value.as_object() else {
            return Self::default();
        };
        let read = |source: &Value| {
            let mut out = Map::new();
            for key in SHARED {
                if let Some(text) = clean_text(source.get(key)) {
                    out.insert(key.to_owned(), Value::String(text));
                }
            }
            for key in ["latitude", "longitude"] {
                if let Some(text) = clean_text(source.get(key)) {
                    out.insert(key.to_owned(), Value::String(text));
                }
            }
            out
        };
        let locations = rows(object.get("locations"))
            .iter()
            .filter(|row| row.is_object())
            .map(|row| {
                let mut location = read(row);
                let hours = rows(row.get("hours"));
                location.insert("hours".to_owned(), Value::Array(hours));
                location
            })
            .collect();
        Self {
            shared: read(value),
            hide_on_front_page: flag(object.get("hide_on_front_page")),
            locations,
        }
    }

    /// The values of each location's LocalBusiness schema: the shared values under the
    /// location's own, and the hours as lines.
    pub fn location_data(&self) -> Vec<Map<String, Value>> {
        self.locations
            .iter()
            .map(|location| {
                let mut data = self.shared.clone();
                for (key, value) in location {
                    if key != "hours" {
                        data.insert(key.clone(), value.clone());
                    }
                }
                let hours = match location.get("hours") {
                    Some(Value::Array(rows)) => hours_lines(rows),
                    _ => Vec::new(),
                };
                data.insert("opening_hours".to_owned(), Value::String(hours.join("\n")));
                data
            })
            .collect()
    }

    /// The LocalBusiness rows of the front page: one per location.
    pub fn front_rows(&self) -> Vec<SchemaRow> {
        if self.hide_on_front_page {
            return Vec::new();
        }
        self.location_data()
            .into_iter()
            .map(|data| SchemaRow::new("local_business", Value::Object(data)))
            .collect()
    }

    /// Reads the settings from the database.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        Ok(readable(get_option(db, OPTION).await)?
            .map(|v| Self::from_value(&v))
            .unwrap_or_default())
    }

    /// The settings as the option stores them.
    pub fn to_value(&self) -> Value {
        let mut object = self.shared.clone();
        object.insert(
            "hide_on_front_page".to_owned(),
            json!(self.hide_on_front_page),
        );
        object.insert(
            "locations".to_owned(),
            Value::Array(self.locations.iter().cloned().map(Value::Object).collect()),
        );
        Value::Object(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locations_values_win_over_the_shared_ones() {
        let local = Local::from_value(&json!({
            "business_type": "Restaurant", "name": "Chez Nous", "telephone": "111",
            "locations": [
                {"name": "Chez Nous Nord", "telephone": "222", "street": "1 Rue A",
                 "hours": [{"day": "Monday", "opens": "09:00", "closes": "17:00"},
                           {"day": "Tuesday", "opens": "09:00"}]},
                {"street": "2 Rue B"},
            ],
        }));
        let data = local.location_data();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0]["name"], "Chez Nous Nord");
        assert_eq!(data[0]["business_type"], "Restaurant");
        assert_eq!(data[0]["telephone"], "222");
        assert_eq!(data[0]["opening_hours"], "Monday 09:00-17:00");
        assert_eq!(data[1]["name"], "Chez Nous");
        assert_eq!(data[1]["telephone"], "111");
        assert_eq!(local.front_rows().len(), 2);
        let hidden = Local {
            hide_on_front_page: true,
            ..local
        };
        assert!(hidden.front_rows().is_empty());
    }

    #[test]
    fn settings_round_trip() {
        let local = Local::from_value(&json!({"name": "X", "locations": [{"street": "S"}]}));
        assert_eq!(Local::from_value(&local.to_value()), local);
    }
}
