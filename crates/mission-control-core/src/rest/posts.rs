//! The posts controller: `/mc/v2/posts`, `/mc/v2/pages` and each post type shown in the REST
//! API, as WordPress's `WP_REST_Posts_Controller` serves them.
//!
//! A [`PostType`] describes what the controller reads from a post type's registration: its
//! `rest_base`, whether it is hierarchical, what it supports and its taxonomies. [`PostTypes`]
//! holds the types the API serves; it starts with `post` and `page`, and the post type registry
//! ([`Registry`](crate::types::Registry)) registers the rest. A type whose `show_in_rest` is false has no route and is not
//! listed in discovery. [`PostsController`] answers one request for one type, with no Rocket
//! types: the `mission-control` crate mounts it.
//!
//! As WordPress:
//!
//! - The JSON has the keys of `prepare_item_for_response` for the request's `context` (`view`,
//!   `embed`, or `edit` for a user who may edit), and `_links`. `_fields` keeps only the keys
//!   named (dotted paths for nested ones); `_embed` embeds the author and the terms.
//! - Lists take `page`, `per_page` (1 to 100), `search`, `orderby`, `order`, `status`, `include`,
//!   `exclude`, `slug`, `author`, `offset`, `parent` (hierarchical types), `menu_order`, and the
//!   taxonomies (`categories`, `tags` and their `_exclude`), and answer with `X-MC-Total`,
//!   `X-MC-TotalPages` and `Link` (`prev`, `next`) headers. A status other than `publish` needs
//!   the type's `edit_posts` (or `read_private_posts` for `private`).
//! - Writes check capabilities with [`can`] and the site's special pages:
//!   creating needs `edit_posts` (with `publish_posts` to publish, `edit_others_posts` to write
//!   as someone else), updating `edit_post` and deleting `delete_post`. A delete trashes the post,
//!   or deletes it for good with `force=true`.
//! - `meta` shows the keys registered for the type in [`MetaKeys`], and creates and updates
//!   write them, as [`super::meta`] describes.
//! - `title.rendered` is the title as `get_the_title` gives it: `Protected: {title}` for a
//!   password-protected post, `Private: {title}` for a private one.
//! - Every create and update passes the title, content and excerpt through
//!   [`kses_post_fields`](crate::content::kses_post_fields) for the acting user, on a blocking
//!   thread behind [`KsesLimiter`]; every update records a revision.
//!
//! Mission Control's own codes, where WordPress has none:
//!
//! - `rest_content_too_large` (413): a title, content or excerpt longer than
//!   [`MAX_FILTERED_BYTES`](crate::content::MAX_FILTERED_BYTES) from a user whose writing kses
//!   filters (Ruling R42).
//! - `rest_post_conflict` (412): an update sent with `If-Unmodified-Since` when the post changed
//!   after that time (Ruling R49). Without the header the last write wins, as in WordPress; a
//!   header that is not an HTTP date is ignored (RFC 9110, section 13.1.4), so that update also
//!   proceeds unconditionally.
//!
//! `comment_status` and `ping_status` are the post's stored statuses (Task A9); a new post
//! without them takes the Discussion screen's defaults, as `wp_insert_post` does
//! (`get_default_comment_status`).
//!
//! Left out, for now: comments (no `replies` link), post formats (`format` reads `standard`; writes
//! are checked, not stored), the `Allow`
//! header, `before`/`after` and the other date filters, `search_columns`, `tax_relation`,
//! embedding featured media (`mc:featuredmedia` is linked, not embedded), autosaves and revisions
//! routes, and the `?rest_route=` form for these routes.
//!
//! The media controller ([`super::media`]) runs attachments through this controller's reads
//! with [`PostType::attachment`], which adds the attachment's fields.

pub(crate) mod prepare;
mod query;
mod write;

pub(crate) use query::{collection_args, relevance};
pub(crate) use write::{
    loop_free_parent, set_post_terms, set_sticky, settle_status, sync_publication,
};

use std::borrow::Cow;
use std::sync::{RwLock, RwLockReadGuard};

use orbit_orm::{Database, Model};
use serde_json::{Map, Value, json};

