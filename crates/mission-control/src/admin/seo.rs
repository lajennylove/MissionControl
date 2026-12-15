//! The SEO parts of the admin that are not Ignite's generic screens (see
//! `mission_control_core::seo`):
//!
//! - **The live preview** of the schema editor: `POST /mc-admin/admin-ajax?action=mc-schema-preview`
//!   (`schemas_form`, the form's schema inputs as the browser sends them
//!   (`field_mc_seo_schemas[0][type]=faq&...`), which are built into the field's value as the
//!   panel builds it on a save; `post_type` and `post` for a post, `taxonomy` and `term` for a
//!   term, `title`, and the session's CSRF token) answers `{"schemas": [...]}`, the JSON-LD the
//!   front end would print. The user must be able to edit the post, or the term's taxonomy.
//! - **The preview's script** ([`SeoViews`]): a page that has the schemas field gets
//!   `schema-preview.js`, which shows the preview box under it and refreshes it on each edit.
//!   It adds nothing to a page without the field.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::ignite_core::FormInput;
use ignite_panel::ignite_core::structure::structured_input;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::{PostScreen, authorize_post_screen};
use mission_control_core::seo::preview::{Target, preview};
use mission_control_core::seo::schema::SCHEMAS_FIELD_KEY;
use mission_control_core::seo::{SCHEMAS_META, SchemaRow};
use mission_control_core::types::PostTypeResources;
use mission_control_core::types::Registry;
use mission_control_core::users::can;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::form::{Form, FromForm};
use rocket::http::{ContentType, Method, Status};
use rocket::request::{FromRequest, Outcome};
use rocket::response::content::RawJson;
use rocket::{Request, Response, Route, State};
use serde_json::{Value, json};

use super::ADMIN_SEGMENT;
use super::locks::App;
use super::media::token_matches;
use crate::editor::{INCLUDES_PATH, editor_version};

/// The rank of the preview route, before the post tools' (-23).
const RANK: isize = -24;

/// The routes, at [`RANK`].
pub(super) fn routes() -> Vec<Route> {
    // The same path and method as the preview, so they need their own ranks; each guard
    // forwards the other's action.
    let mut routes = rocket::routes![schema_preview, google_callback];
    for route in &mut routes {
        route.rank = RANK;
    }
    let mut check = rocket::routes![seo_check];
    for route in &mut check {
        route.rank = RANK - 1;
    }
    routes.extend(check);
    routes
}

/// The preview action of `admin-ajax`; any other action forwards.
struct PreviewAction;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for PreviewAction {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        match request.query_value::<&str>("action").and_then(Result::ok) {
            Some("mc-schema-preview") => Outcome::Success(Self),
            _ => Outcome::Forward(Status::NotFound),
        }
    }
}

/// What the preview reads from the form.
#[derive(FromForm)]
struct PreviewForm {
    schemas_form: Option<String>,
    post_type: Option<String>,
    post: Option<i64>,
    title: Option<String>,
    taxonomy: Option<String>,
    term: Option<i64>,
    #[field(name = "_token")]
    token: Option<String>,
}

fn answer(status: Status, body: Value) -> (Status, RawJson<String>) {
    (status, RawJson(body.to_string()))
}

/// `POST admin-ajax?action=mc-schema-preview`.
#[rocket::post("/admin-ajax", data = "<form>")]
async fn schema_preview(
    _action: PreviewAction,
    form: Form<PreviewForm>,
    user: Option<AdminUser>,
    token: CsrfToken,
    app: App,
    registry: &State<Arc<Registry>>,
) -> Result<RawJson<String>, (Status, RawJson<String>)> {
    let Some(user) = user else {
        return Err(answer(Status::Unauthorized, json!({"error": "signed out"})));
    };
    if !token_matches(&token, form.token.as_deref()) {
        return Err(answer(Status::new(419), json!({"error": "expired"})));
    }
    let failed = || answer(Status::InternalServerError, json!({"error": "failed"}));
    let refused = || answer(Status::Forbidden, json!({"error": "forbidden"}));
    let db = &*app.db;
    let Some(caps) = super::post_tools::caps_of(&app, &user).await else {
        return Err(failed());
    };
    let target = if let Some(slug) = form.post_type.as_deref() {
        let Some(def) = app.resources.post_type(slug) else {
            return Err(answer(
                Status::NotFound,
                json!({"error": "unknown post type"}),
            ));
        };
        let screen = match form.post {
            Some(id) => PostScreen::Edit(id),
            None => PostScreen::New,
        };
        match authorize_post_screen(db, &caps, &def, screen).await {
            Ok(None) => {}
            Ok(Some(_)) => return Err(refused()),
            Err(e) => {
                log::error!("Could not authorize the schema preview: {e}");
                return Err(failed());
            }
        }
        Target::Post {
            id: form.post,
            post_type: slug.to_owned(),
            title: form.title.clone(),
        }
    } else if let (Some(taxonomy), Some(term_id)) = (form.taxonomy.as_deref(), form.term) {
        let edit_terms = registry.taxonomy(taxonomy).map_or_else(
            || "manage_categories".to_owned(),
            |def| def.caps().edit_terms,
        );
        if !can(&caps, &edit_terms, None) {
            return Err(refused());
        }
        Target::Term {
            term_id,
            taxonomy: taxonomy.to_owned(),
        }
    } else {
        // A term that is not saved yet has no page to preview for.
        return Ok(RawJson(json!({"schemas": []}).to_string()));
    };
    let rows = SchemaRow::from_value(&Value::String(schemas_value(
        form.schemas_form.as_deref().unwrap_or_default(),
    )));
    match preview(db, Some(registry), &target, &rows).await {
        Ok(schemas) => Ok(RawJson(json!({"schemas": schemas}).to_string())),
        Err(e) => {
            log::error!("Could not preview the schemas ({SCHEMAS_META}): {e}");
            Err(failed())
        }
    }
}

