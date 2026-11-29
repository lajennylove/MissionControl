//! The core SEO metadata of SEOPress, per post and term and for the whole site: the SEO title,
//! meta description, canonical address, robots directives, primary category, Open Graph and
//! Twitter card tags.
//!
//! - **Fields.** A post (of any type that has pages on the site) and a term keep their values in
//!   its meta under SEOPress's keys ([`TITLE`] `_seopress_titles_title`, [`DESCRIPTION`],
//!   [`ROBOTS_INDEX`] ... [`TWITTER_IMG`]), edited in the SEO box of the post screens
//!   ([`post_fields`]) and on the term screens ([`term_fields`]). A checkbox stores `true`
//!   (SEOPress stores `"yes"`; both read as set).
//! - **Site defaults.** SEO > Titles and metas is the option [`OPTION`]: the title template
//!   (`%%title%% %%sep%% %%sitename%%`), the default meta description, the default Open Graph
//!   image and the separator ([`Titles`]).
//! - **Dynamic tags.** `%%title%%`, `%%sitename%%`, `%%sep%%`, `%%excerpt%%`, `%%category%%`,
//!   `%%tag%%` and SEOPress's other names expand in titles and descriptions
//!   ([`SchemaContext::variable`]).
//! - **Output.** [`build`] resolves the page's values ([`PageSeo`]); the front end keeps them in
//!   [`PageInfo::seo`](crate::front::PageInfo) and [`register`] prints them: the `<title>`
//!   through `mc_document_title`, the robots directives through `mc_robots` (the one `<meta
//!   name="robots">` tag of the front end), and the description, canonical link, Open Graph and
//!   Twitter tags through `mc_head`, in SEOPress's order.

use std::sync::Arc;

use orbit_orm::{Database, Error, raw};
use serde_json::{Map, Value, json};

use super::context::SchemaContext;
use super::front::Subject;
use crate::content::{MetaTable, get_option, meta_rows};
use crate::front::{DEFAULT_TITLE_SEPARATOR, HeadArgs, PageInfo};
use crate::hooks::names::{MC_DOCUMENT_TITLE, MC_HEAD, MC_ROBOTS};
use crate::hooks::{Hooks, Owner};
use crate::media::Attachment;
use crate::text::escape_html;
use crate::types::{FieldDef, FieldKindDef};

/// The option of SEO > Titles and metas.
pub const OPTION: &str = "mc_seo_titles";

/// The title template when none is saved.
pub const DEFAULT_TEMPLATE: &str = "%%title%% %%sep%% %%sitename%%";

/// The SEO title (`%%` tags allowed).
pub const TITLE: &str = "_seopress_titles_title";
/// The meta description.
pub const DESCRIPTION: &str = "_seopress_titles_desc";
/// noindex.
pub const ROBOTS_INDEX: &str = "_seopress_robots_index";
/// nofollow.
pub const ROBOTS_FOLLOW: &str = "_seopress_robots_follow";
/// nosnippet.
pub const ROBOTS_SNIPPET: &str = "_seopress_robots_snippet";
/// noimageindex.
pub const ROBOTS_IMAGEINDEX: &str = "_seopress_robots_imageindex";
/// The canonical address.
pub const CANONICAL: &str = "_seopress_robots_canonical";
/// The id of the primary category of a post.
pub const PRIMARY_CAT: &str = "_seopress_robots_primary_cat";
/// The Open Graph title.
pub const FB_TITLE: &str = "_seopress_social_fb_title";
/// The Open Graph description.
pub const FB_DESC: &str = "_seopress_social_fb_desc";
/// The Open Graph image address.
pub const FB_IMG: &str = "_seopress_social_fb_img";
/// The Open Graph image, a media library id.
pub const FB_IMG_ID: &str = "_seopress_social_fb_img_id";
/// The Twitter card title.
pub const TWITTER_TITLE: &str = "_seopress_social_twitter_title";
/// The Twitter card description.
pub const TWITTER_DESC: &str = "_seopress_social_twitter_desc";
/// The Twitter card image address.
pub const TWITTER_IMG: &str = "_seopress_social_twitter_img";

/// How a SEO field is edited.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Text,
    Textarea,
    Url,
    Check,
    Number,
    Image,
}

struct Spec {
    /// The field's key; the form's name for it.
    key: &'static str,
    /// The meta key.
    meta: &'static str,
    label: &'static str,
    help: &'static str,
    input: Input,
    /// Only on a post (a term has no primary category and no media picker).
    posts_only: bool,
}

const fn spec(
    key: &'static str,
    meta: &'static str,
    label: &'static str,
    input: Input,
    help: &'static str,
) -> Spec {
    Spec {
        key,
        meta,
        label,
        help,
        input,
        posts_only: false,
    }
}

