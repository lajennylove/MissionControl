//! Rendering a request with the active theme, as WordPress's `template-loader` does after
//! `WP::main`: resolve the URL, run the main query, pick the template from the hierarchy, and
//! render it with the request's data.
//!
//! This is the part of the front end that does not depend on the web framework: the app hands
//! [`Frontend::respond`] the request's path and query string and sends back the [`Response`].
//!
//! Templates are rendered through the theme's confined loader ([`Theme::loader`]): `@extends` and
//! `@include` resolve only inside the theme and its parent. `{{ }}` escapes its output; a post's
//! content is passed through `the_content` and meant to be output raw (`{!! !!}`), as WordPress
//! echoes it. Sanitising content (WordPress's kses) belongs to the save path, so the HTML here
//! is what an author saved.
//!
//! # The active theme
//!
//! The active theme is the `stylesheet` option, as WordPress stores it. Its parent comes from
//! the theme's own `theme.toml` (`template = "parent"`), so the `template` option, which
//! WordPress keeps in step with that header, is not read (ruling R36).
//!
//! # The template context
//!
//! Every template gets the same variables (a value that does not apply is empty, `null` or
//! `false`, never missing):
//!
//! | Variable | What it holds | WordPress |
//! | --- | --- | --- |
//! | `site.name`, `site.description`, `site.url`, `site.language` | the site's title, tagline, address and language, as plain text: escape them (`{{ }}`), never output them raw. The title and tagline are stored escaped (`sanitize_option`'s `esc_html`) and decoded here, so `{{ }}` escapes them once, as WordPress's `bloginfo` does | `bloginfo` |
//! | `head` | what the `mc_head` action printed: the robots meta tag (`mc_robots`, priority 1), the global styles made from the theme's `theme.json` (the `--wp--preset--*` variables, the layout, the element and block styles and the `has-*` classes), its bundled fonts and the tags that load the theme's built CSS and JavaScript (priority 8), and whatever plugins and the SEO code added; output raw. A layout must print it | `wp_head` |
//! | `body_open` | what `mc_body_open` printed; output raw, right after `<body>` | `wp_body_open` |
//! | `footer` | what `mc_footer` printed; output raw, before `</body>`. A layout must print it | `wp_footer` |
//! | `document_title` | the `<title>` text, through `mc_pre_document_title`, `mc_document_title_separator`, `mc_document_title_parts` and `mc_document_title` | `wp_get_document_title` |
//! | `body_class` | the classes for `<body>`, through `mc_body_class` | `body_class` |
//! | `is.*` | the conditional tags: `front_page`, `home`, `singular`, `single`, `page`, `attachment`, `archive`, `category`, `tag`, `tax` (a custom taxonomy's term), `author`, `date`, `post_type_archive`, `search`, `not_found`, `paged` | `is_*` |
//! | `post` | the post of a singular request, or `null` | `$post` |
//! | `posts` | the loop's posts; the one post of a singular request | The Loop |
//! | `breadcrumbs.items`, `breadcrumbs.label`, `breadcrumbs.separator`, `breadcrumbs.separator_css` | the trail of the page: each item has `name`, `url` (empty when it is not a link), `current` and `position`; no items when the page has none. A theme prints it with `@include('partials.breadcrumbs')` (see [`crate::seo::breadcrumbs`]) | Yoast's and SEOPress's breadcrumbs |
//! | `archive.title`, `archive.description` | an archive's heading and its term's description; a custom taxonomy's term is headed with the taxonomy's singular label (`Genre: Fiction`) | `the_archive_title` |
//! | `search_query` | the search terms as typed | `get_search_query` |
//! | `pagination.*` | `current`, `total`, `has_pages`, and the `previous` (newer) and `next` (older) page links or `null` | `posts_nav_link` |
//! | `theme.slug`, `theme.name`, `theme.version` | the active theme | `wp_get_theme` |
//! | `theme.stylesheet_url`, `theme.template_url`, `theme.built` | the URL of the active theme's built files and of its parent's (the theme's own for a standalone theme), and whether the parent's (or the theme's own) build exists, so a template links a built image only when it is there | `get_stylesheet_directory_uri`, `get_template_directory_uri` |
//! | `menus.{location}` | each menu location the theme declares: its assigned [`NavMenu`] (`id`, `name`, `slug`, `items`), or `null` | `wp_nav_menu` |
//! | `sidebars.{id}` | each widget area the theme declares: `id`, `name`, `active` and its rendered `widgets` ([`SidebarView`]) | `dynamic_sidebar` |
//!
//! A post has `id`, `post_type`, `slug`, `title`, `url`, `content` (filtered by `the_content`;
//! output raw), `excerpt` (HTML-safe: an auto excerpt is tag-stripped, a manual one escaped; output raw), `date`, `datetime` (ISO 8601), `author`,
//! `classes` and `password_required`. The post of a singular request also has, as WordPress's
//! `post-featured-image`, `post-terms` and `post-navigation-link` blocks output them,
//! `featured_image` (`url`, `width`, `height`, `alt`, `srcset`, `sizes`, or `null`), `categories`
//! and `tags` (each term has `name`, `url`, which is empty when the taxonomy has no archive, and
//! `separator`, true when another term follows), `taxonomies` (one entry per other public taxonomy of
//! the post's type that has terms, by name: `name`, the singular `label` and `terms`), and, for a single post, `previous` (older) and
//! `next` (newer) posts of its type, each with `title` and `url`, or `null`. `author` is the
//! user's display name (`display_name`, the username when unset); `author_url` is the address of
//! their archive, empty when the user has no nicename. In a list these fields are
//! empty. A manual excerpt stays escaped although kses filters
//! excerpts on save ([`kses_post_fields`](crate::content::kses_post_fields)), because rows can
//! be written without kses, by an import or before it existed (Ruling R34).
//!
//! A menu item ([`NavMenuItem`]) has `id`, `title`, `url` (empty when there is no safe link),
//! `target`, `rel`, `attr_title`, `description`, `classes`, `current`, `aria_current` and
//! `children`; every value is text. A widget has `id`, `id_base`, `classes`, `title` (text) and
//! `content` (HTML with every value escaped; output raw). See [`crate::theme`]'s menus and widgets.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{FixedOffset, NaiveDateTime};
use orbit_orm::{Database, Error, Model, raw};
use propel_runtime::{AssetSource, Assets, RenderError, render_with_assets};
use serde::Serialize;

use super::feed;
use super::helpers::{
    HeadArgs, PageInfo, TemplateRedirect, TitleParts, Visitor, mc_body_class, mc_body_open,
    mc_document_title, mc_footer, mc_get_title_rss, mc_head, mc_post_class, mc_the_content,
    mc_the_excerpt, mc_the_title, mc_title_rss,
};
use super::post_fields::{self, FieldGroupView};
use super::route::{option, text};
use super::{
    Archive, ArchiveRules, MainQuery, Query, Resolved, author_link, canonical_slash, post_links,
    query_posts, resolve_with_archives, term_links_with,
};
use crate::content::{MetaError, PermalinkStructure, Post, Taxonomy, Term, get_post_meta};
use crate::hooks::names::{MC_HEAD, MC_ROBOTS, MC_TEMPLATE_REDIRECT};
use crate::hooks::{Hooks, Owner};
use crate::media::get_attachment;
use crate::rest::media::UPLOADS_PATH;
use crate::seo::front::PageSchema;
use crate::text::{escape_html, html_class, strip_all_tags};
#[cfg(doc)]
use crate::theme::NavMenuItem;
use crate::theme::safe_url;
use crate::theme::{
    NavMenu, PageRequest, SidebarView, Theme, ThemeError, ThemeLoader, font_faces,
    global_stylesheet, load_theme, templates_for, theme_json, theme_menus, theme_sidebars,
};
use crate::users::nicename::nicenames;
use crate::users::profile::display_names;

/// The front-end theme used when no theme is active or the active one cannot be loaded, as
/// WordPress's `WP_DEFAULT_THEME` (`twentytwentyfive` in WordPress 6.8): Twenty Twenty-Six, the
/// yearly default theme. The admin's themes (Ignite's and the WordPress admin theme) are not
/// front-end themes and are chosen elsewhere.
pub const DEFAULT_THEME: &str = "twentytwentysix";

/// The Vite entries the front end loads for the active theme (and its parent first), when the
/// theme's build has them: the family's `resources/css/app.css` and `resources/js/app.js`.
pub const THEME_ENTRIES: [&str; 2] = ["resources/css/app.css", "resources/js/app.js"];

/// How many words an excerpt made from the content keeps, as `excerpt_length`.
const EXCERPT_WORDS: usize = 55;

/// The site's language for `<html lang>`, until the `WPLANG` option is read.
const SITE_LANGUAGE: &str = "en-US";

/// What to send back for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// A rendered page: 200, or 404 for the not-found template.
    Page {
        /// The HTTP status.
        status: u16,
        /// The HTML.
        html: String,
    },
    /// A feed: the RSS 2.0, Atom, RDF or RSS 0.92 document, sent with its `Content-Type`
    /// ([`FeedFormat::content_type`](super::FeedFormat::content_type)).
    Feed {
        /// The XML.
        body: String,
        /// The `Content-Type`.
        content_type: &'static str,
    },
    /// An XML sitemap, the sitemap index or a sitemap stylesheet, sent with its `Content-Type`.
    Document {
        /// The `Content-Type`.
        content_type: &'static str,
        /// The XML.
        body: String,
    },
    /// A redirect, such as an old slug's 301.
    Redirect {
        /// The `Location`: the site address (the `home` option) and the path, or the path from
        /// the root when `home` is not set.
        location: String,
        /// The HTTP status.
        status: u16,
    },
}

/// Why a request could not be answered. The app answers with a 500 and logs it.
#[derive(Debug)]
pub enum FrontError {
    /// The database refused a query.
    Database(Error),
    /// The template could not be rendered: a syntax error, a refused `@include`, an undefined
    /// variable, or a render limit.
    Render(RenderError),
    /// No template of the hierarchy exists, not even `index` (it was removed after the theme was
    /// loaded).
    MissingTemplate {
        /// The active theme's slug.
        theme: String,
    },
}

impl fmt::Display for FrontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrontError::Database(e) => write!(f, "the database refused a query: {e}"),
            FrontError::Render(e) => write!(f, "the template could not be rendered: {e}"),
            FrontError::MissingTemplate { theme } => write!(
                f,
                "the theme `{theme}` has no template for this request, not even index.propel"
            ),
        }
    }
}

impl std::error::Error for FrontError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FrontError::Database(e) => Some(e),
            FrontError::Render(e) => Some(e),
            FrontError::MissingTemplate { .. } => None,
        }
    }
}

