//! Accessible breadcrumbs: the trail of a post, page, term or archive, prepared here for the
//! theme (Propel has no queries and no comparisons), and the settings that shape it.
//!
//! The trail is the theme's `breadcrumbs` variable: `items` (each with `name`, `url`, which is
//! empty for an item that is not a link, `current` and `position`), `label` (the navigation's
//! accessible name), `separator` and `separator_css`. The theme prints it with its
//! `partials/breadcrumbs` (Twenty Twenty-Six has one): a `<nav aria-label>` around an ordered
//! list, marked up as a schema.org BreadcrumbList with microdata, the current page with
//! `aria-current="page"`, and the separators drawn by CSS (`::before`), so a screen reader does
//! not read them.
//!
//! # The trail
//!
//! - A post, page or entry: Home, then its ancestors (a page's parents), or for other types the
//!   archive of its post type when it has one, then the terms of one taxonomy (the deepest term
//!   the post has, with the term's ancestors), then the title. The taxonomy is the one the
//!   post type's settings name, or `category` for posts and the first hierarchical taxonomy of
//!   another type.
//! - A term's archive: Home, the term's ancestors, the term. A post type's archive: Home, the
//!   type's name. A date or author archive, a search and a not-found page: Home and its title.
//! - The front page has none.
//!
//! # Settings
//!
//! The option [`OPTION`] holds the global settings (the separator, the label of Home, whether to
//! show Home and the current page, whether the current page is a link) and the settings per post
//! type (its taxonomy, whether to show its archive, or no trail at all) and per taxonomy (no
//! trail). A term has its own two settings in its meta: [`TITLE_META`] replaces its name in
//! the trail and [`HIDDEN_META`] leaves it out.

use orbit_orm::{Database, Error, Model};
use serde::Serialize;
use serde_json::Value;

use super::front::readable;
use crate::content::{
    PermalinkStructure, Post, Taxonomy, Term, get_option, get_post_meta, get_term_meta,
};
use crate::front::{Archive, ArchiveRules, Resolved, post_links, term_links_with};
use crate::types::Registry;

/// The option that holds the settings.
pub const OPTION: &str = "mc_seo_breadcrumbs";

/// The term meta that replaces the term's name in the trail.
pub const TITLE_META: &str = "mc_seo_breadcrumb_title";

/// The term meta that leaves the term out of the trail.
pub const HIDDEN_META: &str = "mc_seo_breadcrumb_hidden";

/// The post meta that replaces the post's title as the last item of the trail.
pub const POST_TITLE_META: &str = "mc_seo_breadcrumb_title";

/// The post meta that gives the post no trail.
pub const POST_HIDDEN_META: &str = "mc_seo_breadcrumb_hidden";

/// The accessible name of the navigation.
pub const LABEL: &str = "Breadcrumb";

/// The settings of one post type.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PostTypeSetting {
    /// The post type.
    pub post_type: String,
    /// The taxonomy of the trail; empty for the default.
    pub taxonomy: String,
    /// Whether the post type's archive is in the trail.
    pub show_archive: bool,
    /// Whether the post type has a trail at all.
    pub enabled: bool,
}

/// The breadcrumbs' settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether breadcrumbs are on.
    pub enabled: bool,
    /// The separator between items, at most three characters.
    pub separator: String,
    /// The text of the first item.
    pub home_label: String,
    /// Whether Home is in the trail.
    pub show_home: bool,
    /// Whether the current page is the last item.
    pub show_current: bool,
    /// Whether the current page is a link.
    pub link_current: bool,
    /// The post types with settings of their own.
    pub post_types: Vec<PostTypeSetting>,
    /// The taxonomies that have no trail: `(taxonomy, enabled)`.
    pub taxonomies: Vec<(String, bool)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            separator: "\u{203a}".to_owned(),
            home_label: "Home".to_owned(),
            show_home: true,
            show_current: true,
            link_current: false,
            post_types: Vec::new(),
            taxonomies: Vec::new(),
        }
    }
}

fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true" | "on"),
        Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
        _ => false,
    }
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.trim().to_owned(),
        _ => String::new(),
    }
}

fn list(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(s)) => match serde_json::from_str(s) {
            Ok(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The separator as it is kept: at most three characters, none that can break a CSS string or
/// the markup.
pub fn clean_separator(separator: &str) -> String {
    separator
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\\' | '\'' | '"' | '<' | '>' | '&') && !c.is_control())
        .take(3)
        .collect()
}