const TAGS_HELP: &str = "Dynamic tags: %%title%%, %%sep%%, %%sitename%%, %%excerpt%%, \
    %%category%%, %%tag%%, %%post_author%%, %%post_date%%, %%tagline%%.";

const SPECS: [Spec; 15] = [
    spec(
        "field_mc_seo_title",
        TITLE,
        "SEO title",
        Input::Text,
        "Blank: the title template of SEO > Titles and metas. Dynamic tags: %%title%%, %%sep%%, \
         %%sitename%%, %%excerpt%%, %%category%%, %%tag%%.",
    ),
    spec(
        "field_mc_seo_description",
        DESCRIPTION,
        "Meta description",
        Input::Textarea,
        TAGS_HELP,
    ),
    spec(
        "field_mc_seo_canonical",
        CANONICAL,
        "Canonical URL",
        Input::Url,
        "Blank: the address of the page.",
    ),
    spec(
        "field_mc_seo_noindex",
        ROBOTS_INDEX,
        "noindex: do not display this page in search engine results",
        Input::Check,
        "",
    ),
    spec(
        "field_mc_seo_nofollow",
        ROBOTS_FOLLOW,
        "nofollow: do not follow links on this page",
        Input::Check,
        "",
    ),
    spec(
        "field_mc_seo_nosnippet",
        ROBOTS_SNIPPET,
        "nosnippet: do not display a description in search results",
        Input::Check,
        "",
    ),
    spec(
        "field_mc_seo_noimageindex",
        ROBOTS_IMAGEINDEX,
        "noimageindex: do not index the images of this page",
        Input::Check,
        "",
    ),
    Spec {
        posts_only: true,
        ..spec(
            "field_mc_seo_primary_cat",
            PRIMARY_CAT,
            "Primary category (term ID)",
            Input::Number,
            "The category %%category%% starts with, when the post has several.",
        )
    },
    spec(
        "field_mc_seo_og_title",
        FB_TITLE,
        "Open Graph title",
        Input::Text,
        "Blank: the SEO title.",
    ),
    spec(
        "field_mc_seo_og_description",
        FB_DESC,
        "Open Graph description",
        Input::Textarea,
        "Blank: the meta description.",
    ),
    Spec {
        posts_only: true,
        ..spec(
            "field_mc_seo_og_image_id",
            FB_IMG_ID,
            "Open Graph image",
            Input::Image,
            "Blank: the image address below, then the featured image, then the site default.",
        )
    },
    spec(
        "field_mc_seo_og_image",
        FB_IMG,
        "Open Graph image address",
        Input::Url,
        "",
    ),
    spec(
        "field_mc_seo_twitter_title",
        TWITTER_TITLE,
        "Twitter title",
        Input::Text,
        "Blank: the Open Graph title.",
    ),
    spec(
        "field_mc_seo_twitter_description",
        TWITTER_DESC,
        "Twitter description",
        Input::Textarea,
        "Blank: the Open Graph description.",
    ),
    spec(
        "field_mc_seo_twitter_image",
        TWITTER_IMG,
        "Twitter image address",
        Input::Url,
        "Blank: the Open Graph image.",
    ),
];

fn field_of(spec: &Spec) -> FieldDef {
    let kind = match spec.input {
        Input::Text => FieldKindDef::Text,
        Input::Textarea => FieldKindDef::Textarea,
        Input::Url => FieldKindDef::Url,
        Input::Check => FieldKindDef::Checkbox,
        Input::Number => FieldKindDef::Number,
        Input::Image => FieldKindDef::Image,
    };
    let mut field = FieldDef::new(spec.key, spec.meta, spec.label, kind);
    field.instructions = spec.help.to_owned();
    field
}

/// The key of the field group of the post screens' SEO metadata box.
pub const GROUP_KEY: &str = "group_mc_seo_meta";

/// The SEO fields of a post screen: all of them for a post (`is_post` for the primary
/// category), the rest for a page or an entry of a custom type. Their names are SEOPress's meta
/// keys.
pub fn post_fields(is_post: bool) -> Vec<FieldDef> {
    SPECS
        .iter()
        .filter(|s| is_post || !s.posts_only || s.meta == FB_IMG_ID)
        .map(field_of)
        .collect()
}

/// The SEO box of the post screens, before the schema box.
pub fn post_group(is_post: bool) -> crate::types::FieldGroupDef {
    let mut group = crate::types::FieldGroupDef::new(GROUP_KEY, "SEO settings");
    group.fields = post_fields(is_post);
    group.position = crate::types::Position::Normal;
    group.menu_order = 999;
    group
}