use super::params::Params;
use super::shared::{Site, authorization_status, database_error};
use crate::content::{MetaError, Post, PostStatus, Taxonomy, get_post_meta};
use crate::hooks::Hooks;
use crate::media::ImageSizes;
use crate::rest::meta::{MetaKeys, MetaObject};
use crate::rest::{Endpoint, KsesLimiter, RestError, RestRoutes, RouteSpec};
use crate::theme::Theme;
use crate::types::Registry;
use crate::users::{Object, PostContext, PostTypeCaps, UserCaps, can, has_cap};

/// A taxonomy as a post type shows it in the REST API: the taxonomy and the name of its field
/// and route (`rest_base`). Owned, so a custom taxonomy's can be made (Ruling R80).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestTaxonomy {
    /// The taxonomy.
    pub taxonomy: Taxonomy,
    /// Its `rest_base`: the post's field and the taxonomy's route, such as `categories`.
    pub rest_base: Cow<'static, str>,
}

impl RestTaxonomy {
    /// Categories, at `categories`.
    pub const CATEGORIES: Self = Self {
        taxonomy: Taxonomy::CATEGORY,
        rest_base: Cow::Borrowed("categories"),
    };

    /// Tags, at `tags`.
    pub const TAGS: Self = Self {
        taxonomy: Taxonomy::POST_TAG,
        rest_base: Cow::Borrowed("tags"),
    };
}

/// The features a post type supports that the REST API reads, as `add_post_type_support` names
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Supports {
    /// `title`.
    pub title: bool,
    /// `editor`: the content.
    pub editor: bool,
    /// `author`.
    pub author: bool,
    /// `excerpt`.
    pub excerpt: bool,
    /// `thumbnail`: the featured image.
    pub thumbnail: bool,
    /// `comments`: `comment_status` and `ping_status`.
    pub comments: bool,
    /// `trackbacks`: a new post's `ping_status` default (`get_default_comment_status`).
    pub trackbacks: bool,
    /// `revisions`.
    pub revisions: bool,
    /// `page-attributes`: the template, and for a hierarchical type the parent and order.
    pub page_attributes: bool,
    /// `post-formats`.
    pub post_formats: bool,
    /// `custom-fields`: the `meta` field.
    pub custom_fields: bool,
}

impl Supports {
    /// Every feature.
    pub const ALL: Self = Self {
        title: true,
        editor: true,
        author: true,
        excerpt: true,
        thumbnail: true,
        comments: true,
        trackbacks: true,
        revisions: true,
        page_attributes: true,
        post_formats: true,
        custom_fields: true,
    };
}

/// A post type as the REST API serves it: what the controller reads from the type's
/// registration (`register_post_type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostType {
    /// The type's name, stored in `posts.post_type`.
    pub name: String,
    /// The route under `mc/v2`, such as `posts`.
    pub rest_base: String,
    /// Whether posts have parents, as pages do.
    pub hierarchical: bool,
    /// Whether the REST API serves the type. A type with `false` has no route and is not listed.
    pub show_in_rest: bool,
    /// The fields the type has.
    pub supports: Supports,
    /// The taxonomies shown in the REST API, in order.
    pub taxonomies: Vec<RestTaxonomy>,
    /// The type's capability names: from its registration (its definition's
    /// [`caps`](crate::types::PostTypeDef::caps)), or [`PostTypeCaps::for_post_type`] for
    /// WordPress's own types.
    pub caps: PostTypeCaps,
}

impl PostType {
    /// `post`, at `posts`: every field but the page attributes, categories and tags, as
    /// WordPress's REST schema fixes them for posts.
    pub fn post() -> Self {
        Self {
            name: "post".to_owned(),
            rest_base: "posts".to_owned(),
            hierarchical: false,
            show_in_rest: true,
            supports: Supports {
                page_attributes: false,
                ..Supports::ALL
            },
            taxonomies: vec![RestTaxonomy::CATEGORIES, RestTaxonomy::TAGS],
            caps: PostTypeCaps::for_post_type("post"),
        }
    }

