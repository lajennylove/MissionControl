//! The helpers every theme gets: `mc_head`, `mc_footer`, `mc_body_open`, `mc_body_class`,
//! `mc_post_class`, `mc_document_title`, `mc_the_title`, `mc_the_content` and `mc_the_excerpt`,
//! the equivalents of WordPress's `wp_head()`, `wp_footer()`, `wp_body_open()`, `body_class()`,
//! `post_class()`, `wp_get_document_title()`, `the_title()`, `the_content()` and
//! `the_excerpt()`.
//!
//! Each runs the hook of its name ([`names`](crate::hooks::names)) and returns the result. The
//! front end ([`Frontend`](super::Frontend)) calls them while it builds a page's template
//! context, and hands the results to the template as variables, because Propel has no function
//! calls (only `{{ asset('..') }}`), no loops over queries and no comparisons: the values are
//! prepared in Rust and passed in. A layout prints them like this:
//!
//! | Helper | Template variable | Printed as |
//! | --- | --- | --- |
//! | [`mc_head`] | `head` | `{!! $head !!}` in `<head>` |
//! | [`mc_body_open`] | `body_open` | `{!! $body_open !!}` right after `<body>` |
//! | [`mc_footer`] | `footer` | `{!! $footer !!}` before `</body>` |
//! | [`mc_body_class`] | `body_class` | `class="{{ $body_class }}"` |
//! | [`mc_post_class`] | `post.classes` | `{{ $post.classes }}` |
//! | [`mc_document_title`] | `document_title` | `<title>{{ $document_title }}</title>` |
//! | [`mc_the_title`], [`mc_the_content`], [`mc_the_excerpt`] | `post.title`, `post.content`, `post.excerpt` | `{{ $post.title }}`, `{!! $post.content !!}`, `{!! $post.excerpt !!}` |
//!
//! A theme must print `head` and `footer` (see [`crate::theme::check_contract`]): they are where
//! plugins, the SEO tags and the scripts a site adds appear, so a layout that leaves them out
//! loses all of it. `body_open` is recommended, as WordPress's `wp_body_open` is.
//!
//! The helpers take the registry by reference and are free functions, as Laravel's view
//! composers receive their data: a caller outside the front end (the REST API, a feed) uses the
//! same filters on the same values.

use std::sync::{Arc, Mutex};

use serde::Serialize;

use super::render::Conditionals;
use crate::hooks::names::{
    MC_BODY_CLASS, MC_BODY_OPEN, MC_DOCUMENT_TITLE, MC_DOCUMENT_TITLE_PARTS,
    MC_DOCUMENT_TITLE_SEPARATOR, MC_FOOTER, MC_GET_TITLE_RSS, MC_HEAD, MC_POST_CLASS,
    MC_PRE_DOCUMENT_TITLE, MC_THE_CONTENT, MC_THE_EXCERPT, MC_THE_TITLE, MC_TITLE_RSS,
};
use crate::hooks::payloads::Output;
use crate::hooks::{Hooks, THE_CONTENT};
use crate::seo::front::PageSchema;

/// The separator between the parts of the document title, as `document_title_separator`'s
/// default.
pub const DEFAULT_TITLE_SEPARATOR: &str = "–";

/// The headers of a visitor that the hooks may read: the referrer and the user agent (empty when
/// the request has none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Visitor {
    /// The `Referer` header.
    pub referrer: String,
    /// The `User-Agent` header.
    pub user_agent: String,
}

/// What a hook may ask about the page being built: the request, the site and the post of a
/// singular request.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PageInfo {
    /// The visitor's headers (see [`Visitor`]).
    pub visitor: Visitor,
    /// The request's path from the site's root, as asked.
    pub path: String,
    /// The query string, without `?`.
    pub query: String,
    /// The site's address without a trailing slash (`home`); empty when it is not an http(s)
    /// address.
    pub home: String,
    /// The site's title, as plain text.
    pub site_name: String,
    /// The site's tagline, as plain text.
    pub description: String,
    /// The site's language (`en-US`).
    pub language: String,
    /// False when the site discourages search engines (`blog_public`).
    pub public: bool,
    /// True when the site uses plain permalinks (`?p=1`): the feed links are `?feed=...` then.
    pub plain_permalinks: bool,
    /// The conditional tags (`is_*`).
    pub is: Conditionals,
    /// The post of a singular request (and the page a static front or posts page shows).
    pub post_id: Option<i64>,
    /// That post's type.
    pub post_type: Option<String>,
    /// That post's title.
    pub post_title: Option<String>,
    /// What the JSON-LD of the page is made from: its subject and the page's context. `None`
    /// for a page that has no schema. The SEO feature's `mc_head` callback reads it.
    #[serde(skip)]
    pub schema: Option<PageSchema>,
    /// The page's SEO values (title, description, canonical, robots, Open Graph, Twitter), made
    /// by [`seo::meta::build`](crate::seo::meta::build); the SEO callbacks of `mc_head`,
    /// `mc_robots` and `mc_document_title` read them. `None` for a page not built by a front end.
    #[serde(skip)]
    pub seo: Option<crate::seo::meta::PageSeo>,
    /// The tags of the theme's styles and scripts (and its global styles and fonts) for the
    /// page's `<head>`; the front end's own `mc_head` callback prints them at priority 8, and a
    /// callback of a plugin can read them. Empty for a page not built by a front end.
    #[serde(skip)]
    pub theme_head: Arc<str>,
}