/// `GET seo-google/callback?code=&state=`: Google sends the admin back here with the code of the
/// connection. The state must be the one the screen started, and the admin must be signed in.
#[rocket::get("/seo-google/callback?<code>&<state>")]
async fn google_callback(
    user: Option<AdminUser>,
    app: App,
    code: Option<&str>,
    state: Option<&str>,
) -> (Status, String) {
    if user.is_none() {
        return (
            Status::Unauthorized,
            "Sign in to connect Google.".to_owned(),
        );
    }
    let (Some(code), Some(state)) = (code, state) else {
        return (
            Status::BadRequest,
            "Google did not send a code and a state.".to_owned(),
        );
    };
    let db = &*app.db;
    let site_secret = std::env::var("IGNITE_SECRET_KEY").unwrap_or_default();
    let config = match mission_control_core::seo::google::config(db, &site_secret).await {
        Ok(config) => config,
        Err(e) => {
            log::error!("The Google settings could not be read: {e}");
            return (
                Status::InternalServerError,
                "The connection failed.".to_owned(),
            );
        }
    };
    let redirect =
        match mission_control_core::seo::google::redirect_uri(db, &format!("/{ADMIN_SEGMENT}"))
            .await
        {
            Ok(redirect) => redirect,
            Err(e) => {
                log::error!("The Google callback address could not be read: {e}");
                return (
                    Status::InternalServerError,
                    "The connection failed.".to_owned(),
                );
            }
        };
    match mission_control_core::seo::google::finish(db, &config, code, state, &redirect).await {
        Ok(()) => (
            Status::Ok,
            "Google is connected. You can close this page.".to_owned(),
        ),
        Err(message) => (Status::BadRequest, message),
    }
}

/// The SEO check action of `admin-ajax` (the post editor's redirect warning and suggestions).
struct CheckAction;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for CheckAction {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        match request.query_value::<&str>("action").and_then(Result::ok) {
            Some("mc-seo-check") => Outcome::Success(Self),
            _ => Outcome::Forward(Status::NotFound),
        }
    }
}

/// What the check reads from the editor.
#[derive(FromForm)]
struct CheckForm {
    post_type: Option<String>,
    post: Option<i64>,
    title: Option<String>,
    #[field(name = "field_mc_seo_title")]
    seo_title: Option<String>,
    #[field(name = "field_mc_seo_description")]
    description: Option<String>,
    content: Option<String>,
    #[field(name = "_token")]
    token: Option<String>,
}