impl Settings {
    /// The settings of the option's value; what is missing is the default.
    pub fn from_value(value: &Value) -> Self {
        let defaults = Self::default();
        let Some(object) = value.as_object() else {
            return defaults;
        };
        let separator = match object.get("separator") {
            Some(Value::String(s)) => clean_separator(s),
            _ => defaults.separator.clone(),
        };
        let home_label = text(object.get("home_label"));
        Self {
            enabled: !flag(object.get("disabled")),
            separator,
            home_label: if home_label.is_empty() {
                defaults.home_label
            } else {
                home_label
            },
            show_home: !flag(object.get("hide_home")),
            show_current: !flag(object.get("hide_current")),
            link_current: flag(object.get("link_current")),
            post_types: list(object.get("post_types"))
                .iter()
                .filter_map(|row| {
                    let post_type = text(row.get("post_type"));
                    (!post_type.is_empty()).then(|| PostTypeSetting {
                        post_type,
                        taxonomy: text(row.get("taxonomy")),
                        show_archive: !flag(row.get("hide_archive")),
                        enabled: !flag(row.get("disabled")),
                    })
                })
                .collect(),
            taxonomies: list(object.get("taxonomies"))
                .iter()
                .filter_map(|row| {
                    let taxonomy = text(row.get("taxonomy"));
                    (!taxonomy.is_empty()).then(|| (taxonomy, !flag(row.get("disabled"))))
                })
                .collect(),
        }
    }

    /// The settings of `post_type`: the row it has, or the defaults.
    pub fn post_type(&self, post_type: &str) -> PostTypeSetting {
        self.post_types
            .iter()
            .find(|row| row.post_type == post_type)
            .cloned()
            .unwrap_or(PostTypeSetting {
                post_type: post_type.to_owned(),
                taxonomy: String::new(),
                show_archive: true,
                enabled: true,
            })
    }

    fn taxonomy_enabled(&self, taxonomy: &str) -> bool {
        self.taxonomies
            .iter()
            .find(|(name, _)| name == taxonomy)
            .is_none_or(|(_, enabled)| *enabled)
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
}

/// One item of the trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Crumb {
    /// The text.
    pub name: String,
    /// The address, empty for an item that is not a link.
    pub url: String,
    /// Whether it is the current page.
    pub current: bool,
    /// Its place in the trail, from 1.
    pub position: usize,
}

/// The trail as the theme's `breadcrumbs` variable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Breadcrumbs {
    /// The items; empty when the page has no trail.
    pub items: Vec<Crumb>,
    /// The navigation's accessible name.
    pub label: String,
    /// The separator, as text.
    pub separator: String,
    /// The separator as a CSS string (`'›'`), for the list's `--mc-breadcrumb-separator`.
    pub separator_css: String,
}

/// What the trail needs from the request.
pub struct Request<'a> {
    /// The site's database.
    pub db: &'a Database,
    /// The registry of custom post types and taxonomies, when there is one.
    pub registry: Option<&'a Registry>,
    /// The site's address without a trailing slash; empty for links from the root.
    pub home: &'a str,
    /// The permalink structure.
    pub structure: &'a PermalinkStructure,
    /// The archives the registry's types and taxonomies have.
    pub rules: &'a ArchiveRules,
    /// What the request resolved to.
    pub resolved: &'a Resolved,
}

type Item = (String, String);

/// The path of the archive of `post_type`, or `None` when it has none.
fn archive_link(
    structure: &PermalinkStructure,
    rules: &ArchiveRules,
    post_type: &str,
) -> Option<String> {
    let (_, path) = rules.with_archive.iter().find(|(t, _)| t == post_type)?;
    if structure.is_plain() {
        return Some(format!("/?post_type={post_type}"));
    }
    let front = structure.front().trim_matches('/');
    let mut link = if front.is_empty() {
        format!("/{path}")
    } else {
        format!("/{front}/{path}")
    };
    if structure.uses_trailing_slash() {
        link.push('/');
    }
    Some(link)
}

async fn term_flag(db: &Database, term_id: i64, key: &str) -> Result<bool, Error> {
    Ok(readable(get_term_meta(db, term_id, key).await)?.is_some_and(|v| flag(Some(&v))))
}

async fn term_title(db: &Database, term: &Term) -> Result<String, Error> {
    Ok(
        match readable(get_term_meta(db, term.term_id, TITLE_META).await)? {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => term.name.clone(),
        },
    )
}

/// The items of `terms` (top-down), each linked to its archive and named as its meta says, a
/// term whose meta hides it left out.
async fn term_items(request: &Request<'_>, terms: &[Term]) -> Result<Vec<Item>, Error> {
    let links = term_links_with(request.db, request.structure, terms, request.rules).await?;
    let mut items = Vec::new();
    for (term, link) in terms.iter().zip(links) {
        if term_flag(request.db, term.term_id, HIDDEN_META).await? {
            continue;
        }
        let url = link
            .map(|path| format!("{}{path}", request.home))
            .unwrap_or_default();
        items.push((term_title(request.db, term).await?, url));
    }
    Ok(items)
}