/// What a printing hook (`mc_head`, `mc_footer`, `mc_body_open`) is fired with.
#[derive(Clone, Debug)]
pub struct HeadArgs {
    /// Where the callback prints.
    pub out: Output,
    /// The page being built.
    pub page: Arc<PageInfo>,
}

/// `document_title_parts`: the pieces of the `<title>`, before they are joined. A part that is
/// empty is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitleParts {
    /// The page's title (a post's title, `Page not found`, a term's name).
    pub title: String,
    /// `Page 2` from the second page of a list.
    pub page: String,
    /// The tagline: only on the front page.
    pub tagline: String,
    /// The site's title: on every page but the front page.
    pub site: String,
}

impl TitleParts {
    fn joined(&self, separator: &str) -> String {
        [&self.title, &self.page, &self.tagline, &self.site]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(&format!(" {separator} "))
    }
}

/// What `mc_template_redirect` is fired with: the request, and the way to send the visitor
/// elsewhere before the page is chosen.
///
/// WordPress's callback calls `wp_redirect()` and `exit`; a callback here calls
/// [`redirect`](Self::redirect) and returns. The first redirect wins, and a later callback
/// should check [`redirected`](Self::redirected) first, as it would not run after `exit`.
#[derive(Clone, Debug)]
pub struct TemplateRedirect {
    /// The request, resolved.
    pub page: Arc<PageInfo>,
    slot: Arc<Mutex<Option<(String, u16)>>>,
}

impl TemplateRedirect {
    pub(crate) fn new(page: Arc<PageInfo>) -> Self {
        Self {
            page,
            slot: Arc::default(),
        }
    }

    /// Sends the visitor to `location` with `status` (301, 302, 307 or 308; any other is 302).
    /// `location` is an `http` or `https` address or a path from the site's root (`/new/`);
    /// anything else (a `javascript:` address, a line break) is refused and logged.
    pub fn redirect(&self, location: impl Into<String>, status: u16) {
        let location = location.into();
        let status = match status {
            301 | 302 | 307 | 308 => status,
            _ => 302,
        };
        let lower = location.to_ascii_lowercase();
        let absolute = lower.starts_with("http://") || lower.starts_with("https://");
        let rooted = location.starts_with('/') && !location.starts_with("//");
        if !(absolute || rooted) || location.chars().any(|c| c.is_control() || c == ' ') {
            log::warn!("mc_template_redirect: the redirect to `{location}` was refused");
            return;
        }
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some((location, status));
        }
    }

    /// Answers the request with the theme's not-found page and `status` (410 Gone or 451
    /// Unavailable For Legal Reasons) instead of the page it asked for, as WordPress's
    /// `status_header()` and the 404 template do. Another status is refused and logged. The first
    /// redirect or error page wins.
    pub fn error_page(&self, status: u16) {
        if !matches!(status, 410 | 451) {
            log::warn!("mc_template_redirect: the error page with status {status} was refused");
            return;
        }
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some((String::new(), status));
        }
    }

    /// Whether a callback already redirected.
    pub fn redirected(&self) -> bool {
        self.slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn take(&self) -> Option<(String, u16)> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

async fn print(hooks: &Hooks, name: &str, page: &Arc<PageInfo>) -> String {
    let out = Output::new();
    hooks
        .mc_do_action(
            name,
            HeadArgs {
                out: out.clone(),
                page: Arc::clone(page),
            },
        )
        .await;
    out.contents()
}

/// `wp_head()`: runs `mc_head` and returns what its callbacks printed, in priority order.
pub async fn mc_head(hooks: &Hooks, page: &Arc<PageInfo>) -> String {
    print(hooks, MC_HEAD, page).await
}

/// `wp_footer()`: runs `mc_footer` and returns what it printed.
pub async fn mc_footer(hooks: &Hooks, page: &Arc<PageInfo>) -> String {
    print(hooks, MC_FOOTER, page).await
}

/// `wp_body_open()`: runs `mc_body_open` and returns what it printed.
pub async fn mc_body_open(hooks: &Hooks, page: &Arc<PageInfo>) -> String {
    print(hooks, MC_BODY_OPEN, page).await
}

/// `body_class()`: passes the classes through `mc_body_class`, drops empty and repeated ones
/// (`array_unique`), and joins them with spaces. The template escapes the result.
pub async fn mc_body_class(hooks: &Hooks, classes: Vec<String>, page: &PageInfo) -> String {
    let classes = hooks
        .mc_apply_filter(MC_BODY_CLASS, classes, page.clone())
        .await;
    join_classes(classes)
}

/// `post_class()`: passes the classes through `mc_post_class` with the post's id.
pub async fn mc_post_class(hooks: &Hooks, classes: Vec<String>, post_id: i64) -> String {
    let classes = hooks.mc_apply_filter(MC_POST_CLASS, classes, post_id).await;
    join_classes(classes)
}

fn join_classes(classes: Vec<String>) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for class in &classes {
        let class = class.trim();
        if !class.is_empty() && !seen.contains(&class) {
            seen.push(class);
        }
    }
    seen.join(" ")
}

