//! SEO: structured data and the trail of breadcrumbs, as the SEOPress PRO features that
//! Mission Control builds on its own meta, options and field patterns.
//!
//! - **SEO metadata** ([`meta`]): the SEO title, meta description, canonical address, robots
//!   directives, primary category, Open Graph and Twitter fields of a post and a term (SEOPress's
//!   meta keys), the site defaults of SEO > Titles and metas, and their output in the page head.
//! - **Schema.org / JSON-LD** ([`schema`]): a post or a term has a list of schemas, kept in
//!   its meta under [`SCHEMAS_META`] as the rows of a flexible content field (`[{"type":
//!   "article", "data": {...}}]`), edited on the post and term screens ([`schema_fields`]). The
//!   front end prints each schema as a `<script type="application/ld+json">` in the page head
//!   ([`front`]). A field left empty takes the page's own value (the title, the excerpt, the
//!   featured image, the dates and the author), and `%%variables%%` ([`context`]) work in every
//!   text.
//! - **Automatic schemas** ([`auto`]): rules that give a schema to every post or term they match,
//!   with and-groups inside an or list, as the field group locations work. Kept in the option
//!   [`auto::RULES_OPTION`].
//! - **Breadcrumbs** ([`breadcrumbs`]): the trail of a post, page, term or archive, prepared in
//!   Rust for the theme's `breadcrumbs` variable, with settings per post type and per term.
//! - **Local SEO** ([`local`]): the business and its locations, which feed the LocalBusiness
//!   schema.
//! - **Redirects** ([`redirects`]): the redirect manager, run on `mc_template_redirect`.
//! - **Feeds** ([`feeds`]): the feed link tags of `mc_head` and the feed options.
//! - **robots.txt and .htaccess** ([`robots`]): the text `/robots.txt` serves and the Apache rules
//!   file.
//! - **Sitemaps** ([`sitemaps`]): the XML sitemap index, the post and term sitemaps, the Video
//!   sitemap and the Google News sitemap, mounted as WordPress's `wp-sitemap.xml`.
//! - **SEOPress Insights** ([`insights`]): the keyword rank tracker (daily, 52 locations, up to 50
//!   keywords), gated by the PRO licence.
//! - **PRO licence** ([`licence`]): the licence key, its status check and the notices; the gate of
//!   the Insights screens (SEOPress PRO feature 25).
//! - **404 monitoring** ([`not_found`]): the log of 404 addresses, one-click redirects, an
//!   optional automatic redirect and an email notice.

pub mod ai;
pub mod alerts;
pub mod audit;
pub mod auto;
pub mod breadcrumbs;
pub mod broken_links;
pub mod context;
pub mod editor_check;
pub mod feeds;
pub mod front;
pub mod google;
pub mod insights;
pub mod internal_links;
pub mod licence;
pub mod llms;
pub mod local;
pub mod meta;
pub mod not_found;
pub mod pagespeed;
pub mod preview;
pub mod redirects;
pub mod robots;
pub mod schema;
pub mod sitemaps;
pub mod terms;

pub use context::SchemaContext;
pub use schema::{
    SCHEMAS_META, SchemaRow, SchemaType, build_schemas, editor_fields, schema_fields, schema_group,
    schema_type, schema_types, script_tags,
};