/// The fields of a term screen: the same, without the primary category and the picker.
pub fn term_fields() -> Vec<ignite_core::FieldDef> {
    SPECS
        .iter()
        .filter(|s| !s.posts_only)
        .map(|s| {
            let mut field = field_of(s).to_ignite();
            field.name = s.key.to_owned();
            field
        })
        .collect()
}

/// The form names of [`term_fields`].
pub fn term_field_names() -> Vec<String> {
    SPECS
        .iter()
        .filter(|s| !s.posts_only)
        .map(|s| s.key.to_owned())
        .collect()
}

fn term_spec(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.key == name && !s.posts_only)
}

/// The values a term's form starts with, by form name.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn term_form_values(db: &Database, term_id: i64) -> Result<Vec<(String, Value)>, Error> {
    let stored = stored_values(db, MetaTable::Term, term_id).await?;
    Ok(SPECS
        .iter()
        .filter(|s| !s.posts_only)
        .map(|s| {
            let value = stored.get(s.meta);
            let form = match s.input {
                Input::Check => Value::Bool(value.is_some_and(truthy)),
                _ => Value::String(value.map(plain).unwrap_or_default()),
            };
            (s.key.to_owned(), form)
        })
        .collect())
}

/// Saves the SEO fields a term's form sent: a text, address or checkbox is stored (trimmed), an
/// empty one removes the meta. A form without the SEO title field is not a form with these
/// fields, and nothing changes.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn term_save(db: &Database, term_id: i64, input: &ignite_core::Row) -> Result<(), Error> {
    use crate::content::{MetaError, delete_term_meta, set_term_meta};
    let meta_error = |e: MetaError| match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => {
            Error::Database(orbit_orm::__sqlx::Error::Protocol(e.to_string()))
        }
    };
    // An unticked checkbox sends nothing: a form that has the SEO title has the checkboxes.
    if !input.contains_key(SPECS[0].key) {
        return Ok(());
    }
    for name in term_field_names() {
        let Some(spec) = term_spec(&name) else {
            continue;
        };
        let value = match spec.input {
            Input::Check => match input.get(&name) {
                Some(Value::Bool(true)) => Some(Value::Bool(true)),
                Some(Value::String(s)) if matches!(s.trim(), "1" | "on" | "true") => {
                    Some(Value::Bool(true))
                }
                _ => None,
            },
            _ => match input.get(&name) {
                Some(Value::String(text)) => {
                    let text = stored_text(spec.meta, text);
                    (!text.is_empty()).then_some(Value::String(text))
                }
                _ => None,
            },
        };
        match value {
            Some(value) => set_term_meta(db, term_id, spec.meta, &value)
                .await
                .map_err(meta_error)?,
            None => {
                delete_term_meta(db, term_id, spec.meta)
                    .await
                    .map_err(meta_error)?;
            }
        }
    }
    Ok(())
}

/// The text a SEO field stores, as SEOPress saves it: an Open Graph title is cleaned as a line of
/// text (`sanitize_text_field`: tags and their content stripped, `<` that opens no tag kept as
/// `&lt;`, line breaks and runs of spaces collapsed, percent-encoded octets removed, ends
/// trimmed; quotes and character references are kept). Other fields are stored trimmed. The
/// output escapes once, on print.
pub fn stored_text(meta: &str, text: &str) -> String {
    if meta == FB_TITLE {
        crate::text::sanitize_text_field(text)
    } else {
        text.trim().to_owned()
    }
}

/// The value a post's SEO field stores: the text of [`stored_text`] for a string, as the value
/// it is for anything else.
pub fn stored_value(meta: &str, value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(stored_text(meta, &text)),
        other => other,
    }
}

/// A stored value as text: a string as it is, a number as its digits.
fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A stored id: a number, or the digits as text.
fn as_id(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Whether a stored checkbox is on: `true`, `1` or SEOPress's `"yes"`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => matches!(s.trim(), "yes" | "1" | "true" | "on"),
        _ => false,
    }
}

async fn stored_values(
    db: &Database,
    table: MetaTable,
    owner: i64,
) -> Result<std::collections::HashMap<String, Value>, Error> {
    let mut values = std::collections::HashMap::new();
    let all: Vec<&str> = SPECS.iter().map(|s| s.meta).collect();
    for (_, key, text) in meta_rows(db, table, &[owner], &all, 1).await? {
        // A value that is not JSON was not written by Mission Control (SEOPress's own export
        // keeps plain text): it is the text itself.
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        values.entry(key).or_insert(value);
    }
    Ok(values)
}