impl From<Error> for FrontError {
    fn from(e: Error) -> Self {
        FrontError::Database(e)
    }
}

impl From<RenderError> for FrontError {
    fn from(e: RenderError) -> Self {
        FrontError::Render(e)
    }
}

/// Loads the active theme from `themes_dir`: the theme named by the `stylesheet` option (the
/// child theme's slug, as WordPress stores it; its parent comes from its manifest, so the
/// `template` option is not read), or [`DEFAULT_THEME`] when the option is unset.
///
/// A `stylesheet` that is not a theme slug, or names a theme that cannot be loaded, is logged
/// and the default theme is loaded instead, as WordPress's `validate_current_theme` falls back
/// to `WP_DEFAULT_THEME` (the option is not rewritten here).
///
/// # Errors
///
/// Fails with the database's error, or the default theme's error when it cannot be loaded
/// either.
pub async fn load_active_theme(
    db: &Database,
    themes_dir: &Path,
) -> Result<Theme, ActiveThemeError> {
    let stylesheet = option(db, "stylesheet")
        .await
        .map_err(ActiveThemeError::Database)?
        .as_ref()
        .and_then(text)
        .filter(|slug| !slug.is_empty());
    if let Some(slug) = stylesheet.filter(|slug| slug != DEFAULT_THEME) {
        if is_theme_slug(&slug) {
            match load_theme(&themes_dir.join(&slug)) {
                Ok(theme) => return Ok(theme),
                Err(e) => log::error!(
                    "The active theme `{slug}` could not be loaded, so the `{DEFAULT_THEME}` \
                     theme is used: {e}"
                ),
            }
        } else {
            log::error!(
                "The `stylesheet` option is not a theme slug, so the `{DEFAULT_THEME}` theme is \
                 used."
            );
        }
    }
    load_theme(&themes_dir.join(DEFAULT_THEME)).map_err(ActiveThemeError::Theme)
}

/// Why [`load_active_theme`] failed.
#[derive(Debug)]
pub enum ActiveThemeError {
    /// The database refused a query.
    Database(Error),
    /// The default theme could not be loaded.
    Theme(ThemeError),
}

impl fmt::Display for ActiveThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActiveThemeError::Database(e) => write!(f, "the database refused a query: {e}"),
            ActiveThemeError::Theme(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ActiveThemeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ActiveThemeError::Database(e) => Some(e),
            ActiveThemeError::Theme(e) => Some(e),
        }
    }
}

/// True for a non-empty run of ASCII letters, digits, `-` and `_`, so a slug read from the
/// database names a folder directly inside the themes folder.
pub fn is_theme_slug(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The public site with one theme: answers front-end requests.
///
/// ```ignore
/// let theme = load_active_theme(&db, Path::new("themes")).await?;
/// let frontend = Frontend::new(db, hooks, theme);
/// match frontend.respond("/hello-world/", "").await? {
///     Response::Page { status, html } => { /* send it */ }
///     Response::Redirect { location, status } => { /* redirect */ }
/// }
/// ```
pub struct Frontend {
    db: Arc<Database>,
    /// The post types, which decide whether a type has an archive page (`has_archive`); `None`
    /// lets every type with posts list them at `?post_type=`.
    registry: Option<Arc<crate::types::Registry>>,
    hooks: Arc<Hooks>,
    theme: Theme,
    loader: ThemeLoader,
    assets: Assets,
    /// The global stylesheet made from the theme's `theme.json`, in its `<style>` element; empty
    /// for a theme without one.
    global_styles: String,
    /// The `theme.json` and the slug and folder of the theme that has it, for its fonts.
    theme_json: Option<(serde_json::Value, String, PathBuf)>,
    /// What [`head`](Self::head) makes, kept for the pages: the `mc_head` callback of the front
    /// end prints the page's copy ([`PageInfo::theme_head`]), so one set of hooks serves a
    /// front end for any theme (a preview, see [`for_preview`](Self::for_preview)).
    head_styles: Arc<str>,
}

/// The site's front end following the active theme. WordPress's `switch_theme` takes effect at
/// once, so a change of the `stylesheet` option shows on the next request: the front end is built
/// again for the theme the option names (as a theme preview builds one, see
/// [`Frontend::for_preview`]) and kept until the option changes.
pub struct LiveFrontend {
    startup: Arc<Frontend>,
    /// The stored `stylesheet` value the front end in use was built for, and that front end.
    current: std::sync::RwLock<(String, Arc<Frontend>)>,
}

impl LiveFrontend {
    /// The live front end that starts as `startup`, built for the theme it shows.
    pub fn new(startup: Arc<Frontend>) -> Self {
        let current = (startup.theme().slug().to_owned(), Arc::clone(&startup));
        Self {
            startup,
            current: std::sync::RwLock::new(current),
        }
    }

    /// The front end of the active theme. A database or theme error keeps the front end in use.
    pub async fn current(&self, db: &Database, themes_dir: &Path) -> Arc<Frontend> {
        let stored = match crate::admin::active_theme_slug(db).await {
            Ok(stored) => stored,
            Err(e) => {
                log::error!("The active theme could not be read: {e}");
                return self.in_use();
            }
        };
        if let Some(front) = self.built_for(&stored) {
            return front;
        }
        let theme = match load_active_theme(db, themes_dir).await {
            Ok(theme) => theme,
            Err(e) => {
                log::error!("The front end was not switched to the active theme: {e}");
                return self.in_use();
            }
        };
        let front = Arc::new(self.startup.for_preview(theme));
        let mut current = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *current = (stored, Arc::clone(&front));
        front
    }

    fn built_for(&self, stored: &str) -> Option<Arc<Frontend>> {
        let current = self
            .current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (current.0 == stored).then(|| Arc::clone(&current.1))
    }

    fn in_use(&self) -> Arc<Frontend> {
        let current = self
            .current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(&current.1)
    }
}

/// The `mc_head` callback of the front end itself: the robots meta tag at priority 1, as
/// `add_action( 'wp_head', 'wp_robots', 1 )` (`default-filters.php:358`).
const ROBOTS_PRIORITY: i32 = 1;
/// Styles and the tags of the theme's built files: `wp_print_styles` runs at 8
/// (`default-filters.php:360`).
const STYLES_PRIORITY: i32 = 8;

impl fmt::Debug for Frontend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frontend")
            .field("theme", &self.theme.slug())
            .finish_non_exhaustive()
    }
}

impl Frontend {
    /// The front end for `theme`, reading content from `db` and filtering it through `hooks`.
    ///
    /// The theme's loader is built once, so its parsed templates stay cached (Propel checks each
    /// file's modification time and length, so an edited template shows on the next request).
    /// Each theme's built assets are its `public/build` folder, served at
    /// [`asset_dirs`](Self::asset_dirs).
    pub fn new(db: Arc<Database>, hooks: Arc<Hooks>, theme: Theme) -> Self {
        let frontend = Self::build(db, hooks, theme, None);
        frontend.register_head();
        for violation in crate::theme::check_contract(&frontend.theme) {
            log::warn!("{violation}");
        }
        frontend
    }

    /// A front end that shows `theme` the way this one shows its own, for a preview: the same
    /// database, hooks, registry and plugins, so the site's content, SEO tags and plugins' output
    /// are the same; only the theme's templates, styles and scripts differ. It registers nothing
    /// on the hooks, so the site's own front end keeps printing its own theme's styles. Nothing
    /// is stored: the active theme is not touched.
    #[must_use]
    pub fn for_preview(&self, theme: Theme) -> Self {
        Self::build(
            Arc::clone(&self.db),
            Arc::clone(&self.hooks),
            theme,
            self.registry.clone(),
        )
    }

    fn build(
        db: Arc<Database>,
        hooks: Arc<Hooks>,
        theme: Theme,
        registry: Option<Arc<crate::types::Registry>>,
    ) -> Self {
        let mut assets = Assets::empty();
        for theme in themes_of(&theme) {
            assets = assets.namespace(
                theme.slug(),
                AssetSource::directory(theme.dir().join("public"))
                    .url_prefix(asset_prefix(theme.slug())),
            );
        }
        let json = theme_json(&theme)
            .map(|(json, owner)| (json, owner.slug().to_owned(), owner.dir().to_path_buf()));
        // WordPress prints it as `global-styles-inline-css` in `wp_head`.
        let global_styles = json.as_ref().map_or_else(String::new, |(json, _, _)| {
            format!(
                "<style id=\"global-styles-inline-css\">{}</style>\n",
                global_stylesheet(json)
            )
        });
        let mut frontend = Self {
            loader: theme.loader(),
            db,
            registry,
            hooks,
            theme,
            assets,
            global_styles,
            theme_json: json,
            head_styles: Arc::from(""),
        };
        frontend.head_styles = frontend.head().into();
        frontend
    }

    /// Registers the front end's own `mc_head` output, owned by [`Owner::Frontend`] so a front
    /// end built again replaces it. The callbacks hold the registry weakly: the registry holds
    /// them.
    fn register_head(&self) {
        self.hooks.remove_owner(&Owner::Frontend);
        let weak = Arc::downgrade(&self.hooks);
        self.hooks.mc_add_action_as(
            Owner::Frontend,
            MC_HEAD,
            move |args: Arc<HeadArgs>| {
                let weak = weak.clone();
                async move {
                    let Some(hooks) = weak.upgrade() else { return };
                    let page = &args.page;
                    let mut directives = robots_directives(page.public, page.is.search);
                    directives = hooks
                        .mc_apply_filter(MC_ROBOTS, directives, (**page).clone())
                        .await;
                    args.out.print(robots_tag(&directives));
                }
            },
            ROBOTS_PRIORITY,
        );
        self.hooks.mc_add_action_as(
            Owner::Frontend,
            MC_HEAD,
            move |args: Arc<HeadArgs>| async move { args.out.print(&*args.page.theme_head) },
            STYLES_PRIORITY,
        );
        crate::seo::front::register_head(&self.hooks, Arc::clone(&self.db), self.registry.clone());
        crate::seo::meta::register(&self.hooks);
        crate::seo::redirects::register(&self.hooks, Arc::clone(&self.db));
        crate::seo::feeds::register_head(&self.hooks, Arc::clone(&self.db));
        crate::seo::analytics::register_head(&self.hooks, Arc::clone(&self.db));
        crate::seo::not_found::register(&self.hooks, Arc::clone(&self.db));
    }

    /// This front end with the post types of `registry` deciding the archives: a type with
    /// `has_archive` off has no archive page (`?post_type=book` is a 404), and one with it on
    /// is listed at its archive path too. The registry is read on each request, so a type
    /// saved in the admin takes effect at once.
    #[must_use]
    pub fn with_registry(mut self, registry: Arc<crate::types::Registry>) -> Self {
        self.registry = Some(registry);
        // The SEO callback holds the registry: register it again.
        self.register_head();
        self
    }