/// `wp_get_document_title()`: `mc_pre_document_title` first (a non-empty value is the title),
/// then the separator (`mc_document_title_separator`), the parts (`mc_document_title_parts`),
/// their join, and `mc_document_title` on the result.
pub async fn mc_document_title(hooks: &Hooks, parts: TitleParts, page: &PageInfo) -> String {
    let pre = hooks
        .mc_apply_filter(MC_PRE_DOCUMENT_TITLE, String::new(), page.clone())
        .await;
    if !pre.is_empty() {
        return pre;
    }
    let separator = hooks
        .mc_apply_filter(
            MC_DOCUMENT_TITLE_SEPARATOR,
            DEFAULT_TITLE_SEPARATOR.to_owned(),
            page.clone(),
        )
        .await;
    let parts = hooks
        .mc_apply_filter(MC_DOCUMENT_TITLE_PARTS, parts, page.clone())
        .await;
    let title = parts.joined(&separator);
    hooks
        .mc_apply_filter(MC_DOCUMENT_TITLE, title, page.clone())
        .await
}

/// `get_wp_title_rss()`: the document title (`title`, from [`mc_document_title`]) through
/// `mc_get_title_rss`. WordPress passes the title and an unused deprecated argument; here the
/// second argument is the [`PageInfo`], as for the document title filters.
pub async fn mc_get_title_rss(hooks: &Hooks, title: String, page: &PageInfo) -> String {
    hooks
        .mc_apply_filter(MC_GET_TITLE_RSS, title, page.clone())
        .await
}

/// `wp_title_rss()`: the feed channel title (the result of [`mc_get_title_rss`]) through
/// `mc_title_rss`. It adds no separator: the separator is already in the document title.
pub async fn mc_title_rss(hooks: &Hooks, title: String, page: &PageInfo) -> String {
    hooks
        .mc_apply_filter(MC_TITLE_RSS, title, page.clone())
        .await
}

/// `the_title()`: a post's title through `mc_the_title`.
pub async fn mc_the_title(hooks: &Hooks, title: String, post_id: i64) -> String {
    hooks.mc_apply_filter(MC_THE_TITLE, title, post_id).await
}

/// `the_content()`: a post's body through the typed `the_content` filter (shortcodes and the
/// plugins' callbacks), then `mc_the_content`, so a callback on `mc_the_content` sees the
/// shortcodes already expanded.
pub async fn mc_the_content(hooks: &Hooks, content: String, post_id: i64) -> String {
    let content = hooks.apply_filters(THE_CONTENT, content);
    hooks
        .mc_apply_filter(MC_THE_CONTENT, content, post_id)
        .await
}

/// `the_excerpt()`: a post's excerpt through `mc_the_excerpt`.
pub async fn mc_the_excerpt(hooks: &Hooks, excerpt: String, post_id: i64) -> String {
    hooks
        .mc_apply_filter(MC_THE_EXCERPT, excerpt, post_id)
        .await
}
