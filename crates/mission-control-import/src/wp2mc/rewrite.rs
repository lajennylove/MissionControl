//! Rewriting links to the old WordPress site in imported post content (WP2MC W10, `--rewrite-urls`).
//!
//! The rewrite is a pure function over one post's content, the old site address and a map of old
//! addresses to the new local ones ([`rewrite_links`]). The targets come from the import ledger
//! (`wp2mc_import_map`): the files of the attachments and the addresses of the posts and pages.
//!
//! Rulings, where the plan leaves a choice open (WordPress's importer is the source of truth):
//! - WordPress rewrites by the old site address and keeps the path after it (its `str_replace` on
//!   the attachment URLs). Here the old address is the channel's `base_site_url`, or
//!   `base_blog_url` when that is empty, without a trailing slash. A link counts as the old site
//!   only when the address is followed by `/`, `?`, `#` or the end of the link, so
//!   `old.example.com.evil.test` is another site and is left alone. Relative links are left alone.
//! - Uploads: only the full file is mapped, from its `wp:attachment_url` and from
//!   `wp-content/uploads/<_wp_attached_file>`, to `<home>/mc-content/uploads/<new file>`. Sized
//!   copies (`image-300x200.jpg`) are not mapped; WordPress's importer does not map them either,
//!   so they are left and reported.
//! - Pages and posts: the old address is the item's `link`, and the new one is its permalink on
//!   the new site, computed as `get_permalink` does with the site's permalink structure, `home`
//!   and `gmt_offset`. A structure with `%category%` or `%author%` gives no address for a post, so
//!   links to such posts are left and reported. The time zone name is not read (only the offset).
//! - A link with no target is left as it is and listed in the report, once per post.
//! - Only post content is rewritten, not the excerpt, titles or meta.
//!
//! Not done (documented gaps, not bugs):
//! - `%category%` and `%author%` in the permalink structure: posts under such a structure get no
//!   address, so links to them are left and reported.
//! - The time zone name (`timezone_string`) is not read; only `gmt_offset` is.
//! - Query-style links to the old site (`?p=ID`, `?page_id=ID`) are not mapped; they are reported.
//! - Sized image copies are not mapped (see Uploads above).
//! - Excerpts, titles and post meta are not rewritten.

use std::collections::HashMap;

use chrono::FixedOffset;
use mission_control_core::content::{PermalinkContext, PermalinkStructure, Post, Tag, permalink};
use mission_control_core::front::site_address;
use mission_control_core::rest::media::UPLOADS_PATH;
use orbit_orm::{Model, Transaction, Value, raw};

use crate::ledger::{self, SourceKind};
use crate::wp2mc::posts::{KNOWN_TYPES, PostsError};
use crate::wxr::Wxr;

/// Old absolute addresses, as the file has them, to the new local addresses. Keys are
/// [`key`]-normalised.
pub type Targets = HashMap<String, String>;

/// The content after the rewrite: the new text, how many links changed, and the links to the old
/// site that have no target (left as they are).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewritten {
    /// The content with the links rewritten.
    pub content: String,
    /// The links that were rewritten.
    pub rewritten: usize,
    /// The links to the old site with no target, in order, each once.
    pub unknown: Vec<String>,
}

/// The local settings the addresses are built from.
#[derive(Debug, Clone)]
pub struct Local {
    /// The site address (`home`, without a slash). Empty when the option is unset, which leaves
    /// the new addresses as paths.
    home: String,
    /// The permalink structure.
    structure: PermalinkStructure,
    /// The site's offset from UTC, for dates in permalinks.
    offset: FixedOffset,
}

/// A WordPress site address without surrounding spaces and without a trailing slash.
pub fn site_key(site: &str) -> String {
    site.trim().trim_end_matches('/').to_owned()
}

/// The form a target key is looked up by: the address without a trailing slash.
pub fn key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_owned()
}