/// The site-wide defaults of SEO > Titles and metas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Titles {
    /// The title template of posts, pages and terms.
    pub template: String,
    /// The meta description of a page that has none of its own.
    pub description: String,
    /// The separator of `%%sep%%`.
    pub separator: String,
    /// The Open Graph image of a page that has none.
    pub og_image: String,
    /// The X / Twitter card's image size: `default` (`summary`) or `large` (`summary_large_image`),
    /// as SEOPress's `seopress_social_twitter_card_img_size` (unset is `default`).
    pub twitter_card_size: String,
    /// Whether search results are `noindex`. SEOPress's install default is on, and a site that
    /// never saved the option has it on.
    pub search_noindex: bool,
    /// Whether the option was saved (until then WordPress's own title is kept).
    pub saved: bool,
}

impl Default for Titles {
    fn default() -> Self {
        Self {
            template: DEFAULT_TEMPLATE.to_owned(),
            description: String::new(),
            separator: DEFAULT_TITLE_SEPARATOR.to_owned(),
            og_image: String::new(),
            twitter_card_size: "default".to_owned(),
            search_noindex: true,
            saved: false,
        }
    }
}

impl Titles {
    /// The settings of the stored option value; a missing one gives the defaults.
    pub fn from_value(value: Option<&Value>) -> Self {
        let Some(object) = value.and_then(Value::as_object) else {
            return Self::default();
        };
        let text = |name: &str| {
            object
                .get(name)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default()
        };
        let defaults = Self::default();
        let template = text("template");
        let separator = text("separator");
        let twitter_card_size = text("twitter_card_size");
        Self {
            template: if template.is_empty() {
                defaults.template
            } else {
                template
            },
            description: text("description"),
            separator: if separator.is_empty() {
                defaults.separator
            } else {
                separator
            },
            og_image: text("og_image"),
            twitter_card_size: if twitter_card_size == "large" {
                twitter_card_size
            } else {
                defaults.twitter_card_size
            },
            search_noindex: object
                .get("search_noindex")
                .map_or(defaults.search_noindex, truthy),
            saved: true,
        }
    }

    /// The value stored in the option.
    pub fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("template".into(), Value::from(self.template.as_str()));
        object.insert("description".into(), Value::from(self.description.as_str()));
        object.insert("separator".into(), Value::from(self.separator.as_str()));
        object.insert("og_image".into(), Value::from(self.og_image.as_str()));
        object.insert(
            "twitter_card_size".into(),
            Value::from(self.twitter_card_size.as_str()),
        );
        object.insert("search_noindex".into(), Value::Bool(self.search_noindex));
        Value::Object(object)
    }

    /// The saved settings, or the defaults.
    ///
    /// # Errors
    ///
    /// Fails with the database's error; a stored value that is not JSON gives the defaults.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        let stored = super::front::readable(get_option(db, OPTION).await)?;
        Ok(Self::from_value(stored.as_ref()))
    }
}

/// What kind of page the values are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A post, page or entry of a custom type.
    Singular,
    /// A term's archive.
    Term,
    /// The front page.
    Front,
    /// Another archive: a date, author or post type archive.
    Archive,
    /// A search results page: its robots follow SEO > Titles and metas.
    Search,
    /// A 404 or a redirect: only the description is printed.
    Bare,
}

/// A page's SEO values, resolved: what the head prints.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageSeo {
    /// The `<title>`; empty keeps WordPress's.
    pub title: String,
    /// The meta description.
    pub description: String,
    /// The canonical address.
    pub canonical: String,
    /// The robots directives the page sets (`noindex`, `nofollow`, `nosnippet`,
    /// `noimageindex`).
    pub robots: Vec<String>,
    /// `og:url`.
    pub og_url: String,
    /// `og:site_name`.
    pub og_site_name: String,
    /// `og:locale`.
    pub og_locale: String,
    /// `og:type`.
    pub og_type: String,
    /// `og:title`.
    pub og_title: String,
    /// `og:description`.
    pub og_description: String,
    /// `og:image`.
    pub og_image: String,
    /// `og:image:secure_url`: the image's address on an https site; empty prints nothing.
    pub og_image_secure_url: String,
    /// `og:image:width`, when the image is in the media library.
    pub og_image_width: String,
    /// `og:image:height`, when the image is in the media library.
    pub og_image_height: String,
    /// `og:image:alt`, when the image has alt text.
    pub og_image_alt: String,
    /// `twitter:card`; empty prints no Twitter tags.
    pub twitter_card: String,
    /// `twitter:title`.
    pub twitter_title: String,
    /// `twitter:description`.
    pub twitter_description: String,
    /// `twitter:image`.
    pub twitter_image: String,
}

