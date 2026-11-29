//! The formats ACF's `format_value` applies when a field is read (MC-T09, decision Q2): a select,
//! checkbox list or radio by its `return_format`, a date picker by its `return_format` (`d/m/Y`
//! by default), a textarea by `new_lines` (`br`), a link by `return_format`, an image by its
//! `return_format` (`array` by default), and a repeater's rows by each sub-field's format.
//!
//! `escape` is ACF's `escape_html`: a string is run through `kses_post` (the allowed tags of
//! `allowedposttags`, which is what `acf_esc_html` does), and a URL through `esc_url`'s rule
//! ([`safe_url`]), so the value can be printed.
//!
//! Not done, as ACF does them: wysiwyg's `acf_the_content` (autop and shortcodes), a textarea's
//! `wpautop`, and the attachment array's full set of keys (sizes, filename, filesize, ...). Those
//! kinds are read as stored, and the gap is listed in `docs/mc-t09-acf.md`.

use chrono::{Datelike, NaiveDate};
use orbit_orm::Database;
use serde_json::{Map, Value, json};

use super::definition::{FieldDef, FieldKindDef};
use super::field_value::FieldError;
use crate::content::get_option;
use crate::media::{AttachmentError, get_attachment};
use crate::theme::safe_url;

/// The `return_format` the field sets, or `default` when it sets none.
fn return_format(def: &FieldDef, default: &str) -> String {
    def.settings
        .get("return_format")
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_owned()
}

/// A choice value in `format`: the value as stored, its label, or both (`array`). A value that is
/// not a choice gives its own text as the label, as ACF's select does.
fn choice(choices: &[(String, String)], value: &Value, format: &str) -> Value {
    let Some(text) = value.as_str() else {
        return value.clone();
    };
    let label = choices
        .iter()
        .find(|(stored, _)| stored == text)
        .map_or(text, |(_, label)| label.as_str());
    match format {
        "label" => json!(label),
        "array" => json!({"value": text, "label": label}),
        _ => value.clone(),
    }
}

/// PHP's `date()` for the letters a `return_format` commonly uses (`d j m n Y y F M l D`, with `\`
/// escaping the next character); any other character is written as it is. `None` when `ymd` is
/// not `Ymd`.
pub(crate) fn php_date(ymd: &str, format: &str) -> Option<String> {
    let date = NaiveDate::parse_from_str(ymd, "%Y%m%d").ok()?;
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(letter) = chars.next() {
        match letter {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            'd' => out += &format!("{:02}", date.day()),
            'j' => out += &date.day().to_string(),
            'm' => out += &format!("{:02}", date.month()),
            'n' => out += &date.month().to_string(),
            'Y' => out += &date.year().to_string(),
            'y' => out += &format!("{:02}", date.year().rem_euclid(100)),
            'F' => out += &date.format("%B").to_string(),
            'M' => out += &date.format("%b").to_string(),
            'l' => out += &date.format("%A").to_string(),
            'D' => out += &date.format("%a").to_string(),
            other => out.push(other),
        }
    }
    Some(out)
}

/// WordPress's `nl2br`: a line break gets `<br />` before it, `\r\n` as one break.
fn nl2br(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(letter) = chars.next() {
        match letter {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                out += "<br />\r\n";
            }
            '\n' => out += "<br />\n",
            other => out.push(other),
        }
    }
    out
}

/// The image of attachment `id` in `format` (`array`, `url` or `id`), as ACF's image field
/// returns it. `null` when the attachment is gone or is not an image.
async fn image(db: &Database, home: &str, id: &Value, format: &str) -> Result<Value, FieldError> {
    let Some(id) = id
        .as_i64()
        .or_else(|| id.as_str().and_then(|s| s.trim().parse().ok()))
    else {
        return Ok(Value::Null);
    };
    let attachment = match get_attachment(db, id).await {
        Ok(Some(attachment)) if attachment.mime_type.starts_with("image/") => attachment,
        Ok(_) => return Ok(Value::Null),
        Err(AttachmentError::Database(e)) => return Err(e.into()),
        Err(_) => return Ok(Value::Null),
    };
    let url = format!(
        "{home}{}/{}",
        crate::rest::media::UPLOADS_PATH,
        attachment.file
    );
    match format {
        "url" => Ok(json!(url)),
        "id" => Ok(json!(attachment.id)),
        _ => {
            let mut array = Map::new();
            array.insert("id".into(), json!(attachment.id));
            array.insert("title".into(), json!(attachment.title));
            array.insert("alt".into(), json!(attachment.alt));
            array.insert("caption".into(), json!(attachment.caption));
            array.insert("mime_type".into(), json!(attachment.mime_type));
            array.insert("url".into(), json!(url));
            let (width, height) = attachment
                .metadata
                .as_ref()
                .map_or((Value::Null, Value::Null), |m| {
                    (json!(m.width), json!(m.height))
                });
            array.insert("width".into(), width);
            array.insert("height".into(), height);
            Ok(Value::Object(array))
        }
    }
}

