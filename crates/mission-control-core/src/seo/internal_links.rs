//! Internal linking suggestions (SEOPress PRO feature 14): the other posts a post mentions by
//! title, and does not link to yet.
//!
//! A suggestion is a published post whose title (at least [`MIN_TITLE_CHARS`] characters) appears
//! in the text of the analysed post, as whole words and ignoring case, and whose address the post
//! does not already contain. The list is ordered by the number of mentions, then by title, and
//! has at most the limit the caller asks for.

/// The shortest title that is suggested, in characters: a one-word title such as "News" would
/// match too much text.
pub const MIN_TITLE_CHARS: usize = 4;

use orbit_orm::{Database, Error, Model, raw};
use serde_json::Value as Json;

use crate::content::{MetaError, PermalinkStructure, Post, get_option};
use crate::front::{post_links, site_address};
use crate::text::{decode_entities, strip_all_tags};

/// A post the analysed post mentions and does not link to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The post's id.
    pub post_id: i64,
    /// The post's title, as text.
    pub title: String,
    /// The post's address.
    pub url: String,
    /// How many times the title appears in the analysed post's text.
    pub mentions: usize,
}

/// The most published posts whose titles are checked, newest first (a bound for big sites).
pub const MAX_CANDIDATES: i64 = 2_000;

const PUBLIC: &str = "status = 'publish' AND (password IS NULL OR password = '')";

/// The suggestions for post `post_id`: at most `limit` of them, most mentioned first. Empty when
/// the post does not exist.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn suggestions(
    db: &Database,
    post_id: i64,
    limit: usize,
) -> Result<Vec<Suggestion>, Error> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(source) = Post::query()
        .where_in(Post::PRIMARY_KEY, vec![post_id])
        .get(db)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(Vec::new());
    };
    suggestions_for(db, post_id, &source.content, limit).await
}

/// The permalink structure and the site address (without a slash) that links are made from.
pub(crate) async fn links_settings(db: &Database) -> Result<(PermalinkStructure, String), Error> {
    let structure = match get_option(db, "permalink_structure").await {
        Ok(Some(Json::String(text))) => {
            text.parse().unwrap_or_else(|_| PermalinkStructure::plain())
        }
        Ok(_) | Err(MetaError::InvalidJson(_)) => PermalinkStructure::plain(),
        Err(MetaError::Database(e)) => return Err(e),
    };
    let home = match get_option(db, "home").await {
        Ok(Some(Json::String(text))) => site_address(&text),
        Ok(_) | Err(MetaError::InvalidJson(_)) => String::new(),
        Err(MetaError::Database(e)) => return Err(e),
    };
    Ok((structure, home))
}

/// The suggestions for `content` (HTML) written for post `post_id`, which is left out of them.
/// The editor checks what is in its box, saved or not, through this.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn suggestions_for(
    db: &Database,
    post_id: i64,
    content: &str,
    limit: usize,
) -> Result<Vec<Suggestion>, Error> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!("SELECT id FROM posts WHERE {PUBLIC} AND id <> ? ORDER BY id DESC LIMIT ?"),
        &[post_id.into(), MAX_CANDIDATES.into()],
    )
    .await?;
    let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
    let mut candidates = Vec::new();
    for chunk in ids.chunks(500) {
        candidates.extend(
            Post::query()
                .where_in(Post::PRIMARY_KEY, chunk.to_vec())
                .get(db)
                .await?,
        );
    }
    let (structure, home) = links_settings(db).await?;
    let paths = post_links(db, &structure, &candidates).await?;
    let text = decode_entities(&strip_all_tags(content));
    let mut out = Vec::new();
    for (candidate, path) in candidates.iter().zip(paths) {
        let title = decode_entities(&strip_all_tags(&candidate.title));
        if title.chars().count() < MIN_TITLE_CHARS {
            continue;
        }
        let url = format!("{home}{path}");
        if already_linked(content, &url, &path) {
            continue;
        }
        let mentions = mentions(&text, &title);
        if mentions > 0 {
            out.push(Suggestion {
                post_id: candidate.id,
                title,
                url,
                mentions,
            });
        }
    }
    out.sort_by(|a, b| {
        b.mentions
            .cmp(&a.mentions)
            .then_with(|| a.title.cmp(&b.title))
            .then(a.post_id.cmp(&b.post_id))
    });
    out.truncate(limit);
    Ok(out)
}

/// Whether `content` has a link (an `href` in double quotes) to `url` or to its `path`, ignoring
/// a trailing slash and case.
fn already_linked(content: &str, url: &str, path: &str) -> bool {
    let norm = |s: &str| s.trim_end_matches('/').to_ascii_lowercase();
    let (url, path) = (norm(url), norm(path));
    content
        .split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(norm)
        .any(|href| href == url || href == path)
}

/// How many times `title` appears in `text` as a whole word, ignoring case.
pub fn mentions(text: &str, title: &str) -> usize {
    let text = text.to_lowercase();
    let title = title.to_lowercase();
    if title.is_empty() {
        return 0;
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(&title)
        .filter(|(at, _)| {
            let before = text[..*at].chars().next_back();
            let after = text[at + title.len()..].chars().next();
            !word(before) && !word(after)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_whole_words_ignoring_case() {
        let text = "Rust is great. rust-lang and Rustacean. RUST!";
        assert_eq!(mentions(text, "rust"), 3);
        assert_eq!(mentions(text, "rust is"), 1);
        assert_eq!(mentions(text, ""), 0);
    }
}
