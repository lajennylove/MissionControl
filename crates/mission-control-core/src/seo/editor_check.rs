//! The post editor's SEO check (SEOPress PRO's redirect warning, feature 6, and internal-link
//! suggestions, feature 14): what the box under the SEO fields shows while a post is edited.
//!
//! The warning is about the post's saved address: when a redirect rule answers that address, the
//! visitors never see the page, and the box says how the rule answers. The suggestions are the
//! posts the text in the box mentions by title and does not link to ([`suggestions_for`]), so
//! they follow what the editor holds, saved or not.

use orbit_orm::{Database, Error, Model};

use super::internal_links::{Suggestion, links_settings, suggestions_for};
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