    /// The active theme.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// The folders of built assets to serve, as (URL prefix, folder): each theme's
    /// `public/build`, at `/themes/{slug}/build`. A folder may not exist until the theme is built.
    pub fn asset_dirs(&self) -> Vec<(String, PathBuf)> {
        theme_asset_dirs(&self.theme)
    }

    /// Answers the request for `path` (from the site's root, still percent-encoded) and `query`
    /// (the query string, without `?`).
    ///
    /// # Errors
    ///
    /// Fails with the database's error, or the theme's render error.
    pub async fn respond(&self, path: &str, query: &str) -> Result<Response, FrontError> {
        self.respond_as(path, query, None, Visitor::default()).await
    }

    /// Answers a preview (`?p=ID&preview=true`): the post `post_id` in its theme template
    /// whatever its status, as WordPress shows a draft or pending post to a user who may edit
    /// it. The caller checks that the user may; nothing here does. A post that does not exist,
    /// or is in the trash, a revision or a menu item, is a 404.
    ///
    /// # Errors
    ///
    /// Fails with the database's error, or the theme's render error.
    pub async fn respond_preview(
        &self,
        path: &str,
        query: &str,
        post_id: i64,
    ) -> Result<Response, FrontError> {
        self.respond_as(path, query, Some(post_id), Visitor::default())
            .await
    }

    /// Answers a request as [`respond`](Self::respond), with the visitor's headers for the hooks
    /// (the 404 log keeps the referrer and the user agent).
    ///
    /// # Errors
    ///
    /// As [`respond`](Self::respond).
    pub async fn respond_visitor(
        &self,
        path: &str,
        query: &str,
        visitor: Visitor,
    ) -> Result<Response, FrontError> {
        self.respond_as(path, query, None, visitor).await
    }

    async fn respond_as(
        &self,
        path: &str,
        query: &str,
        preview: Option<i64>,
        visitor: Visitor,
    ) -> Result<Response, FrontError> {
        let db = &*self.db;
        let options = Options::load(db).await?;
        let rules = self
            .registry
            .as_ref()
            .map(|registry| {
                ArchiveRules::of(&registry.all_post_types())
                    .with_taxonomies(&registry.all_taxonomies())
            })
            .unwrap_or_default();
        // The sitemaps (`wp-sitemap.xml` and the sitemaps under it), before the path is resolved.
        let mut sitemap_missing = false;
        if preview.is_none() {
            let site = crate::seo::sitemaps::Site {
                db,
                registry: self.registry.as_deref(),
                home: &options.home,
                structure: &options.structure,
                offset: options.offset,
                name: &options.name,
                language: SITE_LANGUAGE,
                public: options.public,
            };
            match crate::seo::sitemaps::respond(&site, path, &Query::parse(query)).await? {
                crate::seo::sitemaps::Answer::Document(doc) => {
                    return Ok(Response::Document {
                        content_type: doc.content_type,
                        body: doc.body,
                    });
                }
                crate::seo::sitemaps::Answer::NotFound => sitemap_missing = true,
                crate::seo::sitemaps::Answer::Other => {}
            }
        }
        let resolved = match preview {
            _ if sitemap_missing => Resolved::NotFound,
            Some(id) => preview_resolved(db, id).await?,
            None => {
                resolve_with_archives(db, path, &Query::parse(query), &options.structure, &rules)
                    .await?
            }
        };
        let page = Arc::new(PageInfo {
            visitor,
            ..page_info(&options, &resolved, path, query)
        });
        // `template_redirect` (`template-loader.php:23`): before the template is chosen, and
        // before the built-in redirects, which WordPress runs on the same action (`redirect_canonical`,
        // priority 10) after callbacks at priority 1, such as the SEO redirects.
        let redirect = TemplateRedirect::new(Arc::clone(&page));
        self.hooks
            .mc_do_action(MC_TEMPLATE_REDIRECT, redirect.clone())
            .await;
        let mut error_status = None;
        if let Some((location, status)) = redirect.take() {
            if matches!(status, 410 | 451) {
                // An error page: the request is answered as not found, with this status.
                error_status = Some(status);
            } else {
                return Ok(Response::Redirect {
                    location: if location.starts_with('/') {
                        format!("{}{location}", options.home)
                    } else {
                        location
                    },
                    status,
                });
            }
        }
        let query_string = Query::parse(query);
        let resolved = match (preview, error_status) {
            // A 410 or 451 rule: the theme's not-found template, with the rule's status.
            (_, Some(_)) => Resolved::NotFound,
            (Some(_), None) => resolved,
            (None, None) => canonical_slash(&options.structure, path, &query_string, resolved),
        };
        if let Resolved::Redirect { location, status } = resolved {
            return Ok(Response::Redirect {
                location: format!("{}{location}", options.home),
                status,
            });
        }
        if let Resolved::Feed {
            comments,
            of,
            format,
        } = &resolved
        {
            return self
                .feed(&options, *comments, *format, of, &resolved, path, query)
                .await;
        }
        let main = query_posts(db, &resolved).await?;
        let page_template = match singular_post(&resolved) {
            Some(post) => page_template(db, post.id).await?,
            None => None,
        };
        let names = templates_for(&resolved, page_template.as_deref());
        let located =
            self.theme
                .locate_template(&names)
                .ok_or_else(|| FrontError::MissingTemplate {
                    theme: self.theme.slug().to_owned(),
                })?;
        let context = self
            .context(
                &options,
                &resolved,
                main,
                page_template.as_deref(),
                &Asked {
                    path,
                    query,
                    rules: &rules,
                },
                &page,
            )
            .await?;
        let html = render_with_assets(&self.loader, &self.assets, &located.view, &context)?;
        let status = match (error_status, &resolved) {
            (Some(status), _) => status,
            (None, Resolved::NotFound) => 404,
            (None, _) => 200,
        };
        Ok(Response::Page { status, html })
    }

    /// The RSS 2.0 feed of `of` (`feed-rss2.php`), or the comments feed (`feed-rss2-comments.php`),
    /// which has no items until Mission Control has comments.
    #[allow(clippy::too_many_arguments)]
    async fn feed(
        &self,
        options: &Options,
        comments: bool,
        format: feed::FeedFormat,
        of: &Resolved,
        resolved: &Resolved,
        path: &str,
        query: &str,
    ) -> Result<Response, FrontError> {
        let db = &*self.db;
        let main = query_posts(db, resolved).await?;
        let views = self.post_views(options, &main.posts).await?;
        // `rss_use_excerpt`: the feeds show the excerpt of each post, not its text.
        let excerpts = option(db, "rss_use_excerpt")
            .await?
            .is_some_and(|v| is_truthy(&v));
        // The text before and after each item (SEO > RSS feeds), in every format.
        let text = crate::seo::feeds::Settings::load(db).await?;
        let wrap = |body: &str| crate::seo::feeds::item_body(&text.before, body, &text.after);
        let mut items = Vec::new();
        for (post, view) in main.posts.iter().zip(&views) {
            let mut categories: Vec<String> = Vec::new();
            for taxonomy in [Taxonomy::CATEGORY, Taxonomy::POST_TAG] {
                if taxonomy.is_for(&post.post_type) {
                    for term in post.terms(db, &taxonomy).await? {
                        let name = crate::text::decode_entities(&term.name);
                        if !categories.contains(&name) {
                            categories.push(name);
                        }
                    }
                }
            }
            let when = post.published_at.unwrap_or(post.modified_at);
            items.push(feed::Item {
                title: strip_all_tags(&view.title),
                link: view.url.clone(),
                creator: view.author.clone(),
                pub_date: when.format("%a, %d %b %Y %H:%M:%S +0000").to_string(),
                categories,
                guid: format!("{}/?p={}", options.home, post.id),
                description: wrap(&view.excerpt),
                content: (!excerpts).then(|| {
                    if view.password_required {
                        wrap("")
                    } else {
                        wrap(&view.content)
                    }
                }),
                published: when.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                updated: post.modified_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            });
        }
        let archive = self.archive_view(of).await?;
        let named = match of {
            Resolved::Search { terms, .. } => Some(format!("Search Results for “{terms}”")),
            Resolved::Archive { .. } => Some(archive.name.clone()),
            Resolved::Home { page, .. } => Some(page.title.clone()),
            _ => None,
        };
        let post = singular_post(of).filter(|_| comments);
        // `get_wp_title_rss()` is `wp_get_document_title()`: the request's title, then the
        // site's name, through the same `mc_*document_title*` filters as the `<title>`.
        let site_title = match (comments, post, of) {
            (true, Some(_), _) | (true, None, Resolved::Search { .. }) => String::new(),
            _ => {
                let parts = TitleParts {
                    title: named.unwrap_or_default(),
                    site: options.name.clone(),
                    ..TitleParts::default()
                };
                let info = page_info(options, of, path, query);
                let title = mc_document_title(&self.hooks, parts, &info).await;
                mc_get_title_rss(&self.hooks, title, &info).await
            }
        };
        let title = match (comments, post, of) {
            (true, Some(post), _) => format!("Comments on: {}", strip_all_tags(&post.title)),
            (true, None, Resolved::Search { terms, .. }) => {
                format!("Comments for {} searching on {terms}", options.name)
            }
            (true, None, _) => format!("Comments for {site_title}"),
            // `wp_title_rss()`: the channel title of the main feed (the comments feeds print
            // "Comments for" and `get_wp_title_rss()` only).
            (false, ..) => {
                let info = page_info(options, of, path, query);
                mc_title_rss(&self.hooks, site_title, &info).await
            }
        };
        let link = match post {
            Some(post) => {
                let links = post_links(db, &options.structure, std::slice::from_ref(post)).await?;
                format!(
                    "{}{}",
                    options.home,
                    links.first().cloned().unwrap_or_default()
                )
            }
            None => options.home.clone(),
        };
        // `get_feed_build_date`: the newest change among the feed's posts, else of any post.
        let newest = match main.posts.iter().map(|post| post.modified_at).max() {
            Some(date) => Some(date),
            None => {
                let latest = query_posts(
                    db,
                    &Resolved::FrontPage {
                        page: None,
                        paged: 1,
                    },
                )
                .await?;
                latest.posts.first().map(|post| post.modified_at)
            }
        };
        let channel = feed::Channel {
            title,
            self_link: format!(
                "{}{path}{}",
                options.home,
                if query.is_empty() {
                    String::new()
                } else {
                    format!("?{query}")
                }
            ),
            link,
            description: options.description.clone(),
            build_date: newest
                .map(|date| date.format("%a, %d %b %Y %H:%M:%S +0000").to_string())
                .unwrap_or_default(),
            language: (!comments || format == feed::FeedFormat::Atom)
                .then(|| SITE_LANGUAGE.to_owned()),
            updated: newest
                .map(|date| date.format("%Y-%m-%dT%H:%M:%SZ").to_string())
                .unwrap_or_default(),
            atom_url: if options.structure.is_plain() {
                format!("{}/?feed=atom", options.home)
            } else {
                format!("{}/feed/atom/", options.home)
            },
        };
        let body = match format {
            feed::FeedFormat::Rss2 => feed::rss2(&channel, &items, comments),
            feed::FeedFormat::Atom => feed::atom(&channel, &items, comments),
            feed::FeedFormat::Rdf => feed::rdf(&channel, &items),
            feed::FeedFormat::Rss => feed::rss092(&channel, &items),
        };
        Ok(Response::Feed {
            body,
            content_type: format.content_type(),
        })
    }