impl PageSeo {
    /// The tags of the head, in SEOPress's order: the description, the canonical link, the Open
    /// Graph tags, the Twitter tags. A value that is empty prints nothing; every value is
    /// escaped.
    pub fn head_tags(&self) -> String {
        let mut out = String::new();
        let mut meta = |attr: &str, name: &str, value: &str| {
            if !value.trim().is_empty() {
                out.push_str(&format!(
                    "<meta {attr}=\"{name}\" content=\"{}\">\n",
                    escape_attr(value.trim())
                ));
            }
        };
        meta("name", "description", &self.description);
        let canonical = (!self.canonical.is_empty()).then(|| {
            format!(
                "<link rel=\"canonical\" href=\"{}\">\n",
                escape_html(&self.canonical)
            )
        });
        // Rust borrows: `meta` holds `out`, so the link is added after the OG block is built.
        let mut og = String::new();
        {
            let mut prop = |name: &str, value: &str| {
                if !value.trim().is_empty() {
                    og.push_str(&format!(
                        "<meta property=\"{name}\" content=\"{}\">\n",
                        escape_attr(value.trim())
                    ));
                }
            };
            prop("og:url", &self.og_url);
            prop("og:site_name", &self.og_site_name);
            prop("og:locale", &self.og_locale);
            prop("og:type", &self.og_type);
            prop("og:title", &self.og_title);
            prop("og:description", &self.og_description);
            prop("og:image", &self.og_image);
            prop("og:image:secure_url", &self.og_image_secure_url);
            prop("og:image:width", &self.og_image_width);
            prop("og:image:height", &self.og_image_height);
            prop("og:image:alt", &self.og_image_alt);
        }
        let mut twitter = String::new();
        if !self.twitter_card.is_empty() {
            let mut name = |name: &str, value: &str| {
                if !value.trim().is_empty() {
                    twitter.push_str(&format!(
                        "<meta name=\"{name}\" content=\"{}\">\n",
                        escape_attr(value.trim())
                    ));
                }
            };
            name("twitter:card", &self.twitter_card);
            name("twitter:title", &self.twitter_title);
            name("twitter:description", &self.twitter_description);
            name("twitter:image", &self.twitter_image);
        }
        if let Some(link) = canonical {
            out.push_str(&link);
        }
        out.push_str(&og);
        out.push_str(&twitter);
        out
    }
}

/// What [`build`] reads from the request.
pub struct Request<'a> {
    /// The post or term of the page.
    pub subject: &'a Subject,
    /// The page's kind.
    pub kind: Kind,
    /// The page: its address, title, excerpt, featured image, terms, and the site's names.
    pub ctx: &'a SchemaContext,
    /// The site's address without a trailing slash.
    pub home: &'a str,
    /// The post type, for `og:type`.
    pub post_type: &'a str,
    /// The page number of a list from page 2 (else 0): `Page 2` is added to a title.
    pub paged: u32,
}

/// The text of an attribute, escaped as WordPress's `esc_attr` does: `&`, `<`, `>`, `"` and `'`
/// are escaped, except a character reference that is already there (`&amp;`, `&#039;`, `&#x27;`),
/// which is kept (`_wp_specialchars` with `double_encode` off).
pub(crate) fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        let reference = if c == '&' {
            character_reference(rest)
        } else {
            None
        };
        if let Some(len) = reference {
            out.push_str(&rest[..len]);
            rest = &rest[len..];
            continue;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The length of the character reference at the start of `text`, if it is one: `&name;` with
/// two to eight letters and up to two digits, `&#digits;` or `&#xhex;`.
fn character_reference(text: &str) -> Option<usize> {
    let body = text.strip_prefix('&')?;
    let end = body.find(';')?;
    let name = &body[..end];
    let valid = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit())
    } else if let Some(digits) = name.strip_prefix('#') {
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
    } else {
        let letters = name.chars().take_while(|c| c.is_ascii_alphabetic()).count();
        (2..=8).contains(&letters)
            && name.len() - letters <= 2
            && name[letters..].chars().all(|c| c.is_ascii_digit())
    };
    valid.then_some(end + 2)
}

/// An address made absolute: `/uploads/x.png` gets the site's address, the rest is kept.
fn absolute(home: &str, url: &str) -> String {
    let url = url.trim();
    if url.starts_with('/') && !url.starts_with("//") {
        format!("{home}{url}")
    } else {
        url.to_owned()
    }
}

async fn attachment_url(db: &Database, home: &str, id: i64) -> Result<String, Error> {
    if id <= 0 {
        return Ok(String::new());
    }
    match crate::media::get_attachment(db, id).await {
        Ok(Some(a)) if !a.file.is_empty() && a.mime_type.starts_with("image/") => Ok(format!(
            "{home}{}/{}",
            crate::rest::media::UPLOADS_PATH,
            a.file
        )),
        Ok(_) => Ok(String::new()),
        Err(crate::media::AttachmentError::Database(e)) => Err(e),
        Err(e) => {
            log::warn!("the Open Graph image {id} is unreadable: {e}");
            Ok(String::new())
        }
    }
}

