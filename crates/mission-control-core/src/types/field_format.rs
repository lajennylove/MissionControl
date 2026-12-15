//! The formats ACF's `format_value` applies when a field is read (MC-T09, decision Q2): a select,
//! checkbox list or radio by its `return_format`, a date picker by its `return_format` (`d/m/Y`
//! by default), a textarea by `new_lines` (`br` or `wpautop`), a wysiwyg field through the
//! `the_content` filters (ACF's `acf_the_content`: paragraphs and shortcodes), a link by
//! `return_format`, an image or a file by its `return_format` (`array` by default), a gallery as
//! its images, a post object or a relationship as its posts, a taxonomy as its terms, a user as
//! the user, and a repeater's rows by each sub-field's format.
//!
//! The values of the post, term and user kinds are the arrays of the fields ACF's arrays carry for
//! them (the keys of `WP_Post`, `WP_Term` and the user's array); a post, term or user that no
//! longer exists gives no value, where ACF gives `false` or `null`.
//!
//! `escape` is ACF's `escape_html`: a string is run through `kses_post` (the allowed tags of
//! `allowedposttags`, which is what `acf_esc_html` does), and a URL through `esc_url`'s rule
//! ([`safe_url`]), so the value can be printed.
//!
//! Not done, as ACF does them: the attachment array's sizes, filesize, link and author keys, and a
//! user array's registration date. Those are left out, and the gap is listed in
//! `docs/mc-t09-acf.md`.

use std::borrow::Cow;

use chrono::{Datelike, NaiveDate};
use orbit_orm::{Database, Model, Value as Sql, raw};
use serde_json::{Map, Value, json};

use super::definition::{FieldDef, FieldKindDef};
use super::field_value::FieldError;
use crate::content::{Post, Taxonomy, Term, get_option, terms_by_term_id, wpautop};
use crate::hooks::{Hooks, THE_CONTENT};
use crate::media::get_attachment;
use crate::theme::safe_url;

/// What formatting a value needs: the database, the site's address (for an image's URL), and the
/// hooks whose `the_content` filters format a wysiwyg value, when the registry has them.
pub(crate) struct Formatting<'a> {
    /// The database the values are read from.
    pub(crate) db: &'a Database,
    /// The site's address, without a trailing slash; empty when none is set.
    pub(crate) home: &'a str,
    /// The `the_content` filters; `None` gives paragraphs only.
    pub(crate) hooks: Option<&'a Hooks>,
}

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