/// Rewrites the links of `content` that point to the old site `site`, using `targets`.
///
/// A link is a run of text that starts with the site address and ends at a space, a quote, an
/// angle bracket or a backtick, without the punctuation a sentence puts after it. It is looked up
/// whole, then without its query and fragment (which are kept after the new address). A link with
/// no target is kept and listed in `unknown`.
pub fn rewrite_links(content: &str, site: &str, targets: &Targets) -> Rewritten {
    let site = site_key(site);
    let mut out = Rewritten {
        content: String::with_capacity(content.len()),
        rewritten: 0,
        unknown: Vec::new(),
    };
    if site.is_empty() {
        out.content.push_str(content);
        return out;
    }
    let mut copied = 0;
    let mut search = 0;
    while let Some(found) = content[search..].find(&site) {
        let start = search + found;
        let after = start + site.len();
        let mut end = content[after..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .map_or(content.len(), |i| after + i);
        // Punctuation after a link in running text belongs to the text, not the address.
        let bytes = content.as_bytes();
        while end > after && matches!(bytes[end - 1], b'.' | b',' | b';' | b':' | b'!' | b'?') {
            end -= 1;
        }
        if !content[start..end].contains('(') {
            while end > after && bytes[end - 1] == b')' {
                end -= 1;
            }
        }
        match content[after..end].chars().next() {
            None | Some('/' | '?' | '#') => {}
            // Another host that starts with the site's name.
            Some(_) => {
                search = after;
                continue;
            }
        }
        let url = &content[start..end];
        out.content.push_str(&content[copied..start]);
        match lookup(url, targets) {
            Some(new) => {
                out.content.push_str(&new);
                out.rewritten += 1;
            }
            None => {
                out.content.push_str(url);
                if !out.unknown.iter().any(|u| u == url) {
                    out.unknown.push(url.to_owned());
                }
            }
        }
        copied = end;
        search = end;
    }
    out.content.push_str(&content[copied..]);
    out
}

/// The new address of the link `url`: its whole form, or its form without query and fragment with
/// those kept after the new address.
fn lookup(url: &str, targets: &Targets) -> Option<String> {
    if let Some(new) = targets.get(&key(url)) {
        return Some(new.clone());
    }
    let cut = url.find(['?', '#'])?;
    let new = targets.get(&key(&url[..cut]))?;
    Some(format!("{new}{}", &url[cut..]))
}

/// The local settings: `home`, the permalink structure and `gmt_offset`, read in the transaction.
///
/// # Errors
///
/// The database refused the reads.
pub async fn local_in(tx: &mut Transaction) -> Result<Local, PostsError> {
    let home = match option_in(tx, "home").await? {
        Some(serde_json::Value::String(text)) => site_address(&text),
        _ => String::new(),
    };
    let structure = match option_in(tx, "permalink_structure").await? {
        Some(serde_json::Value::String(text)) => {
            text.parse().unwrap_or_else(|_| PermalinkStructure::plain())
        }
        _ => PermalinkStructure::plain(),
    };
    let hours = match option_in(tx, "gmt_offset").await? {
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        Some(serde_json::Value::String(text)) => text.trim().parse().ok(),
        _ => None,
    };
    let offset = hours
        .map(|h| (h * 3600.0).round())
        .filter(|s| s.abs() < 86_400.0)
        .and_then(|s| FixedOffset::east_opt(s as i32))
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("zero is a valid offset"));
    Ok(Local {
        home,
        structure,
        offset,
    })
}

