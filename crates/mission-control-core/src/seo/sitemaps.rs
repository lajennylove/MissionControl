//! XML sitemaps (SEOPress PRO's feature 15): the sitemap index, a sitemap for each public post
//! type and taxonomy, the Video sitemap and the Google News sitemap.
//!
//! They are mounted as WordPress's core sitemaps are (`wp-includes/sitemaps/`):
//!
//! | Address | What |
//! | --- | --- |
//! | `/wp-sitemap.xml` | the index, a `<sitemap><loc>` for each sitemap page below |
//! | `/wp-sitemap-posts-{type}-{n}.xml` | the published posts of a type, `lastmod` from their modified date |
//! | `/wp-sitemap-taxonomies-{taxonomy}-{n}.xml` | the terms of a taxonomy that have posts |
//! | `/wp-sitemap-video-{n}.xml` | the posts that have a video (the Video sitemap) |
//! | `/wp-sitemap-news-1.xml` | the posts of the last two days (the Google News sitemap) |
//! | `/wp-sitemap.xsl`, `/wp-sitemap-index.xsl` | the stylesheets a browser shows them with |
//!
//! With plain permalinks the same sitemaps are `/?sitemap=index`, `/?sitemap=posts&
//! sitemap-subtype=post&paged=1` and `/?sitemap-stylesheet=sitemap`, as WordPress's. A sitemap
//! holds at most [`MAX_URLS`] addresses (WordPress's `wp_sitemaps_max_urls`). A request that names
//! a sitemap that has no address answers 404, as WordPress does; so does every sitemap when the
//! site discourages search engines (`blog_public` off) or the settings switch them off.
//!
//! The settings are the option [`OPTION`] ([`Settings`], edited on SEO > Sitemaps). The Video
//! sitemap lists the videos a post's editor names (the `mc_seo_videos` field, [`VIDEOS_META`]), the
//! YouTube addresses in its content (player and thumbnail), and its HTML5 `<video>` elements.
//! The News sitemap follows Google News's rules: posts of the last two days, at most 1,000.
//!
//! The public front end answers these requests ([`respond`]) before it resolves the path, and
//! `robots.txt` names the index.

use std::collections::BTreeMap;
use std::fmt::Write;

use chrono::{Duration, FixedOffset, NaiveDateTime, Utc};
use orbit_orm::{Database, Error, Model, Value, raw};
use regex::Regex;
use serde_json::{Value as Json, json};

use crate::content::{MetaError, PermalinkStructure, Post, Taxonomy, Term, get_option, set_option};
use crate::front::{ArchiveRules, Query, author_link, local, post_links, term_links_with};
use crate::text::{escape_html, strip_all_tags};
use crate::types::{Registry, Support};
use crate::users::nicename::nicenames;

/// The option that holds the settings.
pub const OPTION: &str = "mc_seo_sitemaps";

/// The post meta that holds the videos a post's editor names.
pub const VIDEOS_META: &str = "mc_seo_videos";

/// The most addresses in one sitemap (`wp_sitemaps_max_urls`).
pub const MAX_URLS: i64 = 2000;

/// The most addresses in the News sitemap (Google News's limit).
pub const NEWS_MAX_URLS: i64 = 1000;

/// How old a post may be for the News sitemap, in days (Google News's two days).
pub const NEWS_DAYS: i64 = 2;

/// The `Content-Type` of a sitemap and of the index.
pub const XML_CONTENT_TYPE: &str = "application/xml; charset=UTF-8";

/// The settings of the sitemaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether the sitemaps are served (on by default; they are also off while the site
    /// discourages search engines).
    pub enabled: bool,
    /// Post types left out.
    pub exclude_post_types: Vec<String>,
    /// Taxonomies left out.
    pub exclude_taxonomies: Vec<String>,
    /// Whether the Video sitemap is served.
    pub video: bool,
    /// Whether the News sitemap is served.
    pub news: bool,
    /// The publication's name in the News sitemap; empty is the site's title.
    pub news_name: String,
    /// The post types the News sitemap lists; empty is `post`.
    pub news_post_types: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            exclude_post_types: Vec::new(),
            exclude_taxonomies: Vec::new(),
            video: true,
            news: false,
            news_name: String::new(),
            news_post_types: Vec::new(),
        }
    }
}