async fn term_name(db: &Database, id: i64) -> Result<String, Error> {
    let rows: Vec<(String,)> =
        raw::fetch_all(db, "SELECT name FROM terms WHERE id = ?", &[id.into()]).await?;
    Ok(rows.into_iter().next().map(|(n,)| n).unwrap_or_default())
}

/// The page's SEO values: its own fields (or its term's), then the site's defaults, with the
/// fallbacks of SEOPress: the Open Graph tags take the SEO title and the meta description, the
/// Twitter tags take the Open Graph ones.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn build(db: &Database, request: &Request<'_>) -> Result<PageSeo, Error> {
    let titles = Titles::load(db).await?;
    let (table, owner) = match request.subject {
        Subject::Post { id, .. } => (Some(MetaTable::Post), *id),
        Subject::Term { term_id, .. } => (Some(MetaTable::Term), *term_id),
        Subject::Other => (None, 0),
    };
    let stored = match table {
        Some(table) => stored_values(db, table, owner).await?,
        None => std::collections::HashMap::new(),
    };
    let text = |key: &str| stored.get(key).map(plain).unwrap_or_default();
    let on = |key: &str| stored.get(key).is_some_and(truthy);

    let mut ctx = request.ctx.clone();
    ctx.separator.clone_from(&titles.separator);
    if let Some(id) = stored.get(PRIMARY_CAT).and_then(as_id) {
        ctx.primary_category = term_name(db, id).await?;
    }
    let expand = |template: &str| ctx.expand(template).trim().to_owned();

    // The description: the page's own, then the site's default, then the tagline (what the
    // themes printed before).
    let mut description = expand(&text(DESCRIPTION));
    if description.is_empty() {
        description = expand(&titles.description);
    }
    if description.is_empty() {
        description = ctx.site_description.trim().to_owned();
    }
    let mut seo = PageSeo {
        description,
        ..PageSeo::default()
    };
    if request.kind == Kind::Search {
        seo.robots = if titles.search_noindex {
            vec!["noindex".to_owned()]
        } else {
            Vec::new()
        };
        return Ok(seo);
    }
    if request.kind == Kind::Bare {
        return Ok(seo);
    }

    // The title: the page's own, else the template for posts, pages and terms (once saved:
    // until then WordPress's title is the same text).
    let mut title = expand(&text(TITLE));
    let templated = matches!(request.kind, Kind::Singular | Kind::Term);
    if title.is_empty() && templated && titles.saved {
        title = expand(&titles.template);
    }
    if !title.is_empty() && request.paged > 1 {
        title = format!("{title} {} Page {}", titles.separator, request.paged);
    }
    seo.title = title;

    let mut robots = Vec::new();
    for (key, directive) in [
        (ROBOTS_INDEX, "noindex"),
        (ROBOTS_FOLLOW, "nofollow"),
        (ROBOTS_SNIPPET, "nosnippet"),
        (ROBOTS_IMAGEINDEX, "noimageindex"),
    ] {
        if on(key) {
            robots.push(directive.to_owned());
        }
    }
    seo.robots = robots;

    let url = request.ctx.url.clone();
    let canonical = text(CANONICAL);
    seo.canonical = if canonical.trim().is_empty() {
        url.clone()
    } else {
        absolute(request.home, &canonical)
    };

    seo.og_url = url;
    seo.og_site_name = ctx.site_name.clone();
    seo.og_locale = "en_US".to_owned();
    seo.og_type = match request.kind {
        Kind::Front => "website",
        Kind::Singular if request.post_type == "post" => "article",
        Kind::Singular => "website",
        _ => "object",
    }
    .to_owned();
    let page_title = if !seo.title.is_empty() {
        seo.title.clone()
    } else if !ctx.title.is_empty() {
        ctx.title.clone()
    } else {
        ctx.site_name.clone()
    };
    let first = |own: String, fallback: &str| {
        if own.is_empty() {
            fallback.to_owned()
        } else {
            own
        }
    };
    seo.og_title = first(expand(&text(FB_TITLE)), &page_title);
    seo.og_description = first(expand(&text(FB_DESC)), &seo.description);
    let picked_id = stored.get(FB_IMG_ID).and_then(as_id).unwrap_or(0);
    let picked = attachment_url(db, request.home, picked_id).await?;
    let (image, attachment) = if picked.is_empty() {
        let image = [
            absolute(request.home, &text(FB_IMG)),
            request.ctx.image.clone(),
            absolute(request.home, &titles.og_image),
        ]
        .into_iter()
        .find(|u| !u.is_empty())
        .unwrap_or_default();
        let attachment = if image.is_empty() {
            None
        } else {
            attachment_for_url(db, request.home, &image).await?
        };
        (image, attachment)
    } else {
        let attachment = attachment_of(db, picked_id).await?;
        (picked, attachment)
    };
    // SEOPress prints the secure address on an https site, the size and alt text of an image
    // that is in the media library.
    if !image.is_empty() && request.home.starts_with("https://") {
        seo.og_image_secure_url.clone_from(&image);
    }
    if let Some(attachment) = attachment {
        if let Some(size) = &attachment.metadata {
            seo.og_image_width = size.width.to_string();
            seo.og_image_height = size.height.to_string();
        }
        seo.og_image_alt = attachment.alt;
    }
    seo.og_image = image;

    seo.twitter_title = first(expand(&text(TWITTER_TITLE)), &seo.og_title);
    seo.twitter_description = first(expand(&text(TWITTER_DESC)), &seo.og_description);
    seo.twitter_image = first(absolute(request.home, &text(TWITTER_IMG)), &seo.og_image);
    // SEOPress's card follows its image size setting, not the page's image.
    seo.twitter_card = if titles.twitter_card_size == "large" {
        "summary_large_image"
    } else {
        "summary"
    }
    .to_owned();
    Ok(seo)
}