/// The targets for the files of the attachments the ledger holds, for this run's file.
///
/// # Errors
///
/// The ledger or the database could not be read.
pub async fn file_targets_in(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    local: &Local,
) -> Result<Targets, PostsError> {
    let site = site_key(site);
    let mut targets = Targets::new();
    for item in wxr.items.iter().filter(|i| i.post_type == "attachment") {
        let Some(id) = ledger::find(&mut *tx, SourceKind::Attachment, &site, item.post_id).await?
        else {
            continue;
        };
        let Some(new_file) = stored_file(tx, id).await? else {
            continue;
        };
        let new_url = format!("{}{UPLOADS_PATH}/{new_file}", local.home);
        if !item.attachment_url.is_empty() {
            targets.insert(key(&item.attachment_url), new_url.clone());
        }
        let old_file = item
            .meta
            .iter()
            .find(|m| m.key == "_wp_attached_file")
            .map_or("", |m| m.value.as_str());
        if !old_file.is_empty() {
            targets.insert(
                key(&format!("{site}/wp-content/uploads/{old_file}")),
                new_url,
            );
        }
    }
    Ok(targets)
}

/// The targets for the pages and posts of this run's file that the ledger holds: each one's old
/// `link` to its new permalink. A post under a structure this rewrite does not read gets none.
///
/// # Errors
///
/// The ledger or the database could not be read.
pub async fn post_targets_in(
    tx: &mut Transaction,
    site: &str,
    wxr: &Wxr,
    local: &Local,
) -> Result<Targets, PostsError> {
    let site = site_key(site);
    let mut targets = Targets::new();
    let reads_post_tags = local
        .structure
        .tags()
        .iter()
        .any(|t| matches!(t, Tag::Category | Tag::Author));
    for item in wxr
        .items
        .iter()
        .filter(|i| KNOWN_TYPES.contains(&i.post_type.as_str()))
    {
        if item.link.is_empty() {
            continue;
        }
        let Some(id) = ledger::find(&mut *tx, SourceKind::Post, &site, item.post_id).await? else {
            continue;
        };
        let Some(post) = Post::query().find(&mut *tx, id).await? else {
            continue;
        };
        if post.post_type == "post" && reads_post_tags {
            continue;
        }
        let ancestors = if post.post_type == "page" {
            ancestors_in(tx, &post).await?
        } else {
            Vec::new()
        };
        let context = PermalinkContext {
            base_url: local.home.clone(),
            utc_offset: local.offset,
            ancestors,
            category: None,
            author: None,
        };
        targets.insert(
            key(&item.link),
            permalink(&local.structure, &post, &context),
        );
    }
    Ok(targets)
}

/// The slugs of the page's ancestors, root first, as `page_ancestors` gives them.
async fn ancestors_in(tx: &mut Transaction, post: &Post) -> Result<Vec<String>, PostsError> {
    let mut slugs = Vec::new();
    let mut seen = vec![post.id];
    let mut next = post.parent_id;
    while let Some(id) = next {
        if seen.contains(&id) {
            break;
        }
        seen.push(id);
        let Some(parent) = Post::query().find(&mut *tx, id).await? else {
            break;
        };
        slugs.push(parent.slug);
        next = parent.parent_id;
    }
    slugs.reverse();
    Ok(slugs)
}

/// The stored file path of a local attachment (`_wp_attached_file`), or `None`.
async fn stored_file(tx: &mut Transaction, id: i64) -> Result<Option<String>, PostsError> {
    let row: Option<(String,)> = raw::fetch_optional(
        &mut *tx,
        "SELECT meta_value FROM post_meta WHERE post_id = ? AND meta_key = ? ORDER BY id LIMIT 1",
        &[Value::Int(id), Value::from("_wp_attached_file")],
    )
    .await?;
    Ok(row
        .and_then(|(text,)| serde_json::from_str::<String>(&text).ok())
        .filter(|path| !path.is_empty()))
}

/// The stored value of option `name`, decoded from JSON, or `None`.
async fn option_in(
    tx: &mut Transaction,
    name: &str,
) -> Result<Option<serde_json::Value>, PostsError> {
    let row: Option<(String,)> = raw::fetch_optional(
        &mut *tx,
        "SELECT value FROM options WHERE name = ? ORDER BY id LIMIT 1",
        &[Value::from(name)],
    )
    .await?;
    Ok(row.and_then(|(text,)| serde_json::from_str(&text).ok()))
}