fn strings(value: &Json, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Json::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

impl Settings {
    /// The settings stored in `value`; what it lacks is the default.
    pub fn from_value(value: &Json) -> Self {
        let default = Self::default();
        let flag = |key: &str, fallback| value.get(key).and_then(Json::as_bool).unwrap_or(fallback);
        Self {
            enabled: flag("enabled", default.enabled),
            exclude_post_types: strings(value, "exclude_post_types"),
            exclude_taxonomies: strings(value, "exclude_taxonomies"),
            video: flag("video", default.video),
            news: flag("news", default.news),
            news_name: value
                .get("news_name")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            news_post_types: strings(value, "news_post_types"),
        }
    }

    /// The value to store.
    pub fn to_value(&self) -> Json {
        json!({
            "enabled": self.enabled,
            "exclude_post_types": self.exclude_post_types,
            "exclude_taxonomies": self.exclude_taxonomies,
            "video": self.video,
            "news": self.news,
            "news_name": self.news_name,
            "news_post_types": self.news_post_types,
        })
    }

    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(value)) => Ok(Self::from_value(&value)),
            Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(Self::default()),
            Err(MetaError::Database(e)) => Err(e),
        }
    }

    /// Stores the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn save(&self, db: &Database) -> Result<(), Error> {
        match set_option(db, OPTION, &self.to_value()).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

/// A sitemap's answer: its `Content-Type` and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// The `Content-Type`.
    pub content_type: &'static str,
    /// The XML.
    pub body: String,
}

/// What the sitemaps need to know about the site.
pub struct Site<'a> {
    /// The database.
    pub db: &'a Database,
    /// The post types and taxonomies; `None` serves posts and pages and the two built-in
    /// taxonomies only.
    pub registry: Option<&'a Registry>,
    /// The site address, without a trailing slash.
    pub home: &'a str,
    /// The permalink structure.
    pub structure: &'a PermalinkStructure,
    /// The site's offset from UTC, for the dates.
    pub offset: FixedOffset,
    /// The site's title, the News publication's name when the settings give none.
    pub name: &'a str,
    /// The site's language (`en-US`).
    pub language: &'a str,
    /// `blog_public`.
    pub public: bool,
}

/// One entry of a sitemap or of the index.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Entry {
    /// The address.
    pub loc: String,
    /// The last change, W3C date and time.
    pub lastmod: Option<String>,
    /// Extra XML inside `<url>` (the video and news elements).
    pub extra: String,
}

fn entry(loc: String, lastmod: Option<String>) -> Entry {
    Entry {
        loc,
        lastmod,
        extra: String::new(),
    }
}

/// The root of a sitemap document: which namespaces it declares.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Video,
    News,
}

fn xml(text: &str) -> String {
    escape_html(text)
}

/// The XML of a sitemap of `entries`, with the stylesheet at `stylesheet`.
pub fn urlset(entries: &[Entry], stylesheet: &str, kind_name: &str) -> String {
    let kind = match kind_name {
        "video" => Kind::Video,
        "news" => Kind::News,
        _ => Kind::Plain,
    };
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>");
    let _ = write!(
        out,
        "<?xml-stylesheet type=\"text/xsl\" href=\"{}\" ?>",
        xml(stylesheet)
    );
    out.push_str("<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\"");
    match kind {
        Kind::Video => {
            out.push_str(" xmlns:video=\"http://www.google.com/schemas/sitemap-video/1.1\"")
        }
        Kind::News => {
            out.push_str(" xmlns:news=\"http://www.google.com/schemas/sitemap-news/0.9\"")
        }
        Kind::Plain => {}
    }
    out.push('>');
    for e in entries {
        out.push_str("<url>");
        let _ = write!(out, "<loc>{}</loc>", xml(&e.loc));
        if let Some(lastmod) = &e.lastmod {
            let _ = write!(out, "<lastmod>{}</lastmod>", xml(lastmod));
        }
        out.push_str(&e.extra);
        out.push_str("</url>");
    }
    out.push_str("</urlset>\n");
    out
}

/// The XML of the sitemap index of `locs`.
pub fn sitemap_index(locs: &[String], stylesheet: &str) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>");
    let _ = write!(
        out,
        "<?xml-stylesheet type=\"text/xsl\" href=\"{}\" ?>",
        xml(stylesheet)
    );
    out.push_str("<sitemapindex xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">");
    for loc in locs {
        let _ = write!(out, "<sitemap><loc>{}</loc></sitemap>", xml(loc));
    }
    out.push_str("</sitemapindex>\n");
    out
}

/// A sitemap's stylesheet (`wp-sitemap.xsl`) and the index's (`wp-sitemap-index.xsl`): a plain
/// table of the addresses, which a browser shows instead of the raw XML.
pub fn stylesheet(index: bool) -> String {
    let (title, root, row) = if index {
        (
            "XML Sitemap Index",
            "sitemap:sitemapindex/sitemap:sitemap",
            "Sitemap",
        )
    } else {
        ("XML Sitemap", "sitemap:urlset/sitemap:url", "URL")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <xsl:stylesheet version=\"1.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" \
         xmlns:sitemap=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n\
         <xsl:output method=\"html\" encoding=\"UTF-8\" indent=\"yes\"/>\n\
         <xsl:template match=\"/\"><html><head><title>{title}</title>\n\
         <style>body{{font-family:sans-serif;margin:2rem}}table{{border-collapse:collapse}}\
         td,th{{border-bottom:1px solid #ccc;padding:.4rem .8rem;text-align:left}}</style></head>\n\
         <body><h1>{title}</h1><table><tr><th>{row}</th><th>Last modified</th></tr>\n\
         <xsl:for-each select=\"{root}\"><tr><td><a href=\"{{sitemap:loc}}\">\
         <xsl:value-of select=\"sitemap:loc\"/></a></td>\
         <td><xsl:value-of select=\"sitemap:lastmod\"/></td></tr></xsl:for-each>\n\
         </table></body></html></xsl:template></xsl:stylesheet>\n"
    )
}

