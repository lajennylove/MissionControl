//! The schemas of a post over REST (Mission Control's own routes, with no WordPress equivalent):
//! `/mc-json/mc/v2/seo/posts/{id}/schemas`. The rows are the ones the post's editor stores. A user
//! reads and writes them when WordPress's `edit_post` allows it on that post, so an author edits
//! their own and an editor edits any; a row of a type the editor does not know is refused.

use orbit_orm::{Database, Model};
use serde_json::{Value, json};

use super::params::Params;
use super::shared::authorization_status;
use super::{RestError, RestResponse};
use crate::content::{Post, get_post_meta, set_post_meta};
use crate::seo::schema::{SCHEMAS_META, SchemaRow, schema_type};
use crate::users::{Object, UserCaps, can};

/// One request to the post schemas controller.
pub struct SeoSchemasController<'a> {
    /// The database.
    pub db: &'a Database,
    /// The current user's capabilities: a visitor's (id 0, no role) when nobody signed in.
    pub user: &'a UserCaps,
}

impl SeoSchemasController<'_> {
    /// `GET /mc/v2/seo/posts/{id}/schemas`: the post's schema rows, as `{"schemas": [...]}`.
    ///
    /// # Errors
    ///
    /// `rest_post_invalid_id` (404) for no such post, `rest_forbidden` when the user may not
    /// edit it, or `rest_database_error` (500).
    pub async fn get(&self, post_id: i64) -> Result<RestResponse, RestError> {
        let post = self.editable_post(post_id).await?;
        self.body(post.id).await
    }

    /// `POST` or `PUT /mc/v2/seo/posts/{id}/schemas` with `schemas`: each an object with a `type`
    /// the editor knows and a `data` object. Saves them as the editor does, then answers as
    /// [`get`](Self::get).
    ///
    /// # Errors
    ///
    /// As [`get`](Self::get), and `rest_invalid_param` (400) for rows that are not valid.
    pub async fn update(&self, post_id: i64, params: &Params) -> Result<RestResponse, RestError> {
        let post = self.editable_post(post_id).await?;
        let Some(Value::Array(items)) = params.get("schemas") else {
            return Err(invalid("schemas"));
        };
        let mut rows = Vec::new();
        for item in items {
            let kind = item
                .get("type")
                .and_then(Value::as_str)
                .filter(|kind| schema_type(kind).is_some())
                .ok_or_else(|| invalid("schemas"))?;
            let data = match item.get("data") {
                None | Some(Value::Null) => json!({}),
                Some(data @ Value::Object(_)) => data.clone(),
                Some(_) => return Err(invalid("schemas")),
            };
            rows.push(SchemaRow::new(kind, data));
        }
        let stored = Value::Array(rows.iter().map(SchemaRow::to_value).collect());
        set_post_meta(self.db, post.id, SCHEMAS_META, &stored)
            .await
            .map_err(database_error)?;
        self.body(post.id).await
    }

    async fn body(&self, post_id: i64) -> Result<RestResponse, RestError> {
        let stored = get_post_meta(self.db, post_id, SCHEMAS_META)
            .await
            .map_err(database_error)?;
        let rows = stored
            .as_ref()
            .map(SchemaRow::from_value)
            .unwrap_or_default();
        Ok(RestResponse::ok(json!({
            "schemas": rows.iter().map(SchemaRow::to_value).collect::<Vec<_>>()
        })))
    }

    /// The post, when it exists and the user may edit it.
    async fn editable_post(&self, post_id: i64) -> Result<Post, RestError> {
        let post = Post::query()
            .where_in(Post::PRIMARY_KEY, vec![post_id])
            .get(self.db)
            .await
            .map_err(database_error)?
            .into_iter()
            .next()
            .ok_or_else(|| RestError::new("rest_post_invalid_id", "Invalid post ID.", 404))?;
        if can(self.user, "edit_post", Some(&Object::Post(&post))) {
            Ok(post)
        } else {
            Err(RestError::new(
                "rest_forbidden",
                "Sorry, you are not allowed to edit this post.",
                authorization_status(self.user),
            ))
        }
    }
}

fn invalid(field: &str) -> RestError {
    RestError::new(
        "rest_invalid_param",
        format!("Invalid parameter(s): {field}"),
        400,
    )
}

fn database_error(_: impl std::fmt::Display) -> RestError {
    RestError::new(
        "rest_database_error",
        "The schemas could not be read or saved.",
        500,
    )
}
