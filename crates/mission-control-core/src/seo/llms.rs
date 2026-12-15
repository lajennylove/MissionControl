//! llms.txt (SEOPress PRO's feature 21): the Markdown file that tells language models what a
//! site is and where its content is. Mission Control serves `/llms.txt` (the front end's route).
//!
//! Until the owner saves text of their own, the file is a default: the site's title as the
//! heading, its tagline as the summary, and the site's published posts as Markdown links, the
//! newest first (at most [`MAX_POSTS`]). Saved text is served exactly as written, as SEOPress's
//! virtual llms.txt is. A multilingual file (SEOPress with TranslatePress) is not built: this
//! site has no translation plugin to read from.
//!
//! The text is the option [`OPTION`], as `{"text": ...}`.

use orbit_orm::{Database, Error, Model, raw};
use serde_json::{Value, json};

use crate::content::{MetaError, PermalinkStructure, Post, get_option, set_option};
use crate::front::post_links;

/// The option that holds the saved text.
pub const OPTION: &str = "mc_seo_llms";

/// The most posts the default file lists.
pub const MAX_POSTS: i64 = 100;

const PUBLIC_POST: &str = "status = 'publish' AND (password IS NULL OR password = '')";

/// The text saved on the screen; empty until one is saved.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn saved_text(db: &Database) -> Result<String, Error> {
    match get_option(db, OPTION).await {
        Ok(Some(value)) => Ok(value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()),
        Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// Stores the text. Empty text goes back to the default.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn save_text(db: &Database, text: &str) -> Result<(), Error> {
    match set_option(db, OPTION, &json!({"text": text})).await {
        Ok(()) => Ok(()),
        Err(MetaError::Database(e)) => Err(e),
        Err(MetaError::InvalidJson(e)) => Err(Error::Database(orbit_orm::__sqlx::Error::Protocol(
            e.to_string(),
        ))),
    }
}

/// The default file for a site with the title `name` and the tagline `description`, listing
/// `items` (title and address) as its posts.
pub fn default_text(name: &str, description: &str, items: &[(String, String)]) -> String {
    let mut out = format!("# {}\n", name.trim());
    if !description.trim().is_empty() {
        out.push_str(&format!("\n> {}\n", description.trim()));
    }
    if !items.is_empty() {
        out.push_str("\n## Posts\n\n");
        for (title, link) in items {
            out.push_str(&format!("- [{}]({link})\n", title.trim()));
        }
    }
    out
}

/// The text `/llms.txt` serves: the saved text, or the default for the site.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn llms_txt(db: &Database) -> Result<String, Error> {
    let saved = saved_text(db).await?;
    if !saved.trim().is_empty() {
        return Ok(saved);
    }
    let name = site_text(db, "blogname").await?;
    let description = site_text(db, "blogdescription").await?;
    let structure = match get_option(db, "permalink_structure").await {
        Ok(Some(Value::String(text))) => {
            text.parse().unwrap_or_else(|_| PermalinkStructure::plain())
        }
        Ok(_) | Err(MetaError::InvalidJson(_)) => PermalinkStructure::plain(),
        Err(MetaError::Database(e)) => return Err(e),
    };
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!(
            "SELECT id FROM posts WHERE post_type = 'post' AND {PUBLIC_POST} ORDER BY id DESC LIMIT {MAX_POSTS}"
        ),
        &[],
    )
    .await?;
    let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
    let mut by_id: std::collections::BTreeMap<i64, Post> = Post::query()
        .where_in(Post::PRIMARY_KEY, ids.clone())
        .get(db)
        .await?
        .into_iter()
        .map(|post| (post.id, post))
        .collect();
    let posts: Vec<Post> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
    let links = post_links(db, &structure, &posts).await?;
    let home = site_text(db, "home").await?;
    let home = home.trim_end_matches('/');
    let items: Vec<(String, String)> = posts
        .iter()
        .zip(links)
        .map(|(post, link)| (post.title.clone(), format!("{home}{link}")))
        .collect();
    Ok(default_text(&name, &description, &items))
}

async fn site_text(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Value::String(s))) => Ok(crate::text::decode_entities(&s)),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_has_the_title_the_tagline_and_the_posts() {
        let text = default_text(
            "Example Site",
            "Notes",
            &[("Hello".to_owned(), "https://example.test/hello/".to_owned())],
        );
        assert_eq!(
            text,
            "# Example Site\n\n> Notes\n\n## Posts\n\n- [Hello](https://example.test/hello/)\n"
        );
    }

    #[test]
    fn a_site_without_posts_or_tagline_has_only_its_title() {
        assert_eq!(default_text("Bare", "", &[]), "# Bare\n");
    }
}