    /// `page`, at `pages`: hierarchical, with no post formats and no taxonomies. WordPress's
    /// schema for pages keeps the excerpt although the type does not declare it.
    pub fn page() -> Self {
        Self {
            name: "page".to_owned(),
            rest_base: "pages".to_owned(),
            hierarchical: true,
            show_in_rest: true,
            supports: Supports {
                post_formats: false,
                ..Supports::ALL
            },
            taxonomies: Vec::new(),
            caps: PostTypeCaps::for_post_type("page"),
        }
    }

    /// `attachment`, at `media`: the title, the author and comments, as WordPress registers
    /// the type; the media controller ([`super::media`]) serves it. It is not in [`PostTypes`],
    /// whose routes would write it as a post.
    pub fn attachment() -> Self {
        Self {
            name: "attachment".to_owned(),
            rest_base: "media".to_owned(),
            hierarchical: false,
            show_in_rest: true,
            supports: Supports {
                title: true,
                editor: false,
                author: true,
                excerpt: false,
                thumbnail: false,
                comments: true,
                trackbacks: false,
                revisions: false,
                page_attributes: false,
                post_formats: false,
                custom_fields: true,
            },
            taxonomies: Vec::new(),
            caps: PostTypeCaps::for_post_type("attachment"),
        }
    }

    /// Whether the type is `attachment`.
    pub(crate) fn is_attachment(&self) -> bool {
        self.name == "attachment"
    }

    /// The type's capability names: [`caps`](Self::caps).
    pub fn caps(&self) -> PostTypeCaps {
        self.caps.clone()
    }

    /// Whether the type has `parent` and `menu_order`.
    fn has_parent(&self) -> bool {
        self.hierarchical && self.supports.page_attributes
    }

    /// Whether a list filters by `parent` and `parent_exclude`: a type with parents, or
    /// attachments, as `get_collection_params` adds them.
    fn filters_by_parent(&self) -> bool {
        self.has_parent() || self.is_attachment()
    }

    /// Whether the type has the `sticky` field: `post` only, as in WordPress.
    fn has_sticky(&self) -> bool {
        self.name == "post"
    }

    /// The type's collection route, `/mc/v2/{rest_base}`.
    pub fn route(&self) -> String {
        format!("/{}/{}", super::CORE_NAMESPACE, self.rest_base)
    }
}

/// The post types the REST API serves, shared by the app and the code that registers types.
/// Starts with `post` and `page`.
#[derive(Debug)]
pub struct PostTypes {
    types: RwLock<Vec<PostType>>,
}

impl Default for PostTypes {
    fn default() -> Self {
        Self::new()
    }
}

impl PostTypes {
    /// The registry with `post` and `page`.
    pub fn new() -> Self {
        Self {
            types: RwLock::new(vec![PostType::post(), PostType::page()]),
        }
    }

    /// Adds `post_type`, replacing a type with the same name. Call
    /// [`register_routes`](Self::register_routes) afterwards so discovery lists it.
    pub fn register(&self, post_type: PostType) {
        let mut types = self.types.write().unwrap_or_else(|e| e.into_inner());
        types.retain(|t| t.name != post_type.name);
        types.push(post_type);
    }

    /// The type served at `rest_base`, if one is shown in the REST API.
    pub fn by_rest_base(&self, rest_base: &str) -> Option<PostType> {
        self.read()
            .iter()
            .find(|t| t.show_in_rest && t.rest_base == rest_base)
            .cloned()
    }

    /// The type named `name`, if one is shown in the REST API.
    pub fn by_name(&self, name: &str) -> Option<PostType> {
        self.read()
            .iter()
            .find(|t| t.show_in_rest && t.name == name)
            .cloned()
    }

    /// Removes the type named `name`. True when there was one. Its routes stay in a
    /// [`RestRoutes`] they were registered on, but no request is served on them.
    pub fn unregister(&self, name: &str) -> bool {
        let mut types = self.types.write().unwrap_or_else(|e| e.into_inner());
        let before = types.len();
        types.retain(|t| t.name != name);
        types.len() != before
    }

    /// The type named `name`, whether the REST API shows it or not.
    pub fn registered(&self, name: &str) -> Option<PostType> {
        self.read().iter().find(|t| t.name == name).cloned()
    }

