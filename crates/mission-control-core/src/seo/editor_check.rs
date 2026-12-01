//! The post editor's SEO check (SEOPress PRO's redirect warning, feature 6, and internal-link
//! suggestions, feature 14): what the box under the SEO fields shows while a post is edited.
//!
//! The warning is about the post's saved address: when a redirect rule answers that address, the
//! visitors never see the page, and the box says how the rule answers. The suggestions are the
//! posts the text in the box mentions by title and does not link to ([`suggestions_for`]), so
//! they follow what the editor holds, saved or not.

use orbit_orm::{Database, Error, Model, raw};

use super::audit::{self, Page, effective_title, meta_text};
use super::internal_links::{Suggestion, links_settings, suggestions_for};
use super::meta;
use super::redirects::{self, Request, Verdict};
use crate::front::post_links;

/// How many suggestions the box shows.
pub const SHOWN: usize = 10;

/// What the box shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCheck {
    /// The warning about the post's address, when a redirect rule answers it.
    pub redirect: Option<String>,
    /// The posts the text mentions and does not link to, most mentioned first.
    pub suggestions: Vec<Suggestion>,
}

/// The warning for what `verdict` does to a visitor, in words.
pub fn describe(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Redirect { location, status } => format!(
            "This post's address is redirected with a {status} to {location}, so visitors do not see the page."
        ),
        Verdict::Error(status) => {
            format!("This post's address answers {status}, so visitors see an error page.")
        }
    }
}

/// The check of post `post_id` (0 or `None` for a new post, which has no address yet) with the
/// text `content` in the editor.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn check(
    db: &Database,
    post_id: Option<i64>,
    content: &str,
) -> Result<EditorCheck, Error> {
    let id = post_id.unwrap_or(0);
    let mut redirect = None;
    if let Some(post) = crate::content::Post::query()
        .where_in(crate::content::Post::PRIMARY_KEY, vec![id])
        .get(db)
        .await?
        .into_iter()
        .next()
    {
        let (structure, _) = links_settings(db).await?;
        let paths = post_links(db, &structure, std::slice::from_ref(&post)).await?;
        if let Some(path) = paths.into_iter().next() {
            let rules = redirects::enabled(db).await?;
            let request = Request::new(&path, "");
            redirect = redirects::first_match(&rules, &request).map(|(_, v)| describe(&v));
        }
    }
    let suggestions = suggestions_for(db, id, content, SHOWN).await?;
    Ok(EditorCheck {
        redirect,
        suggestions,
    })
}

/// What the editor's form holds for a post: the title, the SEO title and the meta description
/// (the SEO fields), and the content.
#[derive(Debug, Clone, Copy, Default)]
pub struct Draft<'a> {
    /// The title field.
    pub title: &'a str,
    /// The SEO title field (empty: the title is used).
    pub seo_title: &'a str,
    /// The meta description field.
    pub description: &'a str,
    /// The content in the editor.
    pub content: &'a str,
}

/// SEO alerts, reading (a): the problems the form would add to the post since its previous save.
/// The checks are the site audit's ([`audit::check`]), run on the saved post and on the form; a
/// problem the saved post already has is not new. A post that is not saved yet has no previous
/// save, so it has none.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn new_problems(
    db: &Database,
    post_id: Option<i64>,
    draft: &Draft<'_>,
) -> Result<Vec<String>, Error> {
    let Some(id) = post_id.filter(|id| *id > 0) else {
        return Ok(Vec::new());
    };
    let Some(post) = crate::content::Post::query()
        .where_in(crate::content::Post::PRIMARY_KEY, vec![id])
        .get(db)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(Vec::new());
    };
    let saved = Page {
        title: post.title.clone(),
        seo_title: meta_text(db, id, meta::TITLE).await?,
        description: meta_text(db, id, meta::DESCRIPTION).await?,
        content: post.content.clone(),
    };
    let form = Page {
        title: draft.title.to_owned(),
        seo_title: draft.seo_title.to_owned(),
        description: draft.description.to_owned(),
        content: draft.content.to_owned(),
    };
    let before = audit::check(&saved, duplicate_title(db, id, &saved).await?);
    let before: Vec<&str> = before.iter().map(|issue| issue.kind).collect();
    let now = audit::check(&form, duplicate_title(db, id, &form).await?);
    Ok(now
        .into_iter()
        .filter(|issue| !before.contains(&issue.kind))
        .map(|issue| issue.message)
        .collect())
}

/// Whether another published post has the page's effective title.
pub(crate) async fn duplicate_title(db: &Database, id: i64, page: &Page) -> Result<bool, Error> {
    let title = effective_title(page);
    if title.is_empty() {
        return Ok(false);
    }
    let count: i64 = raw::fetch_scalar(
        db,
        "SELECT COUNT(*) FROM posts WHERE post_type = 'post' AND status = 'publish' \
         AND id <> ? AND LOWER(TRIM(title)) = ?",
        &[id.into(), title.into()],
    )
    .await?;
    Ok(count > 0)
}