    /// The template context for a request.
    async fn context(
        &self,
        options: &Options,
        resolved: &Resolved,
        main: MainQuery,
        page_template: Option<&str>,
        asked: &Asked<'_>,
        page: &Arc<PageInfo>,
    ) -> Result<Context, FrontError> {
        let Asked { path, query, rules } = *asked;
        let mut posts = self.post_views(options, &main.posts).await?;
        if let (Some(source), Some(view)) = (singular_post(resolved), posts.first_mut()) {
            self.singular_details(options, resolved, source, view, rules)
                .await?;
        }
        let post = singular_post(resolved).and_then(|_| posts.first().cloned());
        let is = page.is.clone();
        let archive = self.archive_view(resolved).await?;
        // The head, the footer and the opening of the body print through the `mc_*` actions:
        // `wp_robots` first (priority 1), then the styles (8), then what the features add, such
        // as the JSON-LD of the SEO feature (`seo::front::register_head`).
        let schema = self
            .page_schema(options, resolved, post.as_ref(), rules)
            .await?;
        let seo = self
            .page_seo(options, resolved, schema.as_ref(), &archive, page)
            .await?;
        let page = &Arc::new(PageInfo {
            schema,
            seo: Some(seo),
            theme_head: Arc::clone(&self.head_styles),
            ..(**page).clone()
        });
        let head = mc_head(&self.hooks, page).await;
        let footer = mc_footer(&self.hooks, page).await;
        let body_open = mc_body_open(&self.hooks, page).await;
        let breadcrumbs = crate::seo::breadcrumbs::build(&crate::seo::breadcrumbs::Request {
            db: &self.db,
            registry: self.registry.as_deref(),
            home: &options.home,
            structure: &options.structure,
            rules,
            resolved,
        })
        .await?;
        let search_query = match resolved {
            Resolved::Search { terms, .. } => terms.clone(),
            _ => String::new(),
        };
        let paged = paged_of(resolved);
        let pagination = if is.singular || is.not_found {
            Pagination::default()
        } else {
            let link =
                |page: u32| pagenum_link(&options.home, path, query, page, &options.structure);
            Pagination {
                current: paged,
                total: main.max_num_pages,
                has_pages: main.max_num_pages > 1,
                previous: (paged > 1).then(|| link(paged - 1)),
                next: (paged < main.max_num_pages).then(|| link(paged + 1)),
            }
        };
        let request = PageRequest {
            resolved,
            home: &options.home,
            path,
            query,
            structure: &options.structure,
            utc_offset: options.offset,
            search_query: &search_query,
        };
        let menus = theme_menus(&self.db, &self.theme, &request).await?;
        let sidebars = theme_sidebars(&self.db, &self.theme, &request)
            .await?
            .into_iter()
            .map(|sidebar| (sidebar.id.clone(), sidebar))
            .collect();
        let manifest = self.theme.manifest();
        let document_title =
            mc_document_title(&self.hooks, title_parts(options, resolved, &archive), page).await;
        let body_class = mc_body_class(
            &self.hooks,
            body_class(resolved, main.found_posts, page_template),
            page,
        )
        .await;
        Ok(Context {
            site: SiteView {
                name: options.name.clone(),
                description: options.description.clone(),
                url: if options.home.is_empty() {
                    "/".to_owned()
                } else {
                    format!("{}/", options.home)
                },
                language: SITE_LANGUAGE.to_owned(),
            },
            head,
            body_open,
            footer,
            document_title,
            body_class,
            is,
            post,
            posts,
            archive,
            breadcrumbs,
            search_query,
            pagination,
            theme: {
                let template = self.theme.parent().unwrap_or(&self.theme);
                ThemeView {
                    slug: self.theme.slug().to_owned(),
                    name: manifest.name.clone(),
                    version: manifest.version.clone().unwrap_or_default(),
                    stylesheet_url: asset_prefix(self.theme.slug()),
                    template_url: asset_prefix(template.slug()),
                    built: template.dir().join("public/build/manifest.json").is_file(),
                }
            },
            menus,
            sidebars,
        })
    }

    /// The tags that load each theme's built entries, the parent's first, as WordPress prints
    /// enqueued styles in `wp_head`. An entry the build does not have is left out, so a theme
    /// renders before `npm run build` has run.
    fn head(&self) -> String {
        let mut head = self.global_styles.clone();
        // The bundled fonts, once the build has copied them (`wp_print_font_faces`).
        if let Some((json, slug, dir)) = &self.theme_json {
            let build = dir.join("public").join("build");
            let faces = font_faces(json, |rel| {
                build
                    .join(rel)
                    .is_file()
                    .then(|| format!("{}/{rel}", asset_prefix(slug)))
            });
            if !faces.is_empty() {
                head.push_str(&format!(
                    "<style class=\"wp-fonts-local\">{faces}</style>\n"
                ));
            }
        }
        for theme in themes_of(&self.theme).into_iter().rev() {
            for entry in THEME_ENTRIES {
                if let Some(tags) = self.assets.tags(&[format!("{}::{entry}", theme.slug())]) {
                    head.push_str(&tags);
                }
            }
        }
        head
    }

    /// The posts as templates see them.
    async fn post_views(
        &self,
        options: &Options,
        posts: &[Post],
    ) -> Result<Vec<PostView>, FrontError> {
        if posts.is_empty() {
            return Ok(Vec::new());
        }
        let db = &*self.db;
        let links = post_links(db, &options.structure, posts).await?;
        let authors = author_names(db, posts).await?;
        let author_urls = author_urls(db, options, posts).await?;
        let mut views = Vec::with_capacity(posts.len());
        for (post, link) in posts.iter().zip(links) {
            {
                let password_required = post.password.as_deref().is_some_and(|p| !p.is_empty());
                let (title, content, excerpt) = if password_required {
                    (
                        format!("Protected: {}", post.title),
                        "<p class=\"post-password-required\">This content is password \
                         protected.</p>"
                            .to_owned(),
                        "There is no excerpt because this is a protected post.".to_owned(),
                    )
                } else {
                    let content = mc_the_content(&self.hooks, post.content.clone(), post.id).await;
                    let excerpt = if post.excerpt.trim().is_empty() {
                        trim_excerpt(&content)
                    } else {
                        // Ruling R34, kept now that kses runs on save
                        // (`content::kses_post_fields`): a row can be written without it (an
                        // import, a row saved before kses existed, code that skips the save
                        // helper), so a manual excerpt stays text, escaped here.
                        escape_html(&post.excerpt)
                    };
                    let excerpt = mc_the_excerpt(&self.hooks, excerpt, post.id).await;
                    let title = mc_the_title(&self.hooks, post.title.clone(), post.id).await;
                    (title, content, excerpt)
                };
                let date = local(
                    post.published_at.unwrap_or(post.modified_at),
                    options.offset,
                );
                let classes = mc_post_class(&self.hooks, post_class(post), post.id).await;
                views.push(PostView {
                    id: post.id,
                    post_type: post.post_type.clone(),
                    slug: post.slug.clone(),
                    title,
                    url: format!("{}{link}", options.home),
                    content,
                    excerpt,
                    date: date.format("%B %-d, %Y").to_string(),
                    datetime: date.to_rfc3339(),
                    author: authors.get(&post.author_id).cloned().unwrap_or_default(),
                    author_url: author_urls
                        .get(&post.author_id)
                        .cloned()
                        .unwrap_or_default(),
                    classes,
                    password_required,
                    featured_image: None,
                    categories: Vec::new(),
                    tags: Vec::new(),
                    taxonomies: Vec::new(),
                    field_groups: Vec::new(),
                    previous: None,
                    next: None,
                });
            }
        }
        Ok(views)
    }

    /// What a singular request shows beyond the post's own fields: the featured image, the
    /// categories and tags, and for a single post the posts before and after it.
    async fn singular_details(
        &self,
        options: &Options,
        resolved: &Resolved,
        source: &Post,
        view: &mut PostView,
        rules: &ArchiveRules,
    ) -> Result<(), FrontError> {
        let db = &*self.db;
        view.featured_image = featured_image(db, &options.home, source).await?;
        view.field_groups = match self.registry.as_deref() {
            Some(registry) => {
                post_fields::field_groups(db, registry, &source.post_type, source.id).await?
            }
            None => Vec::new(),
        };
        let mut terms: Vec<Term> = Vec::new();
        for taxonomy in [Taxonomy::CATEGORY, Taxonomy::POST_TAG] {
            if taxonomy.is_for(&source.post_type) {
                terms.extend(source.terms(db, &taxonomy).await?);
            }
        }
        // The other public taxonomies of the post's type (`post-terms` shows each one, with its
        // label), by name.
        let mut custom = self
            .registry
            .as_ref()
            .map(|registry| registry.all_taxonomies())
            .unwrap_or_default();
        custom.retain(|def| {
            def.public
                && def.slug != Taxonomy::CATEGORY.name
                && def.slug != Taxonomy::POST_TAG.name
                && def.object_type.contains(&source.post_type)
        });
        custom.sort_by(|a, b| a.slug.cmp(&b.slug));
        let mut custom_taxonomies = Vec::new();
        for def in &custom {
            let taxonomy = def.to_taxonomy();
            let found = source.terms(db, &taxonomy).await?;
            if !found.is_empty() {
                custom_taxonomies.push(def);
                terms.extend(found);
            }
        }
        let links = term_links_with(db, &options.structure, &terms, rules).await?;
        let mut categories = Vec::new();
        let mut tags = Vec::new();
        let mut others: HashMap<String, Vec<TermView>> = HashMap::new();
        for (term, link) in terms.iter().zip(links) {
            let entry = TermView {
                name: term.name.clone(),
                url: link
                    .map(|path| format!("{}{path}", options.home))
                    .unwrap_or_default(),
                separator: false,
            };
            if term.taxonomy == Taxonomy::CATEGORY.name {
                categories.push(entry);
            } else if term.taxonomy == Taxonomy::POST_TAG.name {
                tags.push(entry);
            } else {
                others.entry(term.taxonomy.clone()).or_default().push(entry);
            }
        }
        let mut taxonomies = Vec::new();
        for def in custom_taxonomies {
            let mut list = others.remove(&def.slug).unwrap_or_default();
            separate(&mut list);
            let label = if def.labels.singular_name.is_empty() {
                def.slug.clone()
            } else {
                def.labels.singular_name.clone()
            };
            taxonomies.push(TaxonomyTermsView {
                name: def.slug.clone(),
                label,
                terms: list,
            });
        }
        separate(&mut categories);
        separate(&mut tags);
        view.categories = categories;
        view.tags = tags;
        view.taxonomies = taxonomies;
        if matches!(resolved, Resolved::Single(_)) {
            let (previous, next) = adjacent_posts(db, source).await?;
            let found: Vec<Post> = previous.iter().chain(next.iter()).cloned().collect();
            let mut links = post_links(db, &options.structure, &found)
                .await?
                .into_iter();
            let mut view_of = |post: Option<Post>| {
                // `links` is read only for a post that is there: one link per post found.
                post.and_then(|post| {
                    links.next().map(|link| AdjacentView {
                        title: post.title,
                        url: format!("{}{link}", options.home),
                    })
                })
            };
            view.previous = view_of(previous);
            view.next = view_of(next);
        }
        Ok(())
    }