    /// The types shown in the REST API, in the order registered.
    pub fn shown_in_rest(&self) -> Vec<PostType> {
        self.read()
            .iter()
            .filter(|t| t.show_in_rest)
            .cloned()
            .collect()
    }

    /// Registers the routes of every type shown in the REST API on `routes`, so discovery lists
    /// them: the collection (`GET`, `POST`) and the item (`GET`, `POST`/`PUT`/`PATCH`, `DELETE`).
    pub fn register_routes(&self, routes: &RestRoutes) {
        for post_type in self.shown_in_rest() {
            for route in route_specs(&post_type) {
                routes.register(route);
            }
        }
    }

    // A poisoned lock only means a registering thread panicked; the list is still whole.
    fn read(&self) -> RwLockReadGuard<'_, Vec<PostType>> {
        self.types.read().unwrap_or_else(|e| e.into_inner())
    }
}

/// The two routes of `post_type`, with their arguments as WordPress's discovery lists them.
fn route_specs(post_type: &PostType) -> [RouteSpec; 2] {
    let collection = post_type.route();
    let item = format!("{collection}/(?P<id>[\\d]+)");
    let id = json!({"description": "Unique identifier for the post.", "type": "integer", "required": false});
    let context = json!({
        "description": "Scope under which the request is made; determines fields present in response.",
        "type": "string",
        "enum": ["view", "embed", "edit"],
        "default": "view",
        "required": false,
    });
    let mut get_item = Map::new();
    get_item.insert("id".into(), id.clone());
    get_item.insert("context".into(), context);
    get_item.insert(
        "password".into(),
        json!({"description": "The password for the post if it is password protected.", "type": "string", "required": false}),
    );
    let mut update = write::schema_args(post_type);
    update.insert("id".into(), id.clone());
    let delete = json!({
        "id": id,
        "force": {
            "type": "boolean",
            "default": false,
            "description": "Whether to bypass Trash and force deletion.",
            "required": false,
        },
    });
    [
        RouteSpec::new(
            collection,
            vec![
                Endpoint::new(["GET"], Value::Object(query::collection_args(post_type))),
                Endpoint::new(["POST"], Value::Object(write::schema_args(post_type))),
            ],
        )
        .with_meta(MetaObject::Post, &post_type.name),
        RouteSpec::new(
            item,
            vec![
                Endpoint::new(["GET"], Value::Object(get_item)),
                Endpoint::new(["POST", "PUT", "PATCH"], Value::Object(update)),
                Endpoint::new(["DELETE"], delete),
            ],
        )
        .with_meta(MetaObject::Post, &post_type.name),
    ]
}

/// One request to the posts controller for one post type.
///
/// ```ignore
/// let controller = PostsController {
///     db: &db,
///     hooks: &hooks,
///     post_type: &PostType::post(),
///     user: &caps,
///     kses: &kses,
///     theme: Some(&theme),
///     image_sizes: None,
///     meta: &meta_keys,
///     registry: &registry,
///     post_types: &post_types,
/// };
/// let response = controller.list("per_page=5").await?;
/// ```
pub struct PostsController<'a> {
    /// The database.
    pub db: &'a Database,
    /// The hooks, for `the_content`.
    pub hooks: &'a Hooks,
    /// The type the route serves.
    pub post_type: &'a PostType,
    /// The current user's capabilities: a visitor's (id 0, no role) when nobody signed in.
    pub user: &'a UserCaps,
    /// Where writes filter the post's HTML.
    pub kses: &'a KsesLimiter,
    /// The active theme, which decides which page templates may be chosen. `None` refuses every
    /// template but the default.
    pub theme: Option<&'a Theme>,
    /// The registered image sizes, for an attachment's `missing_image_sizes`. `None` reads as no
    /// sizes; only the media controller needs them.
    pub image_sizes: Option<&'a ImageSizes>,
    /// The registered meta keys, shown and written under `meta`.
    pub meta: &'a MetaKeys,
    /// The registered post types, for the capability names of a post of another type the
    /// controller checks: a parent up an `inherit` chain, or the post media is attached to.
    pub post_types: &'a PostTypes,
    /// The field groups in use, whose fields the `acf` key shows.
    pub registry: &'a Registry,
}