/// The attachment with this id, when there is one (`None` for an id that is not).
async fn attachment_of(db: &Database, id: i64) -> Result<Option<Attachment>, Error> {
    if id <= 0 {
        return Ok(None);
    }
    match crate::media::get_attachment(db, id).await {
        Ok(found) => Ok(found),
        Err(crate::media::AttachmentError::Database(e)) => Err(e),
        Err(e) => {
            log::warn!("the Open Graph image {id} is unreadable: {e}");
            Ok(None)
        }
    }
}

/// The attachment whose file is the image at `url`, as SEOPress finds it: the file in the uploads
/// folder, or the original of a resized copy (`photo-300x200.jpg` is `photo.jpg`).
async fn attachment_for_url(
    db: &Database,
    home: &str,
    url: &str,
) -> Result<Option<Attachment>, Error> {
    let prefix = format!("{home}{}/", crate::rest::media::UPLOADS_PATH);
    let Some(file) = url.strip_prefix(&prefix) else {
        return Ok(None);
    };
    let mut files = vec![file.to_owned()];
    files.extend(unsized_file(file));
    for file in files {
        // The file is stored as JSON text (`"2026/11/photo.jpg"`); plain text is read too.
        let stored = json!(file).to_string();
        let rows: Vec<(i64,)> = raw::fetch_all(
            db,
            "SELECT post_id FROM post_meta WHERE meta_key = ? AND (meta_value = ? OR meta_value = ?) \
             LIMIT 1",
            &["_wp_attached_file".into(), file.as_str().into(), stored.as_str().into()],
        )
        .await?;
        if let Some((id,)) = rows.first() {
            return attachment_of(db, *id).await;
        }
    }
    Ok(None)
}

/// The file a resized copy was made from: `photo-300x200.jpg` gives `photo.jpg`, as SEOPress's
/// pattern `(-\d*x\d*)(\.\w+)` does. `None` for a name without a size.
fn unsized_file(file: &str) -> Option<String> {
    let dot = file.rfind('.')?;
    let (stem, extension) = file.split_at(dot);
    let dash = stem.rfind('-')?;
    let (width, height) = stem[dash + 1..].split_once('x')?;
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    (digits(width) && digits(height)).then(|| format!("{}{extension}", &stem[..dash]))
}

/// The robots directives SEOPress prints for a page that sets `set` (among `noindex`, `nofollow`,
/// `noimageindex` and `nosnippet`), in SEOPress's order: the base `index, follow`
/// when neither `noindex` nor `nofollow` is set (`index` with `nofollow`, `follow` with
/// `noindex`), then the directives set, then `max-snippet:-1, max-image-preview:large,
/// max-video-preview:-1` unless the page is `noindex`.
pub fn robots_directives(set: &[String]) -> Vec<String> {
    let has = |directive: &str| set.iter().any(|d| d == directive);
    let mut out = Vec::new();
    match (has("noindex"), has("nofollow")) {
        (false, false) => out.push("index, follow".to_owned()),
        (false, true) => out.push("index".to_owned()),
        (true, false) => out.push("follow".to_owned()),
        (true, true) => {}
    }
    for directive in ["noindex", "nofollow", "noimageindex", "nosnippet"] {
        if has(directive) {
            out.push(directive.to_owned());
        }
    }
    if !has("noindex") {
        out.push("max-snippet:-1, max-image-preview:large, max-video-preview:-1".to_owned());
    }
    out
}

/// The priority of the head tags: after the robots tag (1), before the styles (8).
pub const HEAD_PRIORITY: i32 = 2;

