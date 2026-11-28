//! The server side of the post editor's boxes: Preview, Revisions, the Permalink line and the
//! defaults of a new post. Ignite's form is generic, so `assets/editor/post-tools.js` makes the
//! boxes from what these routes answer (the rules are in `mission_control_core::admin::post_tools`).
//!
//! - `GET /mc-admin/admin-ajax.php?action=mc-editor-context&post_type=<type>[&post=<id>]`:
//!   JSON for the signed-in user who may open the screen: `user` (id and display name),
//!   `defaults` (a new post: the field groups' default values), and for a post `post`: its
//!   `status`, `preview_url` (a draft or pending post of a viewable type), `permalink_html`
//!   (`get_sample_permalink_html`, a viewable type) and `revisions` (a type with `revisions`).
//! - `GET /mc-admin/admin-ajax.php?action=get-revision&post=<id>&revision=<id>`: one revision's
//!   title, content and excerpt, for the read-only view.
//! - `POST /mc-admin/admin-ajax.php?action=sample-permalink` (`post_id`, `new_slug`,
//!   `new_title`, and the session's CSRF token): WordPress's `wp_ajax_sample-permalink`: the
//!   Permalink line as it reads with the new slug. Nothing is saved; the slug field of the
//!   form carries the slug to the next save, as `post.js` does.
//! - `GET /<any>?p=<id>&preview=true` on the public site: see [`may_preview`].
//!
//! Every route needs a signed-in user who may edit the post (`edit_post`, Task A1), as the edit
//! screen itself does; any other request goes on to the routes behind these.

use std::sync::Arc;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::post_tools::{
    SiteLinks, new_post_defaults, preview_link, revision_view, revisions, sample_permalink,
    sample_permalink_html, view_link,
};
use mission_control_core::admin::{PostScreen, authorize_post_screen};
use mission_control_core::content::{Post, PostStatus};
use mission_control_core::types::{PostTypeDef, Registry, Support};
use mission_control_core::users::profile::display_names;
use mission_control_core::users::{UserCaps, has_cap};
use orbit_orm::Model;
use rocket::form::{Form, FromForm};
use rocket::http::Status;
use rocket::request::{FromRequest, Outcome};
use rocket::response::content::{RawHtml, RawJson};
use rocket::{Request, Route, State};
use serde_json::{Value, json};

use super::ADMIN_PATH;
use super::locks::{App, editable};
use super::media::token_matches;

/// The rank of these routes: before the lock routes (-22) and the media library's
/// `admin-ajax.php` (-21), which answer other actions.
const RANK: isize = -23;

/// The routes, at [`RANK`].
pub(super) fn routes() -> Vec<Route> {
    let mut routes = rocket::routes![read_action, sample_permalink_action];
    for route in &mut routes {
        route.rank = RANK;
    }
    routes
}

/// Whether the signed-in `user` may see a preview of post `post_id`: the post exists, its type
/// has public pages, and the user may edit it (WordPress shows a preview to the user who can
/// `edit_post`). The public site calls it for `?p=<id>&preview=true`.
pub(crate) async fn may_preview(app: &App, user: &AdminUser, post_id: i64) -> bool {
    let post = match Post::query().find(&*app.db, post_id).await {
        Ok(Some(post)) => post,
        Ok(None) => return false,
        Err(e) => {
            log::error!("Could not read post {post_id} for its preview: {e}");
            return false;
        }
    };
    match editable(app, user, &post.post_type, &post_id.to_string()).await {
        Some(post) => viewable(&post.def),
        None => false,
    }
}

/// Whether the type's posts have pages on the site (`is_post_type_viewable`): `post` and
/// `page`, and a type that is publicly queryable.
fn viewable(def: &PostTypeDef) -> bool {
    matches!(def.slug.as_str(), "post" | "page") || def.effective_publicly_queryable()
}

/// The actions answered by the read route (`GET admin-ajax.php?action=...`): any other action
/// forwards.
struct ReadAction(&'static str);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for ReadAction {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        match request.query_value::<&str>("action").and_then(Result::ok) {
            Some("mc-editor-context") => Outcome::Success(Self("mc-editor-context")),
            Some("get-revision") => Outcome::Success(Self("get-revision")),
            _ => Outcome::Forward(Status::NotFound),
        }
    }
}