/// `term` and its ancestors in `taxonomy`, top-down.
async fn lineage(db: &Database, taxonomy: &Taxonomy, term: &Term) -> Result<Vec<Term>, Error> {
    let all = Term::all(db, taxonomy).await?;
    let mut chain = vec![term.clone()];
    let mut parent = term.parent_id;
    while let Some(id) = parent {
        if chain.len() > 32 {
            break;
        }
        let Some(found) = all.iter().find(|t| t.term_id == id) else {
            break;
        };
        chain.push(found.clone());
        parent = found.parent_id;
    }
    chain.reverse();
    Ok(chain)
}

fn taxonomy_named(registry: Option<&Registry>, name: &str) -> Option<Taxonomy> {
    Taxonomy::builtin(name).or_else(|| {
        registry
            .and_then(|registry| registry.taxonomy(name))
            .map(|def| def.to_taxonomy())
    })
}

/// The taxonomy of the trail of a post of `post_type`.
fn trail_taxonomy(
    settings: &Settings,
    registry: Option<&Registry>,
    post_type: &str,
) -> Option<Taxonomy> {
    let chosen = settings.post_type(post_type).taxonomy;
    if !chosen.is_empty() {
        return taxonomy_named(registry, &chosen);
    }
    match post_type {
        "post" => Some(Taxonomy::CATEGORY),
        "page" | "attachment" => None,
        _ => {
            let mut defs: Vec<_> = registry?
                .all_taxonomies()
                .into_iter()
                .filter(|def| def.object_type.iter().any(|t| t == post_type))
                .collect();
            defs.sort_by(|a, b| (!a.hierarchical, &a.slug).cmp(&(!b.hierarchical, &b.slug)));
            defs.first().map(|def| def.to_taxonomy())
        }
    }
}

/// The post's own settings: its title for the trail (or its own title) and whether it has no
/// trail.
async fn post_settings(db: &Database, post: &Post) -> Result<(String, bool), Error> {
    let title = match readable(get_post_meta(db, post.id, POST_TITLE_META).await)? {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
        _ => post.title.clone(),
    };
    let hidden = readable(get_post_meta(db, post.id, POST_HIDDEN_META).await)?
        .is_some_and(|v| flag(Some(&v)));
    Ok((title, hidden))
}

/// The items between Home and the title of `post`.
async fn post_items(
    request: &Request<'_>,
    settings: &Settings,
    post: &Post,
) -> Result<Option<Vec<Item>>, Error> {
    let db = request.db;
    let mut items = Vec::new();
    if !settings.post_type(&post.post_type).enabled {
        return Ok(None);
    }
    let def = request
        .registry
        .and_then(|registry| registry.post_type(&post.post_type));
    let hierarchical = post.post_type == "page" || def.as_ref().is_some_and(|d| d.hierarchical);
    if hierarchical {
        let mut ancestors = Vec::new();
        let mut parent = post.parent_id;
        while let Some(id) = parent {
            if ancestors.len() > 32 {
                break;
            }
            let Some(found) = Post::query().find(db, id).await? else {
                break;
            };
            parent = found.parent_id;
            ancestors.push(found);
        }
        ancestors.reverse();
        let links = post_links(db, request.structure, &ancestors).await?;
        for (ancestor, link) in ancestors.iter().zip(links) {
            items.push((ancestor.title.clone(), format!("{}{link}", request.home)));
        }
        return Ok(Some(items));
    }
    if post.post_type != "post"
        && settings.post_type(&post.post_type).show_archive
        && let Some(link) = archive_link(request.structure, request.rules, &post.post_type)
    {
        let name = def
            .as_ref()
            .map(|d| d.labels.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| post.post_type.clone());
        items.push((name, format!("{}{link}", request.home)));
    }
    if let Some(taxonomy) = trail_taxonomy(settings, request.registry, &post.post_type)
        && settings.taxonomy_enabled(&taxonomy.name)
        && taxonomy.is_for(&post.post_type)
    {
        let terms = post.terms(db, &taxonomy).await?;
        // The deepest term the post has leads the trail.
        let mut best: Option<Vec<Term>> = None;
        for term in terms {
            if term_flag(db, term.term_id, HIDDEN_META).await? {
                continue;
            }
            let chain = lineage(db, &taxonomy, &term).await?;
            if best.as_ref().is_none_or(|b| chain.len() > b.len()) {
                best = Some(chain);
            }
        }
        if let Some(chain) = best {
            items.extend(term_items(request, &chain).await?);
        }
    }
    Ok(Some(items))
}

