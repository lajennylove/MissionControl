//! The public site: what a request asks for, read from its URL as WordPress's rewrite rules and
//! `WP_Query` read it, for the theme runtime to render.
//!
//! ```ignore
//! use mission_control_core::front::{Query, Resolved, resolve};
//!
//! let resolved = resolve(&db, "/2026/03/hello-world/", &Query::parse(""), &structure).await?;
//! if let Resolved::Single(post) = resolved {
//!     // render single-{post_type}, then single, then index
//! }
//! ```

mod feed;
mod helpers;
mod post_fields;
mod render;
mod route;

pub use feed::{ATOM_CONTENT_TYPE, FeedFormat, RDF_CONTENT_TYPE, RSS2_CONTENT_TYPE};
pub use helpers::{
    DEFAULT_TITLE_SEPARATOR, HeadArgs, PageInfo, TemplateRedirect, TitleParts, Visitor,
    mc_body_class, mc_body_open, mc_document_title, mc_footer, mc_get_title_rss, mc_head,
    mc_post_class, mc_the_content, mc_the_excerpt, mc_the_title, mc_title_rss,
};
pub use render::{
    ActiveThemeError, Conditionals, DEFAULT_THEME, FrontError, Frontend, LiveFrontend, Response,
    THEME_ENTRIES, is_theme_slug, load_active_theme, site_address, theme_asset_dirs,
};
pub(crate) use render::{Options, featured_image, local, trim_excerpt};
pub use route::{
    Archive, ArchiveRules, MAX_POSTS_PER_PAGE, MainQuery, Query, Resolved, TaxonomyRule,
    author_link, canonical_slash, post_links, query_posts, resolve, resolve_with_archives,
    term_links, term_links_with,
};
pub(crate) use route::{
    NON_PUBLIC_TYPES, SearchTerm, decode, escape_like, search_terms, visitor_readable,
};