// ---------------------------------------------------------------------------------------------
// What is in the sitemaps

impl Site<'_> {
    fn w3c(&self, utc: NaiveDateTime) -> String {
        local(utc, self.offset)
            .format("%Y-%m-%dT%H:%M:%S%:z")
            .to_string()
    }

    fn index_url(&self) -> String {
        if self.structure.is_plain() {
            format!("{}/?sitemap=index", self.home)
        } else {
            format!("{}/wp-sitemap.xml", self.home)
        }
    }

    /// The address of page `page` of the sitemap `provider` (`posts`, `taxonomies`, `video`,
    /// `news`) and `subtype`, as `WP_Sitemaps_Provider::get_sitemap_url` makes it.
    fn sitemap_url(&self, provider: &str, subtype: &str, page: i64) -> String {
        if self.structure.is_plain() {
            let mut query = format!("sitemap={provider}");
            if !subtype.is_empty() {
                let _ = write!(query, "&sitemap-subtype={subtype}");
            }
            let _ = write!(query, "&paged={page}");
            format!("{}/?{query}", self.home)
        } else if subtype.is_empty() {
            format!("{}/wp-sitemap-{provider}-{page}.xml", self.home)
        } else {
            format!("{}/wp-sitemap-{provider}-{subtype}-{page}.xml", self.home)
        }
    }

    fn stylesheet_url(&self, index: bool) -> String {
        let kind = if index { "index" } else { "sitemap" };
        if self.structure.is_plain() {
            format!("{}/?sitemap-stylesheet={kind}", self.home)
        } else if index {
            format!("{}/wp-sitemap-index.xsl", self.home)
        } else {
            format!("{}/wp-sitemap.xsl", self.home)
        }
    }

    /// The post types with a sitemap: posts, pages, and the registry's public custom types,
    /// without the ones the settings leave out.
    pub fn post_types(&self, settings: &Settings) -> Vec<String> {
        let mut types = vec!["post".to_owned(), "page".to_owned()];
        if let Some(registry) = self.registry {
            for def in registry.all_post_types() {
                if matches!(def.slug.as_str(), "post" | "page" | "attachment")
                    || !def.effective_publicly_queryable()
                {
                    continue;
                }
                types.push(def.slug);
            }
        }
        types.retain(|t| !settings.exclude_post_types.contains(t));
        types
    }

    /// The taxonomies with a sitemap: categories, tags and the registry's public taxonomies,
    /// without the ones the settings leave out.
    pub fn taxonomies(&self, settings: &Settings) -> Vec<Taxonomy> {
        let mut out = vec![Taxonomy::CATEGORY, Taxonomy::POST_TAG];
        if let Some(registry) = self.registry {
            for def in registry.all_taxonomies() {
                if matches!(def.slug.as_str(), "category" | "post_tag") || !def.public {
                    continue;
                }
                out.push(def.to_taxonomy());
            }
        }
        out.retain(|t| !settings.exclude_taxonomies.iter().any(|x| *x == *t.name));
        out
    }

    /// The post types whose published posts make their author public: posts, pages, and the
    /// registry's public types that support authors (`WP_Sitemaps_Users` asks for those). The
    /// settings' exclusions do not apply to authors.
    fn author_types(&self) -> Vec<String> {
        let mut types = vec!["post".to_owned(), "page".to_owned()];
        if let Some(registry) = self.registry {
            for def in registry.all_post_types() {
                if matches!(def.slug.as_str(), "post" | "page" | "attachment")
                    || !def.effective_publicly_queryable()
                    || !def.supports(Support::Author)
                {
                    continue;
                }
                types.push(def.slug);
            }
        }
        types
    }

    fn archives(&self) -> ArchiveRules {
        match self.registry {
            Some(registry) => ArchiveRules::of(&registry.all_post_types())
                .with_taxonomies(&registry.all_taxonomies()),
            None => ArchiveRules::default(),
        }
    }
}

fn pages_of(count: i64) -> i64 {
    (count + MAX_URLS - 1) / MAX_URLS
}

const PUBLIC_POST: &str = "status = 'publish' AND (password IS NULL OR password = '')";

async fn count_posts(db: &Database, post_type: &str) -> Result<i64, Error> {
    raw::fetch_scalar(
        db,
        &format!("SELECT COUNT(*) FROM posts WHERE post_type = ? AND {PUBLIC_POST}"),
        &[post_type.into()],
    )
    .await
}