    /// What the JSON-LD of the page is made from (`mission_control_core::seo`): the subject
    /// (its post or term) and the context of the page. `None` for a page that has no schema,
    /// and for a protected post. The SEO feature's `mc_head` callback reads it from
    /// [`PageInfo::schema`].
    async fn page_schema(
        &self,
        options: &Options,
        resolved: &Resolved,
        post: Option<&PostView>,
        rules: &ArchiveRules,
    ) -> Result<Option<PageSchema>, FrontError> {
        use crate::seo::SchemaContext;
        use crate::seo::front::Subject;
        let mut ctx = SchemaContext {
            site_name: options.name.clone(),
            site_description: options.description.clone(),
            site_url: if options.home.is_empty() {
                "/".to_owned()
            } else {
                format!("{}/", options.home)
            },
            ..SchemaContext::default()
        };
        ctx.is_front_page = matches!(resolved, Resolved::FrontPage { .. });
        let subject = if let (Some(source), Some(view)) = (singular_post(resolved), post) {
            if view.password_required {
                return Ok(None);
            }
            let modified = local(source.modified_at, options.offset);
            ctx.url = view.url.clone();
            ctx.title = view.title.clone();
            ctx.description = crate::text::decode_entities(&view.excerpt);
            ctx.image = view
                .featured_image
                .as_ref()
                .map(|image| image.url.clone())
                .unwrap_or_default();
            ctx.published = view.datetime.clone();
            ctx.modified = modified.to_rfc3339();
            ctx.date = view.date.clone();
            ctx.modified_date = modified.format("%B %-d, %Y").to_string();
            ctx.author = view.author.clone();
            ctx.categories = view.categories.iter().map(|t| t.name.clone()).collect();
            ctx.tags = view.tags.iter().map(|t| t.name.clone()).collect();
            Subject::Post {
                id: source.id,
                post_type: source.post_type.clone(),
            }
        } else if let Resolved::Archive {
            archive: Archive::Category(term) | Archive::Tag(term) | Archive::Taxonomy { term, .. },
            ..
        } = resolved
        {
            let links = term_links_with(
                &self.db,
                &options.structure,
                std::slice::from_ref(term),
                rules,
            )
            .await?;
            if let Some(Some(link)) = links.into_iter().next() {
                ctx.url = format!("{}{link}", options.home);
            }
            ctx.title = term.name.clone();
            ctx.description = term.description.clone();
            ctx.is_term = true;
            Subject::Term {
                term_id: term.term_id,
                taxonomy: term.taxonomy.clone(),
            }
        } else if ctx.is_front_page {
            // The front page of the latest posts: the locations' schemas (Local SEO).
            ctx.url = ctx.site_url.clone();
            Subject::Other
        } else {
            return Ok(None);
        };
        Ok(Some(PageSchema { subject, ctx }))
    }

    /// The page's SEO values ([`crate::seo::meta`]): the post's or term's own fields, the site's
    /// defaults, and the page's address, title and excerpt for what they leave empty.
    async fn page_seo(
        &self,
        options: &Options,
        resolved: &Resolved,
        schema: Option<&PageSchema>,
        archive: &ArchiveView,
        page: &PageInfo,
    ) -> Result<crate::seo::meta::PageSeo, FrontError> {
        use crate::seo::SchemaContext;
        use crate::seo::front::Subject;
        use crate::seo::meta::{Kind, Request, build};
        let (subject, ctx, kind) = match schema {
            Some(schema) => {
                let kind = match schema.subject {
                    Subject::Post { .. } => Kind::Singular,
                    Subject::Term { .. } => Kind::Term,
                    Subject::Other => Kind::Front,
                };
                (schema.subject.clone(), schema.ctx.clone(), kind)
            }
            None => {
                let kind = match resolved {
                    Resolved::Search { .. } => Kind::Search,
                    Resolved::NotFound | Resolved::Redirect { .. } | Resolved::Feed { .. } => {
                        Kind::Bare
                    }
                    _ => Kind::Archive,
                };
                let path = format!("/{}", page.path.trim_start_matches('/'));
                let mut ctx = SchemaContext {
                    site_name: options.name.clone(),
                    site_description: options.description.clone(),
                    site_url: format!("{}/", options.home),
                    url: format!("{}{path}", options.home),
                    title: if archive.name.is_empty() {
                        options.name.clone()
                    } else {
                        archive.name.clone()
                    },
                    ..SchemaContext::default()
                };
                ctx.description = archive.description.clone();
                (Subject::Other, ctx, kind)
            }
        };
        let post_type = match &subject {
            Subject::Post { post_type, .. } => post_type.clone(),
            _ => String::new(),
        };
        Ok(build(
            &self.db,
            &Request {
                subject: &subject,
                kind,
                ctx: &ctx,
                home: &options.home,
                post_type: &post_type,
                paged: paged_of(resolved),
            },
        )
        .await?)
    }

    /// The heading and description of an archive, or empty ones.
    async fn archive_view(&self, resolved: &Resolved) -> Result<ArchiveView, FrontError> {
        let Resolved::Archive { archive, .. } = resolved else {
            return Ok(ArchiveView::default());
        };
        let (prefix, name, description) = match archive {
            Archive::Category(term) => ("Category", term.name.clone(), term.description.clone()),
            Archive::Tag(term) => ("Tag", term.name.clone(), term.description.clone()),
            Archive::Taxonomy { term, .. } => {
                // `get_the_archive_title`: the taxonomy's singular label, then the term.
                let label = self
                    .registry
                    .as_ref()
                    .and_then(|registry| registry.taxonomy(&term.taxonomy))
                    .map(|def| def.labels.singular_name)
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| term.taxonomy.clone());
                return Ok(ArchiveView {
                    title: format!("{label}: {}", term.name),
                    name: term.name.clone(),
                    description: term.description.clone(),
                });
            }
            Archive::Author(id) => {
                let names = author_names_by_id(&self.db, &[*id]).await?;
                (
                    "Author",
                    names.get(id).cloned().unwrap_or_default(),
                    String::new(),
                )
            }
            Archive::Date { year, month, day } => {
                let date =
                    chrono::NaiveDate::from_ymd_opt(*year, month.unwrap_or(1), day.unwrap_or(1));
                match (date, month, day) {
                    (Some(date), Some(_), Some(_)) => {
                        ("Day", date.format("%B %-d, %Y").to_string(), String::new())
                    }
                    (Some(date), Some(_), None) => {
                        ("Month", date.format("%B %Y").to_string(), String::new())
                    }
                    _ => ("Year", year.to_string(), String::new()),
                }
            }
            Archive::PostType(post_type) => {
                // `post_type_archive_title`: the type's plural label, `labels->name`.
                let label = self
                    .registry
                    .as_ref()
                    .and_then(|registry| registry.post_type(post_type))
                    .map(|def| def.labels.name)
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| post_type.clone());
                ("Archives", label, String::new())
            }
        };
        Ok(ArchiveView {
            title: format!("{prefix}: {name}"),
            name,
            description,
        })
    }
}