/// The trail of the request: empty for a page that has none, or when breadcrumbs are off.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn build(request: &Request<'_>) -> Result<Breadcrumbs, Error> {
    let settings = Settings::load(request.db).await?;
    let none = Breadcrumbs::default();
    if !settings.enabled {
        return Ok(none);
    }
    let db = request.db;
    // The items after Home, and the current page's name.
    let (items, current): (Vec<Item>, String) = match request.resolved {
        Resolved::FrontPage { .. } | Resolved::Redirect { .. } | Resolved::Feed { .. } => {
            return Ok(none);
        }
        Resolved::Home { page, .. } => (Vec::new(), page.title.clone()),
        Resolved::Search { terms, .. } => (
            Vec::new(),
            format!("Search results for \u{201c}{terms}\u{201d}"),
        ),
        Resolved::NotFound => (Vec::new(), "Page not found".to_owned()),
        Resolved::Single(post) | Resolved::Page(post) | Resolved::Attachment(post) => {
            let (title, hidden) = post_settings(db, post).await?;
            if hidden {
                return Ok(none);
            }
            let Some(items) = post_items(request, &settings, post).await? else {
                return Ok(none);
            };
            (items, title)
        }
        Resolved::Archive { archive, .. } => match archive {
            Archive::Category(term) | Archive::Tag(term) | Archive::Taxonomy { term, .. } => {
                if !settings.taxonomy_enabled(&term.taxonomy) {
                    return Ok(none);
                }
                let taxonomy = taxonomy_named(request.registry, &term.taxonomy)
                    .unwrap_or_else(|| Taxonomy::new(term.taxonomy.clone(), false, Vec::new()));
                let mut chain = lineage(db, &taxonomy, term).await?;
                chain.pop();
                let name = term_title(db, term).await?;
                (term_items(request, &chain).await?, name)
            }
            Archive::PostType(post_type) => {
                let name = request
                    .registry
                    .and_then(|registry| registry.post_type(post_type))
                    .map(|d| d.labels.name)
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| post_type.clone());
                (Vec::new(), name)
            }
            Archive::Date { year, month, day } => {
                let date =
                    chrono::NaiveDate::from_ymd_opt(*year, month.unwrap_or(1), day.unwrap_or(1));
                let name = match (date, month, day) {
                    (Some(date), Some(_), Some(_)) => date.format("%B %-d, %Y").to_string(),
                    (Some(date), Some(_), None) => date.format("%B %Y").to_string(),
                    _ => year.to_string(),
                };
                (Vec::new(), name)
            }
            Archive::Author(id) => {
                let name = crate::users::profile::display_names(db, &[*id])
                    .await?
                    .remove(id)
                    .unwrap_or_default();
                (Vec::new(), name)
            }
        },
    };
    let mut crumbs: Vec<Crumb> = Vec::new();
    if settings.show_home {
        crumbs.push(Crumb {
            name: settings.home_label.clone(),
            url: format!("{}/", request.home),
            current: false,
            position: 0,
        });
    }
    crumbs.extend(items.into_iter().map(|(name, url)| Crumb {
        name,
        url,
        current: false,
        position: 0,
    }));
    if settings.show_current {
        crumbs.push(Crumb {
            name: current,
            url: String::new(),
            current: true,
            position: 0,
        });
    }
    // Home alone is no trail.
    if crumbs.len() < 2 {
        return Ok(none);
    }
    for (index, crumb) in crumbs.iter_mut().enumerate() {
        crumb.position = index + 1;
    }
    Ok(Breadcrumbs {
        items: crumbs,
        label: LABEL.to_owned(),
        separator_css: format!("'{}'", settings.separator),
        separator: settings.separator,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_default_and_read() {
        let d = Settings::from_value(&Value::Null);
        assert!(d.enabled && d.show_home && d.show_current && !d.link_current);
        assert_eq!(d.home_label, "Home");
        let s = Settings::from_value(&json!({
            "disabled": false, "separator": "/ <b>x", "home_label": "Start",
            "hide_current": true, "link_current": "1",
            "post_types": [{"post_type": "book", "taxonomy": "genre", "hide_archive": true}],
            "taxonomies": [{"taxonomy": "post_tag", "disabled": true}],
        }));
        assert_eq!(s.separator, "/ b");
        assert_eq!(s.home_label, "Start");
        assert!(!s.show_current && s.link_current);
        let book = s.post_type("book");
        assert_eq!(
            (book.taxonomy.as_str(), book.show_archive, book.enabled),
            ("genre", false, true)
        );
        assert!(s.post_type("post").show_archive);
        assert!(!s.taxonomy_enabled("post_tag") && s.taxonomy_enabled("category"));
    }

    #[test]
    fn the_separator_cannot_break_css_or_markup() {
        assert_eq!(clean_separator(" \\'\"<>& "), "");
        assert_eq!(clean_separator("\u{bb}"), "\u{bb}");
        assert_eq!(clean_separator("abcdef"), "abc");
    }
}