/// The condition that picks the users with a published post of one of `types`, as WordPress's
/// `has_published_posts` does, and its binds.
fn authors_with_posts(types: &[String]) -> (String, Vec<Value>) {
    let marks = vec!["?"; types.len()].join(", ");
    let binds = types.iter().map(|t| t.as_str().into()).collect();
    (
        format!(
            "id IN (SELECT author_id FROM posts WHERE status = 'publish' AND post_type IN ({marks}))"
        ),
        binds,
    )
}

async fn count_authors(db: &Database, types: &[String]) -> Result<i64, Error> {
    if types.is_empty() {
        return Ok(0);
    }
    let (condition, binds) = authors_with_posts(types);
    raw::fetch_scalar(
        db,
        &format!("SELECT COUNT(*) FROM users WHERE {condition}"),
        &binds,
    )
    .await
}

async fn posts_by_ids(db: &Database, ids: &[i64]) -> Result<Vec<Post>, Error> {
    let mut by_id: BTreeMap<i64, Post> = BTreeMap::new();
    for chunk in ids.chunks(500) {
        for post in Post::query()
            .where_in(Post::PRIMARY_KEY, chunk.to_vec())
            .get(db)
            .await?
        {
            by_id.insert(post.id, post);
        }
    }
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Json::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

impl Site<'_> {
    async fn post_entries(
        &self,
        post_type: &str,
        page: i64,
        settings: &Settings,
    ) -> Result<Vec<Entry>, Error> {
        if !self.post_types(settings).iter().any(|t| t == post_type) {
            return Ok(Vec::new());
        }
        let ids: Vec<(i64,)> = raw::fetch_all(
            self.db,
            &format!(
                "SELECT id FROM posts WHERE post_type = ? AND {PUBLIC_POST} ORDER BY id \
                 LIMIT ? OFFSET ?"
            ),
            &[
                post_type.into(),
                MAX_URLS.into(),
                ((page - 1) * MAX_URLS).into(),
            ],
        )
        .await?;
        let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
        let posts = posts_by_ids(self.db, &ids).await?;
        let links = post_links(self.db, self.structure, &posts).await?;
        let mut out = Vec::new();
        // The home page comes first on the first page of the pages when the site shows its posts
        // there (`WP_Sitemaps_Posts::get_url_list`).
        if post_type == "page" && page == 1 {
            let on_front = text_option(self.db, "show_on_front").await?;
            if on_front.is_empty() || on_front == "posts" {
                let latest: Option<(NaiveDateTime,)> = raw::fetch_optional(
                    self.db,
                    &format!(
                        "SELECT modified_at FROM posts WHERE post_type = 'post' AND {PUBLIC_POST} \
                         ORDER BY modified_at DESC LIMIT 1"
                    ),
                    &[],
                )
                .await?;
                out.push(entry(
                    format!("{}/", self.home),
                    latest.map(|(d,)| self.w3c(d)),
                ));
            }
        }
        for (post, link) in posts.iter().zip(links) {
            out.push(entry(
                format!("{}{link}", self.home),
                Some(self.w3c(post.modified_at)),
            ));
        }
        Ok(out)
    }

    async fn terms_of(&self, taxonomy: &Taxonomy) -> Result<Vec<Term>, Error> {
        let mut terms = Term::all(self.db, taxonomy).await?;
        terms.retain(|t| t.count > 0);
        Ok(terms)
    }

    async fn term_entries(
        &self,
        taxonomy: &str,
        page: i64,
        settings: &Settings,
    ) -> Result<Vec<Entry>, Error> {
        let Some(taxonomy) = self
            .taxonomies(settings)
            .into_iter()
            .find(|t| *t.name == *taxonomy)
        else {
            return Ok(Vec::new());
        };
        let terms = self.terms_of(&taxonomy).await?;
        let start = usize::try_from((page - 1) * MAX_URLS).unwrap_or(usize::MAX);
        let slice: Vec<Term> = terms
            .into_iter()
            .skip(start)
            .take(usize::try_from(MAX_URLS).unwrap_or(2000))
            .collect();
        let links = term_links_with(self.db, self.structure, &slice, &self.archives()).await?;
        Ok(links
            .into_iter()
            .flatten()
            .map(|link| entry(format!("{}{link}", self.home), None))
            .collect())
    }

    /// One page of the users sitemap: the author archive of each user with a published post of
    /// an author type, in id order (`WP_Sitemaps_Users`). A user with no nicename on a pretty
    /// structure has no archive address and is left out.
    async fn user_entries(&self, page: i64) -> Result<Vec<Entry>, Error> {
        let types = self.author_types();
        if types.is_empty() {
            return Ok(Vec::new());
        }
        let (condition, mut binds) = authors_with_posts(&types);
        binds.push(MAX_URLS.into());
        binds.push(((page - 1) * MAX_URLS).into());
        let ids: Vec<(i64,)> = raw::fetch_all(
            self.db,
            &format!("SELECT id FROM users WHERE {condition} ORDER BY id LIMIT ? OFFSET ?"),
            &binds,
        )
        .await?;
        let names = nicenames(self.db).await?;
        Ok(ids
            .into_iter()
            .filter_map(|(id,)| {
                let nicename = names.get(&id).map_or("", String::as_str);
                author_link(self.structure, id, nicename)
            })
            .map(|link| entry(format!("{}{link}", self.home), None))
            .collect())
    }

    /// The posts that have a video, in id order.
    async fn video_posts(&self, settings: &Settings) -> Result<Vec<Post>, Error> {
        let types = self.post_types(settings);
        if types.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; types.len()].join(", ");
        let mut binds: Vec<Value> = types.iter().map(|t| t.as_str().into()).collect();
        binds.push(VIDEOS_META.into());
        let ids: Vec<(i64,)> = raw::fetch_all(
            self.db,
            &format!(
                "SELECT id FROM posts WHERE post_type IN ({marks}) AND {PUBLIC_POST} AND \
                 (content LIKE '%youtu%' OR content LIKE '%<video%' OR id IN \
                 (SELECT post_id FROM post_meta WHERE meta_key = ?)) ORDER BY id"
            ),
            &binds,
        )
        .await?;
        let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
        posts_by_ids(self.db, &ids).await
    }

    async fn video_entries(&self, settings: &Settings) -> Result<Vec<Entry>, Error> {
        let posts = self.video_posts(settings).await?;
        let links = post_links(self.db, self.structure, &posts).await?;
        let mut out = Vec::new();
        for (post, link) in posts.iter().zip(links) {
            // The rows of the videos repeater, read as ACF stores them (a count and one row per
            // video), not as the raw count row.
            let manual = match crate::types::field_storage::load_field(
                self.db,
                &crate::types::FieldLocation::Post(post.id),
                &super::schema::videos_field(),
                "",
            )
            .await
            {
                Ok(value) => value,
                Err(MetaError::InvalidJson(_)) => None,
                Err(MetaError::Database(e)) => return Err(e),
            };
            let featured = crate::front::featured_image(self.db, self.home, post)
                .await
                .ok()
                .flatten()
                .map(|image| image.url);
            let videos = videos_of(post, manual.as_ref(), featured.as_deref(), self.home);
            if videos.is_empty() {
                continue;
            }
            let mut extra = String::new();
            for video in &videos {
                extra.push_str(&video.xml());
            }
            out.push(Entry {
                loc: format!("{}{link}", self.home),
                lastmod: Some(self.w3c(post.modified_at)),
                extra,
            });
        }
        Ok(out)
    }

    async fn news_entries(&self, settings: &Settings) -> Result<Vec<Entry>, Error> {
        let types: Vec<String> = if settings.news_post_types.is_empty() {
            vec!["post".to_owned()]
        } else {
            settings.news_post_types.clone()
        };
        let marks = vec!["?"; types.len()].join(", ");
        let mut binds: Vec<Value> = types.iter().map(|t| t.as_str().into()).collect();
        binds.push((Utc::now().naive_utc() - Duration::days(NEWS_DAYS)).into());
        binds.push(NEWS_MAX_URLS.into());
        let ids: Vec<(i64,)> = raw::fetch_all(
            self.db,
            &format!(
                "SELECT id FROM posts WHERE post_type IN ({marks}) AND {PUBLIC_POST} AND \
                 published_at >= ? ORDER BY published_at DESC, id DESC LIMIT ?"
            ),
            &binds,
        )
        .await?;
        let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
        let posts = posts_by_ids(self.db, &ids).await?;
        let links = post_links(self.db, self.structure, &posts).await?;
        let name = if settings.news_name.is_empty() {
            self.name.to_owned()
        } else {
            settings.news_name.clone()
        };
        let language = self.language.split(['-', '_']).next().unwrap_or("en");
        let mut out = Vec::new();
        for (post, link) in posts.iter().zip(links) {
            let published = post.published_at.unwrap_or(post.modified_at);
            let extra = format!(
                "<news:news><news:publication><news:name>{}</news:name>\
                 <news:language>{}</news:language></news:publication>\
                 <news:publication_date>{}</news:publication_date>\
                 <news:title>{}</news:title></news:news>",
                xml(&name),
                xml(language),
                xml(&self.w3c(published)),
                xml(&strip_all_tags(&post.title)),
            );
            out.push(Entry {
                loc: format!("{}{link}", self.home),
                lastmod: None,
                extra,
            });
        }
        Ok(out)
    }

    /// Every sitemap page the index lists: `(provider, subtype, page)`.
    async fn sitemap_pages(
        &self,
        settings: &Settings,
    ) -> Result<Vec<(&'static str, String, i64)>, Error> {
        let mut pages = Vec::new();
        for post_type in self.post_types(settings) {
            for page in 1..=pages_of(count_posts(self.db, &post_type).await?) {
                pages.push(("posts", post_type.clone(), page));
            }
        }
        for taxonomy in self.taxonomies(settings) {
            let count = i64::try_from(self.terms_of(&taxonomy).await?.len()).unwrap_or(0);
            for page in 1..=pages_of(count) {
                pages.push(("taxonomies", taxonomy.name.to_string(), page));
            }
        }
        let authors = count_authors(self.db, &self.author_types()).await?;
        for page in 1..=pages_of(authors) {
            pages.push(("users", String::new(), page));
        }
        if settings.video {
            let count = i64::try_from(self.video_entries(settings).await?.len()).unwrap_or(0);
            for page in 1..=pages_of(count) {
                pages.push(("video", String::new(), page));
            }
        }
        if settings.news && !self.news_entries(settings).await?.is_empty() {
            pages.push(("news", String::new(), 1));
        }
        Ok(pages)
    }

    /// The addresses of every sitemap page, for the index and for `robots.txt`.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn sitemap_locs(&self, settings: &Settings) -> Result<Vec<String>, Error> {
        Ok(self
            .sitemap_pages(settings)
            .await?
            .into_iter()
            .map(|(provider, subtype, page)| self.sitemap_url(provider, &subtype, page))
            .collect())
    }
}