/// The featured image of `post` (`get_the_post_thumbnail`): the attachment `_thumbnail_id` names,
/// when it is an image, with its address, size, alt text and `srcset` made from the files under
/// the uploads' address. `None` when the post has no featured image or the attachment is gone.
pub(crate) async fn featured_image(
    db: &Database,
    home: &str,
    post: &Post,
) -> Result<Option<FeaturedImageView>, FrontError> {
    let id = match get_post_meta(db, post.id, "_thumbnail_id").await {
        Ok(Some(value)) => value
            .as_i64()
            .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok())),
        Ok(None) | Err(MetaError::InvalidJson(_)) => None,
        Err(MetaError::Database(e)) => return Err(e.into()),
    };
    let Some(id) = id.filter(|id| *id > 0) else {
        return Ok(None);
    };
    let attachment = match get_attachment(db, id).await {
        Ok(Some(attachment)) => attachment,
        Ok(None) => return Ok(None),
        Err(crate::media::AttachmentError::Database(e)) => return Err(e.into()),
        Err(e) => {
            log::warn!(
                "the featured image {id} of post {} is unreadable: {e}",
                post.id
            );
            return Ok(None);
        }
    };
    if attachment.file.is_empty() || !attachment.mime_type.starts_with("image/") {
        return Ok(None);
    }
    let base = format!("{home}{UPLOADS_PATH}");
    let url = format!("{base}/{}", attachment.file);
    let (mut width, mut height, mut srcset) = (None, None, String::new());
    if let Some(metadata) = &attachment.metadata {
        width = Some(metadata.width);
        height = Some(metadata.height);
        let folder = attachment
            .file
            .rsplit_once('/')
            .map_or(String::new(), |(folder, _)| format!("{folder}/"));
        let mut sources: Vec<(u32, String)> = metadata
            .sizes
            .values()
            .map(|size| (size.width, format!("{base}/{folder}{}", size.file)))
            .collect();
        sources.push((metadata.width, url.clone()));
        sources.sort_by_key(|(width, _)| *width);
        sources.dedup_by_key(|(width, _)| *width);
        if sources.len() > 1 {
            srcset = sources
                .iter()
                .map(|(width, source)| format!("{source} {width}w"))
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    Ok(Some(FeaturedImageView {
        sizes: width
            .map(|w| format!("(max-width: {w}px) 100vw, {w}px"))
            .unwrap_or_default(),
        url,
        width,
        height,
        alt: attachment.alt,
        srcset,
    }))
}

/// The published posts of `post`'s type just before and after it by date (`get_adjacent_post`
/// with no term restriction): the older one first, then the newer. Posts published in the same
/// second keep the order of their ids.
async fn adjacent_posts(
    db: &Database,
    post: &Post,
) -> Result<(Option<Post>, Option<Post>), FrontError> {
    let at = post.published_at.unwrap_or(post.modified_at);
    let find = |older: bool| async move {
        let (cmp, id_cmp, order) = if older {
            ("<", "<", "DESC")
        } else {
            (">", ">", "ASC")
        };
        let sql = format!(
            "SELECT id FROM posts WHERE status = ? AND post_type = ? AND id <> ? \
             AND (published_at {cmp} ? OR (published_at = ? AND id {id_cmp} ?)) \
             ORDER BY published_at {order}, id {order} LIMIT 1"
        );
        let found: Vec<(i64,)> = raw::fetch_all(
            db,
            &sql,
            &[
                crate::content::PostStatus::Publish.into(),
                post.post_type.as_str().into(),
                post.id.into(),
                at.into(),
                at.into(),
                post.id.into(),
            ],
        )
        .await?;
        match found.first() {
            Some((id,)) => Ok::<_, FrontError>(Post::query().find(db, *id).await?),
            None => Ok(None),
        }
    };
    Ok((find(true).await?, find(false).await?))
}

/// What a request asked for, besides what it resolved to: its path and query string, and the
/// rules the registry gives its archives.
#[derive(Clone, Copy)]
struct Asked<'a> {
    path: &'a str,
    query: &'a str,
    rules: &'a ArchiveRules,
}

/// The theme and its parent, the theme first.
fn themes_of(theme: &Theme) -> Vec<&Theme> {
    std::iter::once(theme).chain(theme.parent()).collect()
}

/// The folders of built assets of `theme` and its parent, as (URL prefix, folder): each theme's
/// `public/build`, at `/themes/{slug}/build`. A folder may not exist until the theme is built.
pub fn theme_asset_dirs(theme: &Theme) -> Vec<(String, PathBuf)> {
    themes_of(theme)
        .into_iter()
        .map(|theme| {
            (
                asset_prefix(theme.slug()),
                theme.dir().join("public").join("build"),
            )
        })
        .collect()
}

/// The URL prefix a theme's built assets are served under.
fn asset_prefix(slug: &str) -> String {
    format!("/themes/{slug}/build")
}

/// Each `url` and `link` string in `value` made safe (`safe_url`), so a template that prints it
/// with `{{ }}` never links to a `javascript:` or other unsafe address.
pub(super) fn safe_urls(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map.iter_mut() {
                match (key.as_str(), inner) {
                    ("url" | "link", serde_json::Value::String(text)) => {
                        *text = safe_url(text.as_str());
                    }
                    (_, inner) => safe_urls(inner),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                safe_urls(item);
            }
        }
        _ => {}
    }
}

/// The post of a singular request.
fn singular_post(resolved: &Resolved) -> Option<&Post> {
    match resolved {
        Resolved::Single(post) | Resolved::Page(post) | Resolved::Attachment(post) => Some(post),
        Resolved::FrontPage {
            page: Some(page), ..
        } => Some(page),
        _ => None,
    }
}

/// The page of a list request; 1 otherwise.
fn paged_of(resolved: &Resolved) -> u32 {
    match resolved {
        Resolved::FrontPage { paged, .. }
        | Resolved::Home { paged, .. }
        | Resolved::Archive { paged, .. }
        | Resolved::Search { paged, .. } => *paged,
        _ => 1,
    }
}

/// The post's `_wp_page_template` meta, when it is text.
async fn page_template(db: &Database, post_id: i64) -> Result<Option<String>, FrontError> {
    match get_post_meta(db, post_id, "_wp_page_template").await {
        Ok(value) => Ok(value.as_ref().and_then(text)),
        Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e.into()),
    }
}

/// The display names of the posts' authors, by user id ([`author_names_by_id`]).
async fn author_names(db: &Database, posts: &[Post]) -> Result<HashMap<i64, String>, FrontError> {
    let mut ids: Vec<i64> = posts.iter().map(|post| post.author_id).collect();
    ids.sort_unstable();
    ids.dedup();
    author_names_by_id(db, &ids).await
}

/// The author archive address of each post's author, by user id (`get_author_posts_url`), from the
/// user's stored nicename (`users::nicename`).
async fn author_urls(
    db: &Database,
    options: &Options,
    posts: &[Post],
) -> Result<HashMap<i64, String>, FrontError> {
    let names = nicenames(db).await?;
    let mut urls = HashMap::new();
    for post in posts {
        let id = post.author_id;
        if urls.contains_key(&id) {
            continue;
        }
        if let Some(path) = names
            .get(&id)
            .and_then(|nicename| author_link(&options.structure, id, nicename))
        {
            urls.insert(id, format!("{}{path}", options.home));
        }
    }
    Ok(urls)
}

/// The names of users `ids` as WordPress shows them publicly: each user's `display_name` ("Display
/// name publicly as" on the Users screen), or the username when none is set.
async fn author_names_by_id(
    db: &Database,
    ids: &[i64],
) -> Result<HashMap<i64, String>, FrontError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(display_names(db, ids).await?)
}

/// A UTC date in the site's time zone.
pub(crate) fn local(utc: NaiveDateTime, offset: FixedOffset) -> chrono::DateTime<FixedOffset> {
    utc.and_utc().with_timezone(&offset)
}

/// An excerpt made from filtered content, as `wp_trim_excerpt`: the tags stripped and the first
/// [`EXCERPT_WORDS`] words kept, with ` [&hellip;]` when words were cut. The text is HTML-safe
/// (a stray `<` is `&lt;`).
pub(crate) fn trim_excerpt(content: &str) -> String {
    let text = strip_all_tags(content);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() > EXCERPT_WORDS {
        format!("{} [&hellip;]", words[..EXCERPT_WORDS].join(" "))
    } else {
        words.join(" ")
    }
}

/// `post_class`: `post-{id}`, the type, `type-{type}`, `status-{status}` and `hentry`.
fn post_class(post: &Post) -> Vec<String> {
    let post_type = html_class(&post.post_type);
    let mut classes = vec![
        format!("post-{}", post.id),
        post_type.clone(),
        format!("type-{post_type}"),
        format!("status-{}", post.status.as_str()),
    ];
    if post.password.as_deref().is_some_and(|p| !p.is_empty()) {
        classes.push("post-password-required".to_owned());
    }
    classes.push("hentry".to_owned());
    classes
}

/// The `{type}-template...` classes of a singular post, as `get_body_class`: for a chosen
/// template (`templates/wide`), `{type}-template`, one class per path part, with its template
/// file extension (`.propel`, the one WordPress's `get_body_class` drops from a template) removed, and one for the whole name with
/// `.` as `-`; otherwise `{type}-template-default`. WordPress refuses no template name here.
fn template_classes(post_type: &str, page_template: Option<&str>) -> Vec<String> {
    let post_type = html_class(post_type);
    match page_template.filter(|t| !t.is_empty() && *t != "default") {
        Some(template) => {
            let mut classes = vec![format!("{post_type}-template")];
            for part in template.split('/') {
                let base = part.strip_suffix(".propel").unwrap_or(part);
                classes.push(format!(
                    "{post_type}-template-{}",
                    html_class(&base.replace(['.', '/'], "-"))
                ));
            }
            classes.push(format!(
                "{post_type}-template-{}",
                html_class(&template.replace('.', "-"))
            ));
            classes
        }
        None => vec![format!("{post_type}-template-default")],
    }
}

/// `get_body_class`'s classes for the request.
fn body_class(resolved: &Resolved, found_posts: i64, page_template: Option<&str>) -> Vec<String> {
    let mut classes: Vec<String> = Vec::new();
    let mut push = |class: String| classes.push(class);
    match resolved {
        Resolved::FrontPage { page, .. } => {
            push("home".to_owned());
            match page {
                Some(page) => {
                    template_classes("page", page_template)
                        .into_iter()
                        .for_each(&mut push);
                    push("page".to_owned());
                    push(format!("page-id-{}", page.id));
                }
                None => push("blog".to_owned()),
            }
        }
        Resolved::Home { .. } => push("blog".to_owned()),
        Resolved::Single(post) => {
            template_classes(&post.post_type, page_template)
                .into_iter()
                .for_each(&mut push);
            push("single".to_owned());
            push(format!("single-{}", html_class(&post.post_type)));
            push(format!("postid-{}", post.id));
        }
        Resolved::Page(post) => {
            template_classes("page", page_template)
                .into_iter()
                .for_each(&mut push);
            push("page".to_owned());
            push(format!("page-id-{}", post.id));
        }
        Resolved::Attachment(post) => {
            template_classes(&post.post_type, page_template)
                .into_iter()
                .for_each(&mut push);
            push("attachment".to_owned());
            push(format!("attachmentid-{}", post.id));
        }
        Resolved::Archive { archive, .. } => {
            push("archive".to_owned());
            match archive {
                Archive::Category(term) => {
                    push("category".to_owned());
                    push(format!("category-{}", html_class(&term.slug)));
                    push(format!("category-{}", term.term_id));
                }
                Archive::Tag(term) => {
                    push("tag".to_owned());
                    push(format!("tag-{}", html_class(&term.slug)));
                    push(format!("tag-{}", term.term_id));
                }
                Archive::Taxonomy { term, .. } => {
                    push(format!("tax-{}", html_class(&term.taxonomy)));
                    push(format!("term-{}", html_class(&term.slug)));
                    push(format!("term-{}", term.term_id));
                }
                Archive::Author(id) => {
                    push("author".to_owned());
                    push(format!("author-{id}"));
                }
                Archive::Date { .. } => push("date".to_owned()),
                Archive::PostType(post_type) => {
                    push("post-type-archive".to_owned());
                    push(format!("post-type-archive-{}", html_class(post_type)));
                }
            }
        }
        Resolved::Search { .. } => {
            push("search".to_owned());
            push(if found_posts > 0 {
                "search-results".to_owned()
            } else {
                "search-no-results".to_owned()
            });
        }
        Resolved::NotFound => push("error404".to_owned()),
        Resolved::Redirect { .. } | Resolved::Feed { .. } => {}
    }
    let paged = paged_of(resolved);
    if paged > 1 {
        classes.push("paged".to_owned());
        classes.push(format!("paged-{paged}"));
    }
    classes
}