/// `POST admin-ajax?action=mc-seo-check`: the warning and the suggestions for the post in the
/// editor. The post's type decides whether the user may edit it, as the preview does.
#[rocket::post("/admin-ajax", data = "<form>")]
async fn seo_check(
    _action: CheckAction,
    form: Form<CheckForm>,
    user: Option<AdminUser>,
    token: CsrfToken,
    app: App,
) -> Result<RawJson<String>, (Status, RawJson<String>)> {
    let Some(user) = user else {
        return Err(answer(Status::Unauthorized, json!({"error": "signed out"})));
    };
    if !token_matches(&token, form.token.as_deref()) {
        return Err(answer(Status::new(419), json!({"error": "expired"})));
    }
    let failed = || answer(Status::InternalServerError, json!({"error": "failed"}));
    let db = &*app.db;
    let Some(slug) = form.post_type.as_deref() else {
        return Err(answer(Status::BadRequest, json!({"error": "no post type"})));
    };
    let Some(caps) = super::post_tools::caps_of(&app, &user).await else {
        return Err(failed());
    };
    let Some(def) = app.resources.post_type(slug) else {
        return Err(answer(
            Status::NotFound,
            json!({"error": "unknown post type"}),
        ));
    };
    let screen = match form.post {
        Some(id) => PostScreen::Edit(id),
        None => PostScreen::New,
    };
    match authorize_post_screen(db, &caps, &def, screen).await {
        Ok(None) => {}
        Ok(Some(_)) => return Err(answer(Status::Forbidden, json!({"error": "forbidden"}))),
        Err(e) => {
            log::error!("Could not authorize the SEO check: {e}");
            return Err(failed());
        }
    }
    let check = mission_control_core::seo::editor_check::check(
        db,
        form.post,
        form.content.as_deref().unwrap_or_default(),
    )
    .await
    .map_err(|e| {
        log::error!("Could not check the post for SEO: {e}");
        failed()
    })?;
    let suggestions: Vec<Value> = check
        .suggestions
        .iter()
        .map(|s| json!({"title": s.title, "url": s.url, "mentions": s.mentions}))
        .collect();
    // SEO alerts, reading (a): the problems this form adds since the post's last save.
    let problems = mission_control_core::seo::editor_check::new_problems(
        db,
        form.post,
        &mission_control_core::seo::editor_check::Draft {
            title: form.title.as_deref().unwrap_or_default(),
            seo_title: form.seo_title.as_deref().unwrap_or_default(),
            description: form.description.as_deref().unwrap_or_default(),
            content: form.content.as_deref().unwrap_or_default(),
        },
    )
    .await
    .map_err(|e| {
        log::error!("Could not check the post's new problems: {e}");
        failed()
    })?;
    Ok(RawJson(
        json!({"redirect": check.redirect, "suggestions": suggestions, "problems": problems})
            .to_string(),
    ))
}

/// The value of the schemas field as the panel builds it on a save, from the form's inputs
/// (`field_mc_seo_schemas[0][type]=faq&...`): JSON text, empty when there is no row.
fn schemas_value(encoded: &str) -> String {
    let values: HashMap<String, String> = encoded
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect();
    let fields = mission_control_core::seo::terms::fields();
    let input = structured_input(&fields, &FormInput::new(values));
    input
        .get(SCHEMAS_FIELD_KEY)
        .map(str::to_owned)
        .unwrap_or_default()
}

/// A urlencoded form value: `+` is a space and `%XX` a byte.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Adds the schema preview's script to the pages that have the schemas field. See the
/// [module](self).
pub(crate) struct SeoViews;

/// The script tag of `file` under the editor's includes.
fn script(file: &str) -> String {
    format!(
        "<script src=\"{INCLUDES_PATH}/js/{file}?ver={}\" defer></script>",
        editor_version()
    )
}

#[rocket::async_trait]
impl Fairing for SeoViews {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control structured fields",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        if !matches!(request.method(), Method::Get | Method::Post)
            || response.content_type() != Some(ContentType::HTML)
            || request.uri().path().segments().next() != Some(ADMIN_SEGMENT)
        {
            return;
        }
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        // The check asks about a post type, so only a post type's screens load it; a taxonomy's
        // term screens (`/mc-admin/genre/new`) have the same address shape but no post to check.
        let post_screen = request
            .uri()
            .path()
            .segments()
            .nth(1)
            .zip(request.rocket().state::<Arc<PostTypeResources>>())
            .is_some_and(|(slug, resources)| resources.post_type(slug).is_some());
        let html = with_scripts(&html, post_screen);
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}

/// `html` with the preview's script, before `</body>`, when it has the schemas field, and the
/// editor's SEO check too when `post_screen` (the page is a post type's screen).
pub(crate) fn with_scripts(html: &str, post_screen: bool) -> String {
    if !html.contains("data-ignite-field=\"field_mc_seo_schemas\"")
        || html.contains("/js/schema-preview.js")
    {
        return html.to_owned();
    }
    let mut tags = script("schema-preview.js");
    if post_screen {
        tags.push_str(&script("seo-check.js"));
    }
    match html.rfind("</body>") {
        Some(at) => {
            let mut out = String::with_capacity(html.len() + tags.len());
            out.push_str(&html[..at]);
            out.push_str(&tags);
            out.push_str(&html[at..]);
            out
        }
        None => html.to_owned(),
    }
}