/// The capabilities of the signed-in user, or `None` (logged) when they cannot be read.
async fn caps_of(app: &App, user: &AdminUser) -> Option<UserCaps> {
    match app.user_roles.roles(&app.db, user.user_id()).await {
        Ok(assignment) => Some(assignment.user_caps(user.user_id())),
        Err(e) => {
            log::error!("Could not read the roles of user {}: {e}", user.user_id());
            None
        }
    }
}

fn answer(status: Status, body: Value) -> (Status, RawJson<String>) {
    (status, RawJson(body.to_string()))
}

fn refused() -> (Status, RawJson<String>) {
    answer(Status::Forbidden, json!({"error": "forbidden"}))
}

fn failed() -> (Status, RawJson<String>) {
    answer(Status::InternalServerError, json!({"error": "failed"}))
}

/// `GET admin-ajax.php`: `action=mc-editor-context` and `action=get-revision`.
#[rocket::get("/admin-ajax.php?<post_type>&<post>&<revision>")]
async fn read_action(
    action: ReadAction,
    post_type: Option<&str>,
    post: Option<i64>,
    revision: Option<i64>,
    user: Option<AdminUser>,
    app: App,
    registry: &State<Arc<Registry>>,
) -> Result<RawJson<String>, (Status, RawJson<String>)> {
    let Some(user) = user else {
        return Err(answer(Status::Unauthorized, json!({"error": "signed out"})));
    };
    let db = &*app.db;
    if action.0 == "get-revision" {
        let (Some(post_id), Some(revision_id)) = (post, revision) else {
            return Err(answer(Status::BadRequest, json!({"error": "bad request"})));
        };
        let Some(post) = Post::query()
            .find(db, post_id)
            .await
            .map_err(|_| failed())?
        else {
            return Err(refused());
        };
        if editable(&app, &user, &post.post_type, &post_id.to_string())
            .await
            .is_none()
        {
            return Err(refused());
        }
        return match revision_view(db, post_id, revision_id).await {
            Ok(Some(view)) => Ok(RawJson(view.to_string())),
            Ok(None) => Err(answer(Status::NotFound, json!({"error": "not found"}))),
            Err(e) => {
                log::error!("Could not read revision {revision_id} of post {post_id}: {e}");
                Err(failed())
            }
        };
    }

    let Some(def) = post_type.and_then(|slug| app.resources.post_type(slug)) else {
        return Err(answer(
            Status::NotFound,
            json!({"error": "unknown post type"}),
        ));
    };
    let Some(caps) = caps_of(&app, &user).await else {
        return Err(failed());
    };
    let screen = match post {
        Some(id) => PostScreen::Edit(id),
        None => PostScreen::New,
    };
    match authorize_post_screen(db, &caps, &def, screen).await {
        Ok(None) => {}
        Ok(Some(_)) => return Err(refused()),
        Err(e) => {
            log::error!("Could not authorize the editor context: {e}");
            return Err(failed());
        }
    }
    let names = display_names(db, &[user.user_id()])
        .await
        .map_err(|_| failed())?;
    let name = names
        .get(&user.user_id())
        .cloned()
        .unwrap_or_else(|| user.name().to_owned());
    let mut context = json!({
        "user": {"id": user.user_id(), "name": name},
        "post_type": def.slug,
        "view_item": def.labels.view_item.clone().unwrap_or_else(|| {
            format!("View {}", def.labels.singular_name)
        }),
    });
    let Some(id) = post else {
        context["defaults"] = json!(new_post_defaults(registry, &def));
        return Ok(RawJson(context.to_string()));
    };
    let Some(post) = Post::query()
        .find(db, id)
        .await
        .map_err(|_| failed())?
        .filter(|p| p.post_type == def.slug)
    else {
        return Err(answer(Status::NotFound, json!({"error": "not found"})));
    };
    let site = SiteLinks::load(db).await.map_err(|e| {
        log::error!("Could not read the site's links: {e}");
        failed()
    })?;
    let mut details = json!({"id": post.id, "status": post.status.as_str()});
    if viewable(&def) && post.status != PostStatus::AutoDraft {
        let internal = |e: orbit_orm::Error| {
            log::error!("Could not make the links of post {}: {e}", post.id);
            failed()
        };
        if matches!(post.status, PostStatus::Draft | PostStatus::Pending) {
            details["preview_url"] = json!(preview_link(db, &site, &post).await.map_err(internal)?);
        }
        let sample = sample_permalink(db, &site, &post, def.hierarchical, None, None)
            .await
            .map_err(internal)?;
        let link = view_link(db, &site, &post, &sample)
            .await
            .map_err(internal)?;
        // The button that changes plain permalinks, for a user who manages options.
        let change = (site.structure.is_plain() && has_cap(&caps, "manage_options"))
            .then(|| format!("{ADMIN_PATH}/options-permalink"));
        details["permalink_html"] = json!(sample_permalink_html(
            &sample,
            Some(&link),
            post.id,
            change.as_deref()
        ));
    }
    if def.supports(Support::Revisions) {
        let items = revisions(db, post.id).await.map_err(|_| failed())?;
        details["revisions"] = Value::Array(
            items
                .iter()
                .map(|r| json!({"id": r.id, "author": r.author, "ago": r.ago, "date": r.date}))
                .collect(),
        );
    }
    context["post"] = details;
    Ok(RawJson(context.to_string()))
}