/// The parts of `wp_get_document_title` (`general-template.php:1413`): the request's title, the
/// page number from page 2, and the site's name (or, on the front page, its tagline). The
/// helper [`mc_document_title`] filters and joins them.
fn title_parts(options: &Options, resolved: &Resolved, archive: &ArchiveView) -> TitleParts {
    let mut parts = TitleParts::default();
    let front_page = matches!(resolved, Resolved::FrontPage { .. });
    match resolved {
        Resolved::NotFound => parts.title = "Page not found".to_owned(),
        Resolved::Search { terms, .. } => {
            parts.title = format!("Search Results for “{terms}”");
        }
        Resolved::FrontPage { .. } => parts.title = options.name.clone(),
        Resolved::Home { page, .. } => parts.title = page.title.clone(),
        Resolved::Archive { .. } => parts.title = archive.name.clone(),
        Resolved::Single(post) | Resolved::Page(post) | Resolved::Attachment(post) => {
            parts.title = post.title.clone();
        }
        Resolved::Redirect { .. } | Resolved::Feed { .. } => {}
    }
    let paged = paged_of(resolved);
    if paged > 1 && !matches!(resolved, Resolved::NotFound) {
        parts.page = format!("Page {paged}");
    }
    if front_page {
        parts.tagline = options.description.clone();
    } else {
        parts.site = options.name.clone();
    }
    parts
}

/// What hooks may ask about the request.
fn page_info(options: &Options, resolved: &Resolved, path: &str, query: &str) -> PageInfo {
    let post = singular_post(resolved);
    PageInfo {
        visitor: Visitor::default(),
        path: path.to_owned(),
        query: query.to_owned(),
        home: options.home.clone(),
        site_name: options.name.clone(),
        description: options.description.clone(),
        language: SITE_LANGUAGE.to_owned(),
        public: options.public,
        plain_permalinks: options.structure.is_plain(),
        is: Conditionals::of(resolved),
        post_id: post.map(|p| p.id),
        post_type: post.map(|p| p.post_type.clone()),
        post_title: post.map(|p| p.title.clone()),
        schema: None,
        seo: None,
        theme_head: Arc::default(),
    }
}

/// `get_pagenum_link`: the link to page `page` of the list at `path`. A `page/N` at the end of
/// the path is replaced; with pretty permalinks the page is a path segment
/// (`/category/news/page/2/`), with plain ones the `paged` query variable. The query string is
/// kept, without its `paged`. The link always starts with one `/` after the site address, so a
/// path such as `//example.org` cannot make a link to another host.
fn pagenum_link(
    home: &str,
    path: &str,
    query: &str,
    page: u32,
    structure: &PermalinkStructure,
) -> String {
    let trimmed = path.trim_matches('/');
    let base = match trimmed.rsplit_once("page/") {
        Some((before, number))
            if (before.is_empty() || before.ends_with('/'))
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            before.trim_end_matches('/')
        }
        _ => trimmed,
    };
    let base = base.trim_start_matches('/');
    let mut pairs: Vec<String> = query
        .trim_start_matches('?')
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| pair.split_once('=').map_or(*pair, |(key, _)| key) != "paged")
        .map(str::to_owned)
        .collect();
    let mut link = format!("{home}/{base}");
    if structure.is_plain() {
        if page > 1 {
            pairs.push(format!("paged={page}"));
        }
    } else if page > 1 {
        if !base.is_empty() {
            link.push('/');
        }
        link.push_str(&format!("page/{page}"));
        if structure.uses_trailing_slash() {
            link.push('/');
        }
    } else if !base.is_empty() && structure.uses_trailing_slash() {
        link.push('/');
    }
    if !pairs.is_empty() {
        link.push('?');
        link.push_str(&pairs.join("&"));
    }
    link
}

/// The `home` option as a link prefix: an `http` or `https` address without its trailing
/// slash, as `esc_url` keeps it. Anything else (a `javascript:` URL, a relative path) is logged
/// and ignored, so links and redirects start from the root instead. Control characters, quotes,
/// angle brackets, spaces and backslashes make an address unusable, as they could break out of a
/// header or an attribute. Shared by the front end and the REST API.
pub fn site_address(home: &str) -> String {
    let home = home.trim().trim_end_matches('/');
    let lower = home.to_ascii_lowercase();
    let is_web = ["http://", "https://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len());
    if home.is_empty()
        || (is_web
            && !home
                .chars()
                .any(|c| c.is_control() || "\"<>\\ ".contains(c)))
    {
        home.to_owned()
    } else {
        log::warn!("The home option is not an http or https address; links start from the root.");
        String::new()
    }
}

/// What a preview of post `id` shows: the post as a single, or a page, whatever its status; a
/// 404 for a post that is not there, is trashed, or is not content (a revision, an attachment, a
/// menu item).
async fn preview_resolved(db: &Database, id: i64) -> Result<Resolved, FrontError> {
    let post = <Post as orbit_orm::Model>::query().find(db, id).await?;
    Ok(match post {
        Some(post)
            if post.status != crate::content::PostStatus::Trash
                && !matches!(
                    post.post_type.as_str(),
                    "revision" | "attachment" | "nav_menu_item"
                )
                && !super::NON_PUBLIC_TYPES.contains(&post.post_type.as_str()) =>
        {
            if post.post_type == "page" {
                Resolved::Page(post)
            } else {
                Resolved::Single(post)
            }
        }
        _ => Resolved::NotFound,
    })
}

/// The options a page reads, once per request.
pub(crate) struct Options {
    /// `permalink_structure`; plain when unset or not valid.
    pub(crate) structure: PermalinkStructure,
    /// `home`, without a trailing slash; empty when unset, for links from the root.
    pub(crate) home: String,
    /// `blogname`.
    pub(crate) name: String,
    /// `blogdescription`.
    pub(crate) description: String,
    /// `gmt_offset`, for dates.
    pub(crate) offset: FixedOffset,
    /// `blog_public`: whether search engines may index the site (Settings > Reading's
    /// "Discourage search engines" stores 0).
    pub(crate) public: bool,
}

impl Options {
    pub(crate) async fn load(db: &Database) -> Result<Self, FrontError> {
        let text_option = async |name| -> Result<String, FrontError> {
            Ok(option(db, name)
                .await?
                .as_ref()
                .and_then(text)
                .unwrap_or_default())
        };
        let structure_text = text_option("permalink_structure").await?;
        let structure = structure_text.parse().unwrap_or_else(|e| {
            log::warn!("The permalink_structure option is not valid ({e}); plain links are used.");
            PermalinkStructure::plain()
        });
        // The time zone's current offset, read now (Task A10).
        let offset = crate::content::gmt_offset(db)
            .await
            .map_err(FrontError::Database)?;
        Ok(Self {
            structure,
            home: site_address(&text_option("home").await?),
            // Stored through `esc_html`: decoded, so the template escapes them once.
            name: crate::text::decode_entities(&text_option("blogname").await?),
            description: crate::text::decode_entities(&text_option("blogdescription").await?),
            offset,
            public: option(db, "blog_public")
                .await?
                .as_ref()
                .is_none_or(is_truthy),
        })
    }
}

/// Whether an option's value is true as PHP reads it: not `0`, `"0"`, `""`, `false` or `null`.
fn is_truthy(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !(s.is_empty() || s == "0"),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The robots meta tag of a front-end page, as WordPress's `wp_robots` prints it with its
/// default `wp_robots` filters, in their order:
///
/// - `wp_robots_noindex`: when the site is not `public` (`blog_public` off), `noindex, nofollow`;
/// - `wp_robots_noindex_search`: a search results page is `noindex`, with `follow` on a public
///   site and `nofollow` otherwise;
/// - `wp_robots_max_image_preview_large`: a public site allows `max-image-preview:large`.
///
/// A missing `blog_public` option reads as public, the value WordPress's install and Mission
/// Control's set. Embeds and comment replies, WordPress's other cases, do not exist here.
#[cfg(test)]
fn robots_meta(public: bool, search: bool) -> String {
    robots_tag(&robots_directives(public, search))
}

/// The directives `wp_robots` starts from, before `mc_robots` filters them.
fn robots_directives(public: bool, search: bool) -> Vec<String> {
    // Insertion order, as PHP's array keeps it; a directive set again keeps its place.
    let mut directives: Vec<String> = Vec::new();
    let mut set = |directive: &str| {
        if !directives.iter().any(|d| d == directive) {
            directives.push(directive.to_owned());
        }
    };
    if !public || search {
        set("noindex");
        set(if public { "follow" } else { "nofollow" });
    }
    if public {
        set("max-image-preview:large");
    }
    directives
}

/// The robots meta tag for `directives`; nothing when there are none (`wp_robots_render`).
fn robots_tag(directives: &[String]) -> String {
    let directives: Vec<&str> = directives
        .iter()
        .map(|d| d.trim())
        .filter(|d| !d.is_empty())
        .collect();
    if directives.is_empty() {
        return String::new();
    }
    format!(
        "<meta name='robots' content='{}' />\n",
        escape_html(&directives.join(", "))
    )
}

/// The data every template gets. See the module documentation.
#[derive(Debug, Serialize)]
struct Context {
    site: SiteView,
    head: String,
    body_open: String,
    footer: String,
    document_title: String,
    body_class: String,
    is: Conditionals,
    post: Option<PostView>,
    posts: Vec<PostView>,
    archive: ArchiveView,
    /// The trail of breadcrumbs (`mission_control_core::seo::breadcrumbs`); no items when the
    /// page has none.
    breadcrumbs: crate::seo::breadcrumbs::Breadcrumbs,
    search_query: String,
    pagination: Pagination,
    theme: ThemeView,
    menus: BTreeMap<String, Option<NavMenu>>,
    sidebars: BTreeMap<String, SidebarView>,
}

#[derive(Debug, Serialize)]
struct SiteView {
    name: String,
    description: String,
    url: String,
    language: String,
}

#[derive(Debug, Serialize)]
struct ThemeView {
    slug: String,
    name: String,
    version: String,
    stylesheet_url: String,
    template_url: String,
    built: bool,
}

/// A post as templates see it.
#[derive(Debug, Clone, Serialize)]
struct PostView {
    id: i64,
    post_type: String,
    slug: String,
    title: String,
    url: String,
    content: String,
    excerpt: String,
    date: String,
    datetime: String,
    author: String,
    /// The author archive's address, or empty when the user has no nicename.
    author_url: String,
    classes: String,
    password_required: bool,
    /// The featured image (`_thumbnail_id`) of a singular request, or `null`.
    featured_image: Option<FeaturedImageView>,
    /// A singular request's categories, ordered by name; empty in a list.
    categories: Vec<TermView>,
    /// A singular request's tags, ordered by name; empty in a list.
    tags: Vec<TermView>,
    /// A singular request's terms in the other public taxonomies of its type, one entry per
    /// taxonomy that has terms, by name; empty in a list.
    taxonomies: Vec<TaxonomyTermsView>,
    /// The previous (older) post of a single post, or `null`.
    previous: Option<AdjacentView>,
    /// The next (newer) post of a single post, or `null`.
    next: Option<AdjacentView>,
    /// The fields a singular request's post shows, by group (`post.field_groups`): the groups on its
    /// type, with each field that has a value, as escaped HTML; empty in a list.
    field_groups: Vec<FieldGroupView>,
}

/// A featured image as `get_the_post_thumbnail` outputs it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FeaturedImageView {
    /// The file's address.
    pub(crate) url: String,
    width: Option<u32>,
    height: Option<u32>,
    /// The alt text (`_wp_attachment_image_alt`).
    alt: String,
    /// `srcset` from the file and its sub-sizes, or empty.
    srcset: String,
    /// `sizes` for the image, or empty without a width.
    sizes: String,
}

/// A term of a post, linked.
#[derive(Debug, Clone, Serialize)]
struct TermView {
    name: String,
    /// The archive's address; empty when the taxonomy has no archive.
    url: String,
    /// Whether another term follows, so the template writes a separator after this one.
    separator: bool,
}

/// A post's terms in one custom taxonomy, as the `post-terms` block shows them.
#[derive(Debug, Clone, Serialize)]
struct TaxonomyTermsView {
    /// The taxonomy's name, such as `genre`.
    name: String,
    /// Its singular label, such as `Genre`.
    label: String,
    terms: Vec<TermView>,
}

/// Sets `separator` on every term but the last.
fn separate(list: &mut [TermView]) {
    let last = list.len().saturating_sub(1);
    for (at, entry) in list.iter_mut().enumerate() {
        entry.separator = at < last;
    }
}

/// The post before or after a single post.
#[derive(Debug, Clone, Serialize)]
struct AdjacentView {
    title: String,
    url: String,
}

#[derive(Debug, Default, Serialize)]
struct ArchiveView {
    /// `the_archive_title`, such as `Category: News`.
    title: String,
    /// The archive's name without the prefix, such as `News`.
    name: String,
    description: String,
}

#[derive(Debug, Default, Serialize)]
struct Pagination {
    current: u32,
    total: u32,
    has_pages: bool,
    previous: Option<String>,
    next: Option<String>,
}

/// WordPress's conditional tags for the request.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Conditionals {
    /// `is_front_page()`.
    pub front_page: bool,
    /// `is_home()`.
    pub home: bool,
    /// `is_singular()`.
    pub singular: bool,
    /// `is_single()`.
    pub single: bool,
    /// `is_page()`.
    pub page: bool,
    /// `is_attachment()`.
    pub attachment: bool,
    /// `is_archive()`.
    pub archive: bool,
    /// `is_category()`.
    pub category: bool,
    /// `is_tag()`.
    pub tag: bool,
    /// `is_tax()`.
    pub tax: bool,
    /// `is_author()`.
    pub author: bool,
    /// `is_date()`.
    pub date: bool,
    /// `is_post_type_archive()`.
    pub post_type_archive: bool,
    /// `is_search()`.
    pub search: bool,
    /// `is_not_found()`.
    pub not_found: bool,
    /// `is_paged()`.
    pub paged: bool,
}