/// Whether the sitemaps are served: the settings are on and the site is public
/// (`WP_Sitemaps::sitemaps_enabled`).
pub fn served(settings: &Settings, public: bool) -> bool {
    settings.enabled && public
}

/// The index address, for `robots.txt`'s `Sitemap:` line (`WP_Sitemaps::add_robots`).
pub fn index_address(site: &Site<'_>) -> String {
    site.index_url()
}

// ---------------------------------------------------------------------------------------------
// Videos

/// One video of a post.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Video {
    thumbnail: String,
    title: String,
    description: String,
    content_loc: Option<String>,
    player_loc: Option<String>,
    duration: Option<i64>,
}

impl Video {
    fn xml(&self) -> String {
        let mut out = String::from("<video:video>");
        let _ = write!(
            out,
            "<video:thumbnail_loc>{}</video:thumbnail_loc>",
            xml(&self.thumbnail)
        );
        let _ = write!(out, "<video:title>{}</video:title>", xml(&self.title));
        let _ = write!(
            out,
            "<video:description>{}</video:description>",
            xml(&self.description)
        );
        if let Some(loc) = &self.content_loc {
            let _ = write!(out, "<video:content_loc>{}</video:content_loc>", xml(loc));
        }
        if let Some(loc) = &self.player_loc {
            let _ = write!(out, "<video:player_loc>{}</video:player_loc>", xml(loc));
        }
        if let Some(seconds) = self.duration.filter(|s| (1..=28_800).contains(s)) {
            let _ = write!(out, "<video:duration>{seconds}</video:duration>");
        }
        out.push_str("</video:video>");
        out
    }
}