/// Registers the output, owned by [`Owner::Frontend`]: the head tags on `mc_head`, the
/// directives on `mc_robots` and the title on `mc_document_title`. A page without
/// [`PageInfo::seo`] is left as it is.
pub fn register(hooks: &Hooks) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_HEAD,
        |args: Arc<HeadArgs>| async move {
            if let Some(seo) = args.page.seo.as_ref() {
                args.out.print(seo.head_tags());
            }
        },
        HEAD_PRIORITY,
    );
    hooks.mc_add_filter_as(
        Owner::Frontend,
        MC_ROBOTS,
        |directives: Vec<String>, page: Arc<PageInfo>| async move {
            // SEOPress prints its robots tag on a public site only.
            if !page.public {
                return directives;
            }
            // A 404 is `noindex`, with the rest of SEOPress's default.
            if page.is.not_found {
                return robots_directives(&["noindex".to_owned()]);
            }
            match page.seo.as_ref() {
                Some(seo) => robots_directives(&seo.robots),
                None => directives,
            }
        },
        10,
    );
    hooks.mc_add_filter_as(
        Owner::Frontend,
        MC_DOCUMENT_TITLE,
        |title: String, page: Arc<PageInfo>| async move {
            match page.seo.as_ref() {
                Some(seo) if !seo.title.is_empty() => seo.title.clone(),
                _ => title,
            }
        },
        10,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_default_and_round_trip() {
        let none = Titles::from_value(None);
        assert_eq!(none.template, DEFAULT_TEMPLATE);
        assert!(!none.saved);
        let value = serde_json::json!({"template": "%%title%%", "separator": "|"});
        let titles = Titles::from_value(Some(&value));
        assert!(titles.saved);
        assert_eq!(titles.separator, "|");
        assert_eq!(Titles::from_value(Some(&titles.to_value())), titles);
    }

    #[test]
    fn tags_are_escaped_and_empty_values_print_nothing() {
        let seo = PageSeo {
            description: "a \"b\" <c>".into(),
            og_title: "T".into(),
            ..PageSeo::default()
        };
        let tags = seo.head_tags();
        assert!(
            tags.contains("content=\"a &quot;b&quot; &lt;c&gt;\""),
            "{tags}"
        );
        assert!(tags.contains("og:title"));
        assert!(!tags.contains("og:image") && !tags.contains("canonical"));
        assert!(!tags.contains("twitter"));
    }

    fn robots(set: &[&str]) -> String {
        let set: Vec<String> = set.iter().map(|d| (*d).to_owned()).collect();
        robots_directives(&set).join(", ")
    }

    #[test]
    fn robots_follow_seopress_when_no_directive_is_set() {
        assert_eq!(
            robots(&[]),
            "index, follow, max-snippet:-1, max-image-preview:large, max-video-preview:-1"
        );
        assert_eq!(
            robots(&["nofollow"]),
            "index, nofollow, max-snippet:-1, max-image-preview:large, max-video-preview:-1"
        );
        assert_eq!(robots(&["noindex"]), "follow, noindex");
        assert_eq!(robots(&["noindex", "nofollow"]), "noindex, nofollow");
        assert_eq!(
            robots(&["nosnippet"]),
            "index, follow, nosnippet, max-snippet:-1, max-image-preview:large, max-video-preview:-1"
        );
    }

    #[test]
    fn robots_with_every_directive_lists_them_in_order() {
        assert_eq!(
            robots(&["nosnippet", "noimageindex", "nofollow", "noindex"]),
            "noindex, nofollow, noimageindex, nosnippet"
        );
    }

    #[test]
    fn attributes_escape_once_and_keep_character_references() {
        assert_eq!(
            escape_attr("Term <OG> & \"T\" 'x'"),
            "Term &lt;OG&gt; &amp; &quot;T&quot; &#039;x&#039;"
        );
        // A reference already there is kept, as esc_attr keeps it.
        assert_eq!(
            escape_attr("a &amp; b &#039; &#x27; &lt;"),
            "a &amp; b &#039; &#x27; &lt;"
        );
        // What is not a reference is escaped.
        assert_eq!(
            escape_attr("&amp &1; &; &#x;"),
            "&amp;amp &amp;1; &amp;; &amp;#x;"
        );
    }

    #[test]
    fn og_titles_are_cleaned_and_other_fields_only_trimmed() {
        assert_eq!(
            stored_text(FB_TITLE, " <b>Share</b> & \"x\" &amp; 50% "),
            "Share & \"x\" &amp; 50%"
        );
        assert_eq!(stored_text(DESCRIPTION, " <b>kept</b> "), "<b>kept</b>");
    }

    #[test]
    fn checkboxes_read_seopress_yes() {
        assert!(truthy(&Value::from("yes")) && truthy(&Value::Bool(true)));
        assert!(!truthy(&Value::from("")) && !truthy(&Value::Null));
    }
}