/// `value` of the field `def` in the format ACF applies to the kind, `home` being the site's
/// address for an image's URL. A repeater formats each sub-field of each row.
///
/// # Errors
///
/// The database's error, read for an image.
pub(crate) async fn format_value(
    db: &Database,
    home: &str,
    def: &FieldDef,
    value: Value,
) -> Result<Value, FieldError> {
    if value.is_null() {
        return Ok(value);
    }
    Ok(match &def.kind {
        FieldKindDef::Select(choices) | FieldKindDef::Radio(choices) => {
            choice(choices, &value, &return_format(def, "value"))
        }
        FieldKindDef::CheckboxList(choices) => {
            let format = return_format(def, "value");
            match value {
                Value::Array(items) => Value::Array(
                    items
                        .iter()
                        .map(|item| choice(choices, item, &format))
                        .collect(),
                ),
                other => other,
            }
        }
        FieldKindDef::Date => match value.as_str() {
            Some(ymd) => php_date(ymd, &return_format(def, "d/m/Y")).map_or(value.clone(), Value::from),
            None => value,
        },
        FieldKindDef::Textarea => match (value.as_str(), def.settings.get("new_lines")) {
            (Some(text), Some(lines)) if lines == "br" => Value::from(nl2br(text)),
            _ => value,
        },
        FieldKindDef::Link => match return_format(def, "array").as_str() {
            "url" => value.get("url").cloned().unwrap_or(Value::Null),
            _ => value,
        },
        FieldKindDef::Image => image(db, home, &value, &return_format(def, "array")).await?,
        FieldKindDef::Repeater(_) => {
            let mut rows = match value {
                Value::Array(rows) => rows,
                other => return Ok(other),
            };
            for row in &mut rows {
                let Value::Object(object) = row else { continue };
                for sub in &def.sub_fields {
                    if let Some(sub_value) = object.remove(&sub.name) {
                        let formatted =
                            Box::pin(format_value(db, home, sub, sub_value)).await?;
                        object.insert(sub.name.clone(), formatted);
                    }
                }
            }
            Value::Array(rows)
        }
        _ => value,
    })
}

/// `value` escaped for printing, as ACF's `escape_html` does: each string through `kses_post`, and
/// a URL (a string of a `url` or `link` field, or under a `url` or `link` key) through
/// [`safe_url`].
pub(crate) fn escape_value(def: &FieldDef, value: Value) -> Value {
    if matches!(def.kind, FieldKindDef::Url | FieldKindDef::Link) {
        if let Some(url) = value.as_str() {
            return json!(safe_url(url));
        }
    }
    escape_tree(value, None)
}

fn escape_tree(value: Value, key: Option<&str>) -> Value {
    match value {
        Value::String(text) => match key {
            Some("url" | "link") => Value::from(safe_url(&text)),
            _ => Value::from(crate::content::kses_post(&text)),
        },
        Value::Array(items) => Value::Array(items.into_iter().map(|v| escape_tree(v, None)).collect()),
        Value::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(k, v)| {
                    let escaped = escape_tree(v, Some(&k));
                    (k, escaped)
                })
                .collect(),
        ),
        other => other,
    }
}

/// The site's address, the start of an image's URL: the `home` option, or empty.
pub(crate) async fn home_url(db: &Database) -> Result<String, FieldError> {
    match get_option(db, "home").await {
        Ok(Some(Value::String(home))) => Ok(home.trim_end_matches('/').to_owned()),
        Ok(_) => Ok(String::new()),
        Err(crate::content::MetaError::Database(e)) => Err(e.into()),
        Err(crate::content::MetaError::InvalidJson(_)) => Ok(String::new()),
    }
}