fn youtube_id(url: &str) -> Option<String> {
    static_regex(
        r"(?i)(?:youtube(?:-nocookie)?\.com/(?:watch\?(?:[^\s\x22'<>]*&)?v=|embed/|v/|shorts/)|youtu\.be/)([A-Za-z0-9_-]{11})",
    )
    .captures(url)
    .map(|c| c[1].to_owned())
}

fn static_regex(pattern: &str) -> Regex {
    // The patterns are literals of this module and compile.
    Regex::new(pattern).unwrap_or_else(|e| panic!("sitemap pattern `{pattern}`: {e}"))
}

fn absolute(home: &str, url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(url.to_owned())
    } else if let Some(rest) = url.strip_prefix("//") {
        Some(format!("https://{rest}"))
    } else if url.starts_with('/') {
        Some(format!("{home}{url}"))
    } else {
        None
    }
}

fn youtube_video(id: &str, title: &str, description: &str) -> Video {
    Video {
        thumbnail: format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"),
        title: title.to_owned(),
        description: description.to_owned(),
        player_loc: Some(format!("https://www.youtube.com/embed/{id}")),
        ..Video::default()
    }
}

/// The videos of `post`: the editor's rows (`manual`), the YouTube addresses in the content and
/// its `<video>` elements. A video with no thumbnail is left out (Google requires one), and a
/// YouTube video is listed once.
fn videos_of(post: &Post, manual: Option<&Json>, featured: Option<&str>, home: &str) -> Vec<Video> {
    let title: String = strip_all_tags(&post.title).chars().take(100).collect();
    let title = if title.trim().is_empty() {
        "Video".to_owned()
    } else {
        title
    };
    let description: String = {
        let text = if post.excerpt.trim().is_empty() {
            strip_all_tags(&post.content)
        } else {
            strip_all_tags(&post.excerpt)
        };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text: String = text.chars().take(2000).collect();
        if text.is_empty() { title.clone() } else { text }
    };
    let mut videos: Vec<Video> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // The editor's rows win.
    for row in manual.and_then(Json::as_array).into_iter().flatten() {
        let text = |key: &str| {
            row.get(key)
                .and_then(Json::as_str)
                .unwrap_or_default()
                .trim()
        };
        let Some(url) = absolute(home, text("url")) else {
            continue;
        };
        let row_title = if text("title").is_empty() {
            title.clone()
        } else {
            text("title").chars().take(100).collect()
        };
        let row_description = if text("description").is_empty() {
            description.clone()
        } else {
            text("description").chars().take(2000).collect()
        };
        let duration = row.get("duration").and_then(|d| {
            d.as_i64()
                .or_else(|| d.as_str().and_then(|s| s.trim().parse().ok()))
        });
        let mut video = if let Some(id) = youtube_id(&url) {
            seen.push(id.clone());
            youtube_video(&id, &row_title, &row_description)
        } else {
            Video {
                title: row_title,
                description: row_description,
                content_loc: Some(url),
                ..Video::default()
            }
        };
        if let Some(thumbnail) = absolute(home, text("thumbnail")) {
            video.thumbnail = thumbnail;
        } else if video.thumbnail.is_empty() {
            video.thumbnail = featured.unwrap_or_default().to_owned();
        }
        video.duration = duration;
        videos.push(video);
    }
    let yt = static_regex(
        r"(?i)(?:youtube(?:-nocookie)?\.com/(?:watch\?(?:[^\s\x22'<>]*&)?v=|embed/|v/|shorts/)|youtu\.be/)([A-Za-z0-9_-]{11})",
    );
    for caps in yt.captures_iter(&post.content) {
        let id = caps[1].to_owned();
        if !seen.contains(&id) {
            seen.push(id.clone());
            videos.push(youtube_video(&id, &title, &description));
        }
    }
    let block = static_regex(r"(?is)<video\b[^>]*>.*?</video>");
    let src = static_regex(r#"(?is)\bsrc\s*=\s*["']([^"']+)["']"#);
    let poster = static_regex(r#"(?is)\bposter\s*=\s*["']([^"']+)["']"#);
    for found in block.find_iter(&post.content) {
        let html = found.as_str();
        let Some(url) = src.captures(html).and_then(|c| absolute(home, &c[1])) else {
            continue;
        };
        let thumbnail = poster
            .captures(html)
            .and_then(|c| absolute(home, &c[1]))
            .or_else(|| featured.map(str::to_owned))
            .unwrap_or_default();
        videos.push(Video {
            thumbnail,
            title: title.clone(),
            description: description.clone(),
            content_loc: Some(url),
            ..Video::default()
        });
    }
    videos.retain(|v| !v.thumbnail.is_empty());
    videos
}

// ---------------------------------------------------------------------------------------------
// Requests

/// The sitemap or stylesheet a request asks for, from the path and the query string: the index,
/// a sitemap `(provider, subtype, page)`, or a stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    Index,
    Sitemap(String, String, i64),
    Stylesheet(bool),
}

fn asked(path: &str, query: &Query) -> Option<Asked> {
    let path = path.trim_start_matches('/');
    match path {
        "wp-sitemap.xml" => return Some(Asked::Index),
        "wp-sitemap.xsl" => return Some(Asked::Stylesheet(false)),
        "wp-sitemap-index.xsl" => return Some(Asked::Stylesheet(true)),
        "" => {}
        other => {
            let name = other.strip_prefix("wp-sitemap-")?.strip_suffix(".xml")?;
            // `wp-sitemap-{provider}-{subtype}-{n}` or `wp-sitemap-{provider}-{n}`.
            let (rest, page) = name.rsplit_once('-')?;
            let page: i64 = page.parse().ok().filter(|p| *p > 0)?;
            let (provider, subtype) = rest.split_once('-').unwrap_or((rest, ""));
            if provider.is_empty() || !provider.chars().all(|c| c.is_ascii_lowercase()) {
                return None;
            }
            return Some(Asked::Sitemap(
                provider.to_owned(),
                subtype.to_owned(),
                page,
            ));
        }
    }
    // The plain-permalink forms, at the root.
    if let Some(kind) = query.get("sitemap-stylesheet") {
        return match kind {
            "sitemap" => Some(Asked::Stylesheet(false)),
            "index" => Some(Asked::Stylesheet(true)),
            _ => None,
        };
    }
    match query.get("sitemap")? {
        "index" => Some(Asked::Index),
        provider => {
            let page = query
                .get("paged")
                .and_then(|p| p.parse::<i64>().ok())
                .filter(|p| *p > 0)
                .unwrap_or(1);
            Some(Asked::Sitemap(
                provider.to_owned(),
                query.get("sitemap-subtype").unwrap_or_default().to_owned(),
                page,
            ))
        }
    }
}

/// What a request for a sitemap gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The request is not for a sitemap: resolve the path as any other.
    Other,
    /// The sitemap, the index or the stylesheet.
    Document(Document),
    /// A sitemap request with nothing to serve (not served, no such sitemap, or a sitemap with no
    /// address): a 404, as `WP_Sitemaps::render_sitemaps` sends.
    NotFound,
}