/// The slug action of `admin-ajax.php`; any other action forwards.
struct SlugAction;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for SlugAction {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        match request.query_value::<&str>("action").and_then(Result::ok) {
            Some("sample-permalink") => Outcome::Success(Self),
            _ => Outcome::Forward(Status::NotFound),
        }
    }
}

/// What the slug action reads from the form, as `wp_ajax_sample_permalink` does.
#[derive(FromForm)]
struct SlugForm {
    post_id: Option<i64>,
    new_slug: Option<String>,
    new_title: Option<String>,
    #[field(name = "_token")]
    token: Option<String>,
}

/// `POST admin-ajax.php?action=sample-permalink`: the Permalink line for the new slug. WordPress
/// answers an unspecified post with an empty body, and a post the user may not edit with `-1`.
#[rocket::post("/admin-ajax.php", data = "<form>")]
async fn sample_permalink_action(
    _action: SlugAction,
    form: Form<SlugForm>,
    user: Option<AdminUser>,
    token: CsrfToken,
    app: App,
) -> Result<RawHtml<String>, (Status, RawHtml<String>)> {
    let Some(user) = user else {
        return Err((Status::Unauthorized, RawHtml("-1".to_owned())));
    };
    if !token_matches(&token, form.token.as_deref()) {
        return Err((Status::new(419), RawHtml("-1".to_owned())));
    }
    let Some(post_id) = form.post_id.filter(|id| *id > 0) else {
        return Ok(RawHtml(String::new()));
    };
    let db = &*app.db;
    let broken = || (Status::InternalServerError, RawHtml("0".to_owned()));
    let Some(post) = Post::query()
        .find(db, post_id)
        .await
        .map_err(|_| broken())?
    else {
        return Err((Status::Forbidden, RawHtml("-1".to_owned())));
    };
    let Some(editing) = editable(&app, &user, &post.post_type, &post_id.to_string()).await else {
        return Err((Status::Forbidden, RawHtml("-1".to_owned())));
    };
    let site = SiteLinks::load(db).await.map_err(|_| broken())?;
    let sample = sample_permalink(
        db,
        &site,
        &post,
        editing.def.hierarchical,
        form.new_title.as_deref(),
        form.new_slug.as_deref(),
    )
    .await
    .map_err(|e| {
        log::error!("Could not make the sample permalink of post {post_id}: {e}");
        broken()
    })?;
    let link = view_link(db, &site, &post, &sample)
        .await
        .map_err(|_| broken())?;
    Ok(RawHtml(sample_permalink_html(
        &sample,
        Some(&link),
        post_id,
        None,
    )))
}
