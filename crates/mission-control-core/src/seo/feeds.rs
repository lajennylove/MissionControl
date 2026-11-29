//! Feed links and the feed options (SEOPress PRO's custom RSS options, feature 20).
//!
//! - **Link tags**: `<link rel="alternate">` for the RSS 2.0 feed, the comments feed, the Atom
//!   feed and the RDF feed, printed by `mc_head` at priority [`HEAD_PRIORITY`] as WordPress's
//!   `feed_links()` prints the first two (`wp_head` priority 2, `general-template.php`
//!   `feed_links`; the Atom and RDF tags are the same format with their own type and title).
//!   They can be switched off ([`Settings::links`]).
//! - **Options**: how many items a feed has (`posts_per_rss`) and whether an item carries the
//!   post's text or its excerpt (`rss_use_excerpt`). They are WordPress's Settings > Reading
//!   options, which the feed writers follow; SEO > RSS feeds edits the same two options, so the
//!   two screens always agree.
//!
//! The formats themselves are written by `front::feed`; this module owns the settings and the
//! tags.

use std::sync::Arc;

use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use crate::content::{MetaError, get_option, set_option};
use crate::front::HeadArgs;
use crate::hooks::names::MC_HEAD;
use crate::hooks::{Hooks, Owner};
use crate::text::escape_html;

/// The option that holds the settings.
pub const OPTION: &str = "mc_seo_feeds";

/// The priority of the head callback: `feed_links` is at 2 (`default-filters.php`).
pub const HEAD_PRIORITY: i32 = 2;

/// The settings of the feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Whether `mc_head` prints the feed link tags.
    pub links: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { links: true }
    }
}

impl Settings {
    /// Reads the settings.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(value)) => Ok(Self {
                links: value.get("links").and_then(Value::as_bool).unwrap_or(true),
            }),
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
        match set_option(db, OPTION, &json!({"links": self.links})).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

/// The feed link tags of a site: `name` is the site's title, `home` its address without a
/// trailing slash, `plain` whether it uses plain permalinks (`?feed=atom`). Empty without an
/// address.
pub fn link_tags(name: &str, home: &str, plain: bool) -> String {
    if home.is_empty() {
        return String::new();
    }
    let name = escape_html(name);
    // `get_feed_link()`: `feed/` under pretty permalinks, `?feed=` under plain ones; the comments
    // feed is `comments/feed/` or `?feed=comments-rss2`.
    let address = |pretty: &str, plain_query: &str| {
        if plain {
            format!("{home}/?feed={plain_query}")
        } else {
            format!("{home}/{pretty}")
        }
    };
    let tags = [
        (
            "application/rss+xml",
            format!("{name} &raquo; Feed"),
            address("feed/", "rss2"),
        ),
        (
            "application/rss+xml",
            format!("{name} &raquo; Comments Feed"),
            address("comments/feed/", "comments-rss2"),
        ),
        (
            "application/atom+xml",
            format!("{name} &raquo; Atom Feed"),
            address("feed/atom/", "atom"),
        ),
        (
            "application/rdf+xml",
            format!("{name} &raquo; RDF Feed"),
            address("feed/rdf/", "rdf"),
        ),
    ];
    let mut out = String::new();
    for (kind, title, href) in tags {
        out.push_str(&format!(
            "<link rel=\"alternate\" type=\"{kind}\" title=\"{title}\" href=\"{}\" />\n",
            escape_html(&href)
        ));
    }
    out
}

/// Registers the link tags as an `mc_head` callback ([`HEAD_PRIORITY`]), owned by
/// [`Owner::Frontend`]. A database error is logged and the page prints no tags.
pub fn register_head(hooks: &Hooks, db: Arc<Database>) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_HEAD,
        move |args: Arc<HeadArgs>| {
            let db = Arc::clone(&db);
            async move {
                match Settings::load(&db).await {
                    Ok(settings) if settings.links => {
                        let page = &args.page;
                        args.out.print(link_tags(
                            &page.site_name,
                            &page.home,
                            page.plain_permalinks,
                        ));
                    }
                    Ok(_) => {}
                    Err(e) => log::error!("The feed settings could not be read: {e}"),
                }
            }
        },
        HEAD_PRIORITY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tags_follow_feed_links() {
        let tags = link_tags("A & B", "https://x.test", false);
        assert!(
            tags.contains(
                "<link rel=\"alternate\" type=\"application/rss+xml\" title=\"A &amp; B &raquo; \
                 Feed\" href=\"https://x.test/feed/\" />\n"
            ),
            "{tags}"
        );
        assert!(tags.contains("href=\"https://x.test/comments/feed/\""));
        assert!(tags.contains("type=\"application/atom+xml\" title=\"A &amp; B &raquo; Atom Feed\" href=\"https://x.test/feed/atom/\""));
        assert!(tags.contains("type=\"application/rdf+xml\""));
        let plain = link_tags("S", "https://x.test", true);
        assert!(
            plain.contains("href=\"https://x.test/?feed=rss2\""),
            "{plain}"
        );
        assert!(plain.contains("href=\"https://x.test/?feed=comments-rss2\""));
        assert_eq!(link_tags("S", "", false), "");
    }
}