/// The sitemap, index or stylesheet that `path` and `query` ask for ([`Answer`]).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn respond(site: &Site<'_>, path: &str, query: &Query) -> Result<Answer, Error> {
    let Some(asked) = asked(path, query) else {
        return Ok(Answer::Other);
    };
    let settings = Settings::load(site.db).await?;
    if !served(&settings, site.public) {
        return Ok(Answer::NotFound);
    }
    let document = |body: String, content_type| Answer::Document(Document { content_type, body });
    match asked {
        Asked::Stylesheet(index) => Ok(document(stylesheet(index), XML_CONTENT_TYPE)),
        Asked::Index => {
            let locs = site.sitemap_locs(&settings).await?;
            Ok(document(
                sitemap_index(&locs, &site.stylesheet_url(true)),
                XML_CONTENT_TYPE,
            ))
        }
        Asked::Sitemap(provider, subtype, page) => {
            let entries = match provider.as_str() {
                "posts" => site.post_entries(&subtype, page, &settings).await?,
                "taxonomies" => site.term_entries(&subtype, page, &settings).await?,
                "users" if subtype.is_empty() => site.user_entries(page).await?,
                "video" if settings.video && subtype.is_empty() => {
                    let all = site.video_entries(&settings).await?;
                    let start = usize::try_from((page - 1) * MAX_URLS).unwrap_or(usize::MAX);
                    all.into_iter().skip(start).take(2000).collect()
                }
                "news" if settings.news && subtype.is_empty() && page == 1 => {
                    site.news_entries(&settings).await?
                }
                _ => Vec::new(),
            };
            // A sitemap with no address is a 404 (`WP_Sitemaps::render_sitemaps`).
            if entries.is_empty() {
                return Ok(Answer::NotFound);
            }
            let kind = match provider.as_str() {
                "video" => "video",
                "news" => "news",
                _ => "",
            };
            Ok(document(
                urlset(&entries, &site.stylesheet_url(false), kind),
                XML_CONTENT_TYPE,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_read_as_wordpress_routes_them() {
        let q = Query::parse("");
        assert_eq!(asked("/wp-sitemap.xml", &q), Some(Asked::Index));
        assert_eq!(
            asked("/wp-sitemap-posts-post-1.xml", &q),
            Some(Asked::Sitemap("posts".into(), "post".into(), 1))
        );
        assert_eq!(
            asked("/wp-sitemap-taxonomies-post_tag-2.xml", &q),
            Some(Asked::Sitemap("taxonomies".into(), "post_tag".into(), 2))
        );
        assert_eq!(
            asked("/wp-sitemap-video-1.xml", &q),
            Some(Asked::Sitemap("video".into(), String::new(), 1))
        );
        assert_eq!(asked("/wp-sitemap-posts-post-0.xml", &q), None);
        assert_eq!(asked("/hello/", &q), None);
        let plain = Query::parse("sitemap=posts&sitemap-subtype=page&paged=3");
        assert_eq!(
            asked("/", &plain),
            Some(Asked::Sitemap("posts".into(), "page".into(), 3))
        );
        assert_eq!(
            asked("/", &Query::parse("sitemap=index")),
            Some(Asked::Index)
        );
    }

    #[test]
    fn youtube_addresses_are_found() {
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?t=3",
            "<iframe src=\"https://www.youtube.com/embed/dQw4w9WgXcQ\"></iframe>",
            "https://www.youtube.com/watch?feature=share&v=dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(url).as_deref(), Some("dQw4w9WgXcQ"), "{url}");
        }
        assert_eq!(youtube_id("https://example.test/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn the_documents_are_escaped_xml() {
        let doc = urlset(
            &[entry(
                "https://x.test/?a=1&b=2".into(),
                Some("2026-03-01T00:00:00+00:00".into()),
            )],
            "https://x.test/wp-sitemap.xsl",
            "",
        );
        assert!(
            doc.contains("<loc>https://x.test/?a=1&amp;b=2</loc>"),
            "{doc}"
        );
        assert!(doc.contains("<lastmod>2026-03-01T00:00:00+00:00</lastmod>"));
        let index = sitemap_index(&["https://x.test/wp-sitemap-posts-post-1.xml".into()], "s");
        assert!(
            index.contains(
                "<sitemap><loc>https://x.test/wp-sitemap-posts-post-1.xml</loc></sitemap>"
            )
        );
    }
}
