//! The live preview of the schema editor: the JSON-LD a post or term would print with the
//! schemas as the form holds them (saved or not), for the page it is for.

use orbit_orm::{Database, Error, Model};
use serde_json::Value;

use super::auto;
use super::context::SchemaContext;
use super::front::Subject;
use super::schema::{SchemaRow, build_schemas};
use crate::content::{Post, Taxonomy};
use crate::front::{Options, featured_image, local, post_links, term_links};
use crate::text::decode_entities;
use crate::types::Registry;
use crate::users::profile::display_names;

/// What the preview is for.
#[derive(Debug, Clone)]
pub enum Target {
    /// A post: the saved one, or none yet (the New screen).
    Post {
        /// The post's id, when it is saved.
        id: Option<i64>,
        /// The post's type.
        post_type: String,
        /// The title as the form holds it now, when it is given.
        title: Option<String>,
    },
    /// A term.
    Term {
        /// The term's `terms` id.
        term_id: i64,
        /// The term's taxonomy.
        taxonomy: String,
    },
}

/// The JSON-LD of `rows` for `target`: what the front end would print once they are saved. The
/// page's own values (address, dates, author, image) are the saved ones.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn preview(
    db: &Database,
    registry: Option<&Registry>,
    target: &Target,
    rows: &[SchemaRow],
) -> Result<Vec<Value>, Error> {
    let options = Options::load(db).await.map_err(|e| match e {
        crate::front::FrontError::Database(e) => e,
        other => Error::Database(orbit_orm::__sqlx::Error::Protocol(other.to_string())),
    })?;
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
    match target {
        Target::Post { id, title, .. } => {
            if let Some(post) = match id {
                Some(id) => Post::query().find(db, *id).await?,
                None => None,
            } {
                let links = post_links(db, &options.structure, std::slice::from_ref(&post)).await?;
                if let Some(link) = links.into_iter().next() {
                    ctx.url = format!("{}{link}", options.home);
                }
                let published = local(
                    post.published_at.unwrap_or(post.modified_at),
                    options.offset,
                );
                let modified = local(post.modified_at, options.offset);
                ctx.title = post.title.clone();
                ctx.description = if post.excerpt.trim().is_empty() {
                    decode_entities(&crate::front::trim_excerpt(&post.content))
                } else {
                    post.excerpt.clone()
                };
                ctx.published = published.to_rfc3339();
                ctx.date = published.format("%B %-d, %Y").to_string();
                ctx.modified = modified.to_rfc3339();
                ctx.modified_date = modified.format("%B %-d, %Y").to_string();
                ctx.author = display_names(db, &[post.author_id])
                    .await?
                    .remove(&post.author_id)
                    .unwrap_or_default();
                ctx.image = featured_image(db, &options.home, &post)
                    .await
                    .ok()
                    .flatten()
                    .map(|image| image.url)
                    .unwrap_or_default();
                for (taxonomy, names) in [
                    (Taxonomy::CATEGORY, &mut ctx.categories),
                    (Taxonomy::POST_TAG, &mut ctx.tags),
                ] {
                    if taxonomy.is_for(&post.post_type) {
                        *names = post
                            .terms(db, &taxonomy)
                            .await?
                            .into_iter()
                            .map(|t| t.name)
                            .collect();
                    }
                }
            }
            if let Some(title) = title.as_deref().filter(|t| !t.trim().is_empty()) {
                ctx.title = title.to_owned();
            }
        }
        Target::Term { term_id, taxonomy } => {
            let taxonomy = Taxonomy::builtin(taxonomy)
                .unwrap_or_else(|| Taxonomy::new(taxonomy.clone(), false, Vec::new()));
            let found = crate::content::terms_by_term_id(db, &taxonomy, &[*term_id])
                .await?
                .pop();
            if let Some(term) = found {
                if let Ok(links) =
                    term_links(db, &options.structure, std::slice::from_ref(&term)).await
                    && let Some(Some(link)) = links.into_iter().next()
                {
                    ctx.url = format!("{}{link}", options.home);
                }
                ctx.title = term.name.clone();
                ctx.description = term.description.clone();
            }
            ctx.is_term = true;
        }
    }
    // The automatic schemas of the page too, as the front end adds them.
    let subject = match target {
        Target::Post {
            id: Some(id),
            post_type,
            ..
        } => Subject::Post {
            id: *id,
            post_type: post_type.clone(),
        },
        Target::Term { term_id, taxonomy } => Subject::Term {
            term_id: *term_id,
            taxonomy: taxonomy.clone(),
        },
        Target::Post { .. } => Subject::Other,
    };
    let automatic = auto::rows_for(db, registry, &subject).await?;
    Ok(build_schemas(&auto::merge(rows.to_vec(), automatic), &ctx))
}