/// The id a stored value holds: a number, or its digits as text.
fn id_of(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The attachment `id` as ACF's attachment array, its URL, or its id, by `format` (`array`, `url`
/// or `id`). With `images_only`, a file that is not an image gives `null`, as ACF's image field
/// refuses it. `null` as well when the attachment is gone.
async fn attachment(
    cx: &Formatting<'_>,
    id: &Value,
    format: &str,
    images_only: bool,
) -> Result<Value, FieldError> {
    let Some(id) = id_of(id) else {
        return Ok(Value::Null);
    };
    let attachment = match get_attachment(cx.db, id).await {
        Ok(Some(attachment)) if !images_only || attachment.mime_type.starts_with("image/") => {
            attachment
        }
        Ok(_) => return Ok(Value::Null),
        Err(crate::media::AttachmentError::Database(e)) => return Err(e.into()),
        Err(_) => return Ok(Value::Null),
    };
    let url = format!(
        "{}{}/{}",
        cx.home,
        crate::rest::media::UPLOADS_PATH,
        attachment.file
    );
    match format {
        "url" => Ok(json!(url)),
        "id" => Ok(json!(attachment.id)),
        _ => {
            let (kind, subtype) = attachment
                .mime_type
                .split_once('/')
                .unwrap_or((attachment.mime_type.as_str(), ""));
            let filename = attachment.file.rsplit('/').next().unwrap_or_default();
            let mut array = Map::new();
            array.insert("ID".into(), json!(attachment.id));
            array.insert("id".into(), json!(attachment.id));
            array.insert("title".into(), json!(attachment.title));
            array.insert("filename".into(), json!(filename));
            array.insert("url".into(), json!(url));
            array.insert("alt".into(), json!(attachment.alt));
            array.insert("caption".into(), json!(attachment.caption));
            array.insert("description".into(), json!(attachment.description));
            array.insert("mime_type".into(), json!(attachment.mime_type));
            array.insert("type".into(), json!(kind));
            array.insert("subtype".into(), json!(subtype));
            let (width, height) = attachment
                .metadata
                .as_ref()
                .map_or((Value::Null, Value::Null), |m| {
                    (json!(m.width), json!(m.height))
                });
            array.insert("width".into(), width);
            array.insert("height".into(), height);
            // ACF's keys beyond the above (`wp_prepare_attachment_for_js`): the file's size, the
            // author's id as text, the attachment's page (WordPress's plain link) and, for an image,
            // each size with its URL, dimensions and orientation.
            let filesize = attachment
                .metadata
                .as_ref()
                .map_or(Value::Null, |m| json!(m.filesize));
            array.insert("filesize".into(), filesize);
            array.insert("author".into(), json!(attachment.author_id.to_string()));
            array.insert(
                "link".into(),
                json!(format!("{}/?attachment_id={}", cx.home, attachment.id)),
            );
            if let Some(metadata) = &attachment.metadata {
                let folder = attachment
                    .file
                    .rsplit_once('/')
                    .map_or(String::new(), |(folder, _)| format!("{folder}/"));
                let size_url = |file: &str| {
                    format!(
                        "{}{}/{folder}{file}",
                        cx.home,
                        crate::rest::media::UPLOADS_PATH
                    )
                };
                let described = |url: String, width: u32, height: u32| {
                    let orientation = if height > width {
                        "portrait"
                    } else {
                        "landscape"
                    };
                    json!({"url": url, "width": width, "height": height, "orientation": orientation})
                };
                let mut sizes = Map::new();
                for (name, size) in &metadata.sizes {
                    sizes.insert(
                        name.clone(),
                        described(size_url(&size.file), size.width, size.height),
                    );
                }
                sizes.insert(
                    "full".into(),
                    described(url.clone(), metadata.width, metadata.height),
                );
                array.insert("sizes".into(), Value::Object(sizes));
            }
            Ok(Value::Object(array))
        }
    }
}

/// The post `id` as ACF's post object (`WP_Post`'s fields), its id, by `format` (`object` or
/// `id`). `null` when there is no post with it.
async fn post_value(cx: &Formatting<'_>, id: &Value, format: &str) -> Result<Value, FieldError> {
    let Some(id) = id_of(id) else {
        return Ok(Value::Null);
    };
    let Some(post) = Post::query().find(cx.db, id).await? else {
        return Ok(Value::Null);
    };
    if format == "id" {
        return Ok(json!(post.id));
    }
    Ok(json!({
        "ID": post.id,
        "post_author": post.author_id,
        "post_title": post.title,
        "post_name": post.slug,
        "post_type": post.post_type,
        "post_status": post.status.as_str(),
        "post_excerpt": post.excerpt,
        "post_content": post.content,
        "post_parent": post.parent_id.unwrap_or(0),
        "menu_order": post.menu_order,
    }))
}

/// The posts of `value` (an id, or a list of ids) by [`post_value`], without the posts that are
/// gone; a single post gives its value, or `null`.
async fn posts_value(
    cx: &Formatting<'_>,
    value: &Value,
    format: &str,
    many: bool,
) -> Result<Value, FieldError> {
    match value {
        Value::Array(ids) => {
            let mut found = Vec::new();
            for id in ids {
                let formatted = post_value(cx, id, format).await?;
                if !formatted.is_null() {
                    found.push(formatted);
                }
            }
            Ok(Value::Array(found))
        }
        single if many => {
            let formatted = post_value(cx, single, format).await?;
            Ok(if formatted.is_null() {
                Value::Array(Vec::new())
            } else {
                Value::Array(vec![formatted])
            })
        }
        single => post_value(cx, single, format).await,
    }
}

/// The terms of taxonomy `name` that `value` holds, as ACF's taxonomy field gives them by `format`
/// (`id` by default, or `object`): a term id, or the term's fields. A term that is gone is left
/// out of a list, and gives `null` alone.
async fn terms_value(
    cx: &Formatting<'_>,
    name: &str,
    value: &Value,
    format: &str,
) -> Result<Value, FieldError> {
    let many = value.is_array();
    let ids: Vec<i64> = match value {
        Value::Array(items) => items.iter().filter_map(id_of).collect(),
        other => id_of(other).into_iter().collect(),
    };
    let taxonomy = Taxonomy {
        name: Cow::Owned(name.to_owned()),
        hierarchical: false,
        object_types: Cow::Borrowed(&[]),
    };
    let terms = terms_by_term_id(cx.db, &taxonomy, &ids).await?;
    let format_one = |id: &i64| -> Value {
        match terms.iter().find(|term| term.term_id == *id) {
            None => Value::Null,
            Some(term) if format == "object" => term_object(term),
            Some(term) => json!(term.term_id),
        }
    };
    if many {
        Ok(Value::Array(
            ids.iter()
                .map(format_one)
                .filter(|v| !v.is_null())
                .collect(),
        ))
    } else {
        Ok(ids.first().map_or(Value::Null, format_one))
    }
}

/// A term as `WP_Term`'s fields.
fn term_object(term: &Term) -> Value {
    json!({
        "term_id": term.term_id,
        "term_taxonomy_id": term.term_taxonomy_id,
        "name": term.name,
        "slug": term.slug,
        "term_group": term.term_group,
        "taxonomy": term.taxonomy,
        "description": term.description,
        "parent": term.parent_id.unwrap_or(0),
        "count": term.count,
    })
}

/// The user `value` holds (an id, or a list of ids), as ACF's user field gives it by `format`: the
/// user's array (`array` or `object`, the same keys in JSON), or the id (`id`). A user that is gone
/// is left out of a list.
async fn users_value(
    cx: &Formatting<'_>,
    value: &Value,
    format: &str,
) -> Result<Value, FieldError> {
    let many = value.is_array();
    let ids: Vec<i64> = match value {
        Value::Array(items) => items.iter().filter_map(id_of).collect(),
        other => id_of(other).into_iter().collect(),
    };
    let mut users = Vec::new();
    for id in &ids {
        let rows: Vec<(i64, String, String)> = raw::fetch_all(
            cx.db,
            "SELECT id, name, email FROM users WHERE id = ?",
            &[Sql::from(*id)],
        )
        .await?;
        let formatted = match rows.first() {
            None => Value::Null,
            Some((id, _, _)) if format == "id" => json!(id),
            Some((id, name, email)) => json!({
                "ID": id,
                "user_login": name,
                "user_email": email,
                "display_name": name,
            }),
        };
        users.push(formatted);
    }
    if many {
        Ok(Value::Array(
            users.into_iter().filter(|v| !v.is_null()).collect(),
        ))
    } else {
        Ok(users.into_iter().next().unwrap_or(Value::Null))
    }
}

/// `value` of the field `def` in the format ACF applies to the kind, formatted with `cx`. A
/// repeater formats each sub-field of each row. `null` when the formatted value has nothing.
///
/// # Errors
///
/// The database's error, read for an attachment, a post, a term or a user.
pub(crate) async fn format_value(
    cx: &Formatting<'_>,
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
            Some(ymd) => {
                php_date(ymd, &return_format(def, "d/m/Y")).map_or(value.clone(), Value::from)
            }
            None => value,
        },
        FieldKindDef::Textarea => match (
            value.as_str(),
            def.settings.get("new_lines").and_then(Value::as_str),
        ) {
            (Some(text), Some("br")) => Value::from(nl2br(text)),
            (Some(text), Some("wpautop")) => Value::from(wpautop(text)),
            _ => value,
        },
        FieldKindDef::Wysiwyg => match value.as_str() {
            // acf_the_content: the `the_content` filters, which make the paragraphs and run the
            // shortcodes. Without hooks, paragraphs only; block markup is left to its blocks.
            Some(text) => Value::from(match cx.hooks {
                Some(hooks) => hooks.apply_filters(THE_CONTENT, text.to_owned()),
                None if text.contains("<!-- wp:") => text.to_owned(),
                None => wpautop(text),
            }),
            None => value,
        },
        FieldKindDef::Link => match return_format(def, "array").as_str() {
            "url" => value.get("url").cloned().unwrap_or(Value::Null),
            _ => value,
        },
        FieldKindDef::Image => attachment(cx, &value, &return_format(def, "array"), true).await?,
        FieldKindDef::File => attachment(cx, &value, &return_format(def, "array"), false).await?,
        FieldKindDef::Gallery => {
            let format = return_format(def, "array");
            let items = match &value {
                Value::Array(items) => items.clone(),
                other => vec![other.clone()],
            };
            let mut images = Vec::new();
            for item in &items {
                let formatted = attachment(cx, item, &format, false).await?;
                if !formatted.is_null() {
                    images.push(formatted);
                }
            }
            Value::Array(images)
        }
        FieldKindDef::PostObject => {
            let many = value.is_array();
            posts_value(cx, &value, &return_format(def, "object"), many).await?
        }
        FieldKindDef::Relationship => {
            posts_value(cx, &value, &return_format(def, "object"), true).await?
        }
        FieldKindDef::Taxonomy => match def.settings.get("taxonomy").and_then(Value::as_str) {
            Some(name) => terms_value(cx, name, &value, &return_format(def, "id")).await?,
            None => value,
        },
        FieldKindDef::User => users_value(cx, &value, &return_format(def, "array")).await?,
        FieldKindDef::Group(_) => match value {
            Value::Object(mut object) => {
                for sub in &def.sub_fields {
                    if let Some(sub_value) = object.remove(&sub.name) {
                        let formatted = Box::pin(format_value(cx, sub, sub_value)).await?;
                        object.insert(sub.name.clone(), formatted);
                    }
                }
                Value::Object(object)
            }
            other => other,
        },
        FieldKindDef::FlexibleContent(_) => {
            let mut rows = match value {
                Value::Array(rows) => rows,
                other => return Ok(other),
            };
            for row in &mut rows {
                let Value::Object(object) = row else { continue };
                let layout = object
                    .get("acf_fc_layout")
                    .and_then(Value::as_str)
                    .and_then(|name| def.layouts.iter().find(|l| l.name == name));
                let Some(layout) = layout else { continue };
                for sub in &layout.sub_fields {
                    if let Some(sub_value) = object.remove(&sub.name) {
                        let formatted = Box::pin(format_value(cx, sub, sub_value)).await?;
                        object.insert(sub.name.clone(), formatted);
                    }
                }
            }
            Value::Array(rows)
        }
        FieldKindDef::Repeater(_) => {
            let mut rows = match value {
                Value::Array(rows) => rows,
                other => return Ok(other),
            };
            for row in &mut rows {
                let Value::Object(object) = row else { continue };
                for sub in &def.sub_fields {
                    if let Some(sub_value) = object.remove(&sub.name) {
                        let formatted = Box::pin(format_value(cx, sub, sub_value)).await?;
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
    if matches!(def.kind, FieldKindDef::Url | FieldKindDef::Link)
        && let Some(url) = value.as_str()
    {
        return json!(safe_url(url));
    }
    escape_tree(value, None)
}

fn escape_tree(value: Value, key: Option<&str>) -> Value {
    match value {
        Value::String(text) => match key {
            Some("url" | "link") => Value::from(safe_url(&text)),
            _ => Value::from(crate::content::kses_post(&text)),
        },
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| escape_tree(v, None)).collect())
        }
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