impl Conditionals {
    fn of(resolved: &Resolved) -> Self {
        let mut is = Conditionals {
            paged: paged_of(resolved) > 1,
            ..Conditionals::default()
        };
        match resolved {
            Resolved::FrontPage { page, .. } => {
                is.front_page = true;
                match page {
                    Some(_) => {
                        is.singular = true;
                        is.page = true;
                    }
                    None => is.home = true,
                }
            }
            Resolved::Home { .. } => is.home = true,
            Resolved::Single(_) => {
                is.singular = true;
                is.single = true;
            }
            Resolved::Page(_) => {
                is.singular = true;
                is.page = true;
            }
            Resolved::Attachment(_) => {
                is.singular = true;
                is.single = true;
                is.attachment = true;
            }
            Resolved::Archive { archive, .. } => {
                is.archive = true;
                match archive {
                    Archive::Category(_) => is.category = true,
                    Archive::Tag(_) => is.tag = true,
                    Archive::Taxonomy { .. } => is.tax = true,
                    Archive::Author(_) => is.author = true,
                    Archive::Date { .. } => is.date = true,
                    Archive::PostType(_) => is.post_type_archive = true,
                }
            }
            Resolved::Search { .. } => is.search = true,
            Resolved::NotFound => is.not_found = true,
            Resolved::Redirect { .. } | Resolved::Feed { .. } => {}
        }
        is
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pretty() -> PermalinkStructure {
        PermalinkStructure::post_name()
    }

    #[test]
    fn pagenum_links_replace_the_page_segment() {
        let s = pretty();
        assert_eq!(pagenum_link("", "/", "", 2, &s), "/page/2/");
        assert_eq!(pagenum_link("", "/page/2/", "", 1, &s), "/");
        assert_eq!(pagenum_link("", "/page/2/", "", 3, &s), "/page/3/");
        assert_eq!(
            pagenum_link("", "/category/news/page/3/", "", 2, &s),
            "/category/news/page/2/"
        );
        assert_eq!(
            pagenum_link("", "/category/news/", "", 1, &s),
            "/category/news/"
        );
        assert_eq!(
            pagenum_link("https://example.com", "/", "s=rocket&paged=2", 3, &s),
            "https://example.com/page/3/?s=rocket"
        );
        // A slug that ends in `page` is not a page segment.
        assert_eq!(
            pagenum_link("", "/frontpage/", "", 2, &s),
            "/frontpage/page/2/"
        );
    }

    #[test]
    fn pagenum_links_use_paged_with_plain_permalinks() {
        let s = PermalinkStructure::plain();
        assert_eq!(pagenum_link("", "/", "cat=3", 2, &s), "/?cat=3&paged=2");
        assert_eq!(pagenum_link("", "/", "cat=3&paged=2", 1, &s), "/?cat=3");
    }

    #[test]
    fn pagenum_links_never_start_with_two_slashes() {
        let s = pretty();
        assert_eq!(
            pagenum_link("", "//evil.example/", "", 2, &s),
            "/evil.example/page/2/"
        );
    }

    #[test]
    fn template_classes_follow_get_body_class() {
        assert_eq!(template_classes("page", None), ["page-template-default"]);
        assert_eq!(
            template_classes("page", Some("default")),
            ["page-template-default"]
        );
        assert_eq!(
            template_classes("page", Some("templates/full-width.propel")),
            [
                "page-template",
                "page-template-templates",
                "page-template-full-width",
                "page-template-templatesfull-width-propel",
            ]
        );
        assert_eq!(html_class("caf%c3%a9-x y"), "caf-xy");
    }

    #[test]
    fn site_addresses_are_web_urls_only() {
        assert_eq!(site_address("https://example.com/"), "https://example.com");
        assert_eq!(site_address("javascript:alert(1)"), "");
        assert_eq!(site_address("JavaScript:alert(1)"), "");
        assert_eq!(site_address("//evil.example"), "");
        assert_eq!(site_address(""), "");
        assert_eq!(site_address("https://a.test/\u{1}x"), "");
        assert_eq!(site_address("https://a.test/\r\nSet-Cookie: x"), "");
        assert_eq!(site_address("https://a.test/a\"b"), "");
        assert_eq!(site_address("https://a.test/a>b"), "");
        assert_eq!(site_address("https://a.test/a b"), "");
    }

    #[test]
    fn manual_excerpts_are_escaped() {
        assert_eq!(
            escape_html("<b>\"a\" & 'b'</b>"),
            "&lt;b&gt;&quot;a&quot; &amp; &#039;b&#039;&lt;/b&gt;"
        );
    }

    #[test]
    fn excerpts_strip_tags_and_keep_55_words() {
        assert_eq!(trim_excerpt("<p>Hello <b>world</b></p>"), "Hello world");
        let long = "word ".repeat(60);
        let excerpt = trim_excerpt(&long);
        assert!(excerpt.ends_with(" [&hellip;]"));
        assert_eq!(excerpt.split_whitespace().count(), 56);
    }

    #[test]
    fn the_robots_meta_follows_blog_public_and_search() {
        assert_eq!(
            robots_meta(true, false),
            "<meta name='robots' content='max-image-preview:large' />\n"
        );
        assert_eq!(
            robots_meta(true, true),
            "<meta name='robots' content='noindex, follow, max-image-preview:large' />\n"
        );
        assert_eq!(
            robots_meta(false, false),
            "<meta name='robots' content='noindex, nofollow' />\n"
        );
        assert_eq!(
            robots_meta(false, true),
            "<meta name='robots' content='noindex, nofollow' />\n"
        );
    }

    #[test]
    fn options_are_true_as_php_reads_them() {
        for falsy in [json!(0), json!("0"), json!(""), json!(false), json!(null)] {
            assert!(!is_truthy(&falsy), "{falsy}");
        }
        for truthy in [json!(1), json!("1"), json!(true), json!("yes")] {
            assert!(is_truthy(&truthy), "{truthy}");
        }
    }
}

#[cfg(test)]
mod field_url_tests {
    use super::safe_urls;
    use serde_json::json;

    /// Q9: a URL in a field value is made safe before a template prints it with `{{ }}`, which
    /// escapes the characters of HTML but not the scheme of a link.
    #[test]
    fn a_field_url_with_an_unsafe_scheme_is_emptied_and_the_rest_is_kept() {
        let mut value = json!({
            "title": "Read",
            "url": "javascript:alert(1)",
            "target": "_blank",
            "cover": {"url": "https://example.com/a.jpg", "alt": "a"},
            "rows": [{"link": " java\tscript:x"}, {"link": "/relative"}],
        });
        safe_urls(&mut value);
        assert_eq!(value["url"], json!(""));
        assert_eq!(value["title"], json!("Read"));
        assert_eq!(value["target"], json!("_blank"));
        assert_eq!(value["cover"]["url"], json!("https://example.com/a.jpg"));
        assert_eq!(value["rows"][0]["link"], json!(""));
        assert_eq!(value["rows"][1]["link"], json!("/relative"));
    }
}