impl PostsController<'_> {
    /// `GET /mc/v2/{base}`: page `page` of the posts the query asks for. `query` is the request's
    /// query string.
    ///
    /// # Errors
    ///
    /// WordPress's error for a bad parameter, a context or status the user may not see, or a
    /// page past the end.
    pub async fn list(&self, query: &str) -> Result<super::RestResponse, RestError> {
        query::list(self, query).await
    }

    /// `GET /mc/v2/{base}/{id}`.
    ///
    /// # Errors
    ///
    /// `rest_post_invalid_id` (404) when there is no such post of this type, and WordPress's
    /// errors for a context, a password or a post the user may not read.
    pub async fn get(&self, id: i64, query: &str) -> Result<super::RestResponse, RestError> {
        query::get(self, id, query).await
    }

    /// `POST /mc/v2/{base}`: creates a post from `params` (the body, over the query string).
    ///
    /// # Errors
    ///
    /// WordPress's errors for a bad parameter or a missing capability, and
    /// `rest_content_too_large`.
    pub async fn create(&self, params: &Params) -> Result<super::RestResponse, RestError> {
        write::create(self, params).await
    }

    /// `POST`, `PUT` or `PATCH /mc/v2/{base}/{id}`: updates the post from `params`. With
    /// `if_unmodified_since` (the header's value), the update is made only if the post has not
    /// changed since then; a value that is not an HTTP date is ignored (RFC 9110, section
    /// 13.1.4), and the update is made without the check.
    ///
    /// # Errors
    ///
    /// As [`create`](Self::create), `rest_post_invalid_id`, and `rest_post_conflict` (412).
    pub async fn update(
        &self,
        id: i64,
        params: &Params,
        if_unmodified_since: Option<&str>,
    ) -> Result<super::RestResponse, RestError> {
        write::update(self, id, params, if_unmodified_since).await
    }

    /// `DELETE /mc/v2/{base}/{id}`: trashes the post, or deletes it with `force`.
    ///
    /// # Errors
    ///
    /// `rest_post_invalid_id`, `rest_cannot_delete` and `rest_already_trashed` (410).
    pub async fn delete(&self, id: i64, params: &Params) -> Result<super::RestResponse, RestError> {
        write::delete(self, id, params).await
    }

    /// Post `id`, read again, as the edit context shows it, with HTTP `status`: what a write
    /// answers with.
    pub(crate) async fn edit_response(
        &self,
        id: i64,
        status: u16,
    ) -> Result<super::RestResponse, RestError> {
        let site = Site::load(self.db).await?;
        write::respond(self, &site, id, status).await
    }

    /// Post `id` if it is of this controller's type, or `rest_post_invalid_id` (404).
    pub(crate) async fn find(&self, id: i64) -> Result<Post, RestError> {
        match Post::query().find(self.db, id).await {
            Ok(Some(post)) if post.post_type == self.post_type.name => Ok(post),
            Ok(_) => Err(invalid_id()),
            Err(e) => Err(database_error(&e)),
        }
    }

    /// The status `post` had before it was trashed, for a trashed post.
    pub(crate) async fn trash_status(&self, post: &Post) -> Result<Option<PostStatus>, RestError> {
        if post.status != PostStatus::Trash {
            return Ok(None);
        }
        match get_post_meta(self.db, post.id, "_wp_trash_meta_status").await {
            Ok(Some(Value::String(s))) => Ok(s.parse().ok()),
            Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(None),
            Err(MetaError::Database(e)) => Err(database_error(&e)),
        }
    }

    /// Whether the user may do meta capability `cap` on `post`, with its trash status and the
    /// site's special pages.
    pub(crate) fn can_on(
        &self,
        cap: &str,
        post: &Post,
        trash: Option<PostStatus>,
        site: &Site,
    ) -> bool {
        // A parent read up an `inherit` chain, or the post media is attached to, may be of
        // another type: it takes its own type's names, from the registry.
        let other_type;
        let post_type_caps = if post.post_type == self.post_type.name {
            Some(&self.post_type.caps)
        } else {
            other_type = self.post_types.registered(&post.post_type);
            other_type.as_ref().map(|t| &t.caps)
        };
        let context = PostContext {
            post,
            trash_meta_status: trash,
            parent: None,
            site_pages: Some(site.pages),
            post_type_caps,
        };
        can(self.user, cap, Some(&Object::PostWithContext(context)))
    }

    /// Whether the user may read `post`, as `check_read_permission`: a published post, or one
    /// `read_post` allows. An `inherit` post (an attachment, a revision) is readable when its
    /// parent is, checked the same way up the chain, or when it has no parent (or the parent is
    /// gone), as WordPress decides.
    async fn can_read(
        &self,
        post: &Post,
        trash: Option<PostStatus>,
        site: &Site,
    ) -> Result<bool, RestError> {
        /// How far up a chain of `inherit` posts is followed; a longer chain, or a loop, is
        /// refused.
        const MAX_DEPTH: usize = 16;
        let mut current = post.clone();
        let mut trash = trash;
        for _ in 0..MAX_DEPTH {
            if current.status == PostStatus::Publish
                || self.can_on("read_post", &current, trash, site)
            {
                return Ok(true);
            }
            if current.status != PostStatus::Inherit {
                return Ok(false);
            }
            let Some(parent_id) = current.parent_id.filter(|p| *p > 0 && *p != current.id) else {
                return Ok(true);
            };
            match Post::query().find(self.db, parent_id).await {
                Ok(Some(parent)) => {
                    trash = self.trash_status(&parent).await?;
                    current = parent;
                }
                Ok(None) => return Ok(true),
                Err(e) => return Err(database_error(&e)),
            }
        }
        Ok(false)
    }

    /// Whether the user holds primitive capability `cap`.
    pub(crate) fn has(&self, cap: &str) -> bool {
        has_cap(self.user, cap)
    }

    /// WordPress's `rest_authorization_required_code`: 401 for a visitor, 403 for a user.
    fn auth_status(&self) -> u16 {
        authorization_status(self.user)
    }

    /// An error with the status `rest_authorization_required_code` gives.
    pub(crate) fn forbidden(&self, code: &'static str, message: &'static str) -> RestError {
        RestError::new(code, message, self.auth_status())
    }
}

