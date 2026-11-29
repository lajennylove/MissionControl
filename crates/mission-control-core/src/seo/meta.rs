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
use serde_json::{Map, Value};

use super::context::SchemaContext;
use super::front::Subject;
use crate::content::{MetaTable, get_option, meta_rows};
use crate::front::{DEFAULT_TITLE_SEPARATOR, HeadArgs, PageInfo};
use crate::hooks::names::{MC_DOCUMENT_TITLE, MC_HEAD, MC_ROBOTS};
use crate::hooks::{Hooks, Owner};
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
/// noarchive.
pub const ROBOTS_ARCHIVE: &str = "_seopress_robots_archive";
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

const SPECS: [Spec; 16] = [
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
        "field_mc_seo_noarchive",
        ROBOTS_ARCHIVE,
        "noarchive: do not display a cached link in search results",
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

/// Saves the SEO fields a term's form sent: a text, address or checkbox is stored (cleaned), an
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
                    let text = if spec.input == Input::Textarea {
                        text.trim().to_owned()
                    } else {
                        crate::content::sanitize_text_field(text)
                    };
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
    /// A search results page or a 404: only the description is printed.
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
    /// The robots directives the page sets (`noindex`, `nofollow`, `noarchive`, `nosnippet`,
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
                    escape_html(value.trim())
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
                        escape_html(value.trim())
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
        }
        let mut twitter = String::new();
        if !self.twitter_card.is_empty() {
            let mut name = |name: &str, value: &str| {
                if !value.trim().is_empty() {
                    twitter.push_str(&format!(
                        "<meta name=\"{name}\" content=\"{}\">\n",
                        escape_html(value.trim())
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
        (ROBOTS_ARCHIVE, "noarchive"),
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
    let picked = attachment_url(
        db,
        request.home,
        stored.get(FB_IMG_ID).and_then(as_id).unwrap_or(0),
    )
    .await?;
    let image = [
        picked,
        absolute(request.home, &text(FB_IMG)),
        request.ctx.image.clone(),
        absolute(request.home, &titles.og_image),
    ]
    .into_iter()
    .find(|u| !u.is_empty())
    .unwrap_or_default();
    seo.og_image = image;

    seo.twitter_title = first(expand(&text(TWITTER_TITLE)), &seo.og_title);
    seo.twitter_description = first(expand(&text(TWITTER_DESC)), &seo.og_description);
    seo.twitter_image = first(absolute(request.home, &text(TWITTER_IMG)), &seo.og_image);
    seo.twitter_card = if seo.twitter_image.is_empty() {
        "summary"
    } else {
        "summary_large_image"
    }
    .to_owned();
    Ok(seo)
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
        |mut directives: Vec<String>, page: Arc<PageInfo>| async move {
            let Some(seo) = page.seo.as_ref() else {
                return directives;
            };
            // The page's directives come first; `nofollow` replaces a `follow`.
            let mut set = seo.robots.clone();
            directives.retain(|d| !(set.contains(&"nofollow".to_owned()) && d == "follow"));
            set.retain(|d| !directives.contains(d));
            set.extend(directives);
            set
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

    #[test]
    fn checkboxes_read_seopress_yes() {
        assert!(truthy(&Value::from("yes")) && truthy(&Value::Bool(true)));
        assert!(!truthy(&Value::from("")) && !truthy(&Value::Null));
    }
}