/// `rest_post_invalid_id`, 404.
pub(crate) fn invalid_id() -> RestError {
    RestError::new("rest_post_invalid_id", "Invalid post ID.", 404)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_types_shown_in_rest_are_served() {
        let types = PostTypes::new();
        types.register(PostType {
            name: "book".into(),
            rest_base: "books".into(),
            hierarchical: false,
            show_in_rest: false,
            supports: Supports::ALL,
            taxonomies: Vec::new(),
            caps: PostTypeCaps::for_capability_type("post"),
        });
        assert!(types.by_rest_base("books").is_none());
        assert_eq!(
            types.by_rest_base("pages").map(|t| t.name),
            Some("page".into())
        );
        let routes = RestRoutes::new();
        types.register_routes(&routes);
        let paths: Vec<String> = routes.routes().into_iter().map(|r| r.path).collect();
        assert!(paths.contains(&"/mc/v2/posts".to_owned()));
        assert!(paths.contains(&"/mc/v2/pages/(?P<id>[\\d]+)".to_owned()));
        assert!(!paths.iter().any(|p| p.contains("books")));

        // Read first: the read guard must be gone before `register` takes the write lock.
        let book = types
            .read()
            .iter()
            .find(|t| t.name == "book")
            .cloned()
            .unwrap();
        types.register(PostType {
            show_in_rest: true,
            ..book
        });
        types.register_routes(&routes);
        assert!(routes.routes().iter().any(|r| r.path == "/mc/v2/books"));
    }

    #[test]
    fn the_item_route_takes_every_method() {
        let [collection, item] = route_specs(&PostType::post());
        assert_eq!(collection.methods(), ["GET", "POST"]);
        assert_eq!(item.methods(), ["GET", "POST", "PUT", "PATCH", "DELETE"]);
    }
}
