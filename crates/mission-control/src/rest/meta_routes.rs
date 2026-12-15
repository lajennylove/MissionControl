//! The routes of the types, taxonomies, statuses and settings controllers:
//! `/mc-json/mc/v2/types`, `/types/{type}`, `/taxonomies`, `/taxonomies/{taxonomy}`, `/statuses`,
//! `/statuses/{status}` and `/settings`, over the core's [`MetaRoutesController`] and
//! [`SettingsController`].
//!
//! The paths are fixed, so these routes rank before the posts and terms routes, whose
//! `rest_base` segment would also match them. A name that is not WordPress's `[\w-]+` forwards,
//! and ends at the REST catch-all's `rest_no_route`; so does any method the controller does not
//! take. Settings bodies are read as [`super::request`] reads them.

use std::sync::Arc;

use mission_control_core::rest::KsesLimiter;
use mission_control_core::rest::meta_routes::MetaRoutesController;
use mission_control_core::rest::posts::PostTypes;
use mission_control_core::rest::seo_redirects::SeoRedirectsController;
use mission_control_core::rest::seo_schemas::SeoSchemasController;
use mission_control_core::rest::seo_settings::SeoSettingsController;
use mission_control_core::rest::seo_texts::SeoTextsController;
use mission_control_core::rest::settings::{Settings, SettingsController};
use mission_control_core::rest::terms::Taxonomies;
use mission_control_core::users::UserCaps;
use orbit_orm::Database;
use rocket::data::Limits;
use rocket::http::uri::Origin;
use rocket::http::{ContentType, Status};
use rocket::request::{FromParam, FromRequest, Outcome};
use rocket::{Data, Request, Route};

use super::auth::RestAuth;
use super::request::{Reply, query_of, write_params};

/// A name in a path, as WordPress's `(?P<type>[\w-]+)`: ASCII letters, digits, `_` and `-`.
/// Anything else forwards.
pub(crate) struct Name<'a>(pub(crate) &'a str);

impl<'a> FromParam<'a> for Name<'a> {
    type Error = ();

    fn from_param(param: &'a str) -> Result<Self, ()> {
        if !param.is_empty()
            && param
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            Ok(Self(param))
        } else {
            Err(())
        }
    }
}

/// What every route here needs from the app.
struct App<'r> {
    db: &'r Database,
    post_types: &'r PostTypes,
    taxonomies: &'r Taxonomies,
    settings: &'r Settings,
    kses: &'r KsesLimiter,
}

#[rocket::async_trait]
impl<'r> FromRequest<'r> for App<'r> {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let rocket = request.rocket();
        match (
            rocket.state::<Arc<Database>>(),
            rocket.state::<Arc<PostTypes>>(),
            rocket.state::<Arc<Taxonomies>>(),
            rocket.state::<Arc<Settings>>(),
            rocket.state::<Arc<KsesLimiter>>(),
        ) {
            (Some(db), Some(post_types), Some(taxonomies), Some(settings), Some(kses)) => {
                Outcome::Success(Self {
                    db,
                    post_types,
                    taxonomies,
                    settings,
                    kses,
                })
            }
            _ => {
                log::error!(
                    "The types, taxonomies, statuses and settings routes ran before the app was ready"
                );
                Outcome::Error((Status::InternalServerError, ()))
            }
        }
    }
}

impl App<'_> {
    /// The types, taxonomies and statuses controller, run as the user with `caps`.
    fn controller<'a>(&'a self, caps: &'a UserCaps) -> MetaRoutesController<'a> {
        MetaRoutesController {
            db: self.db,
            post_types: self.post_types,
            taxonomies: self.taxonomies,
            user: caps,
        }
    }

    /// The SEO texts controller, run as the user with `caps`.
    fn seo_texts<'a>(&'a self, caps: &'a UserCaps) -> SeoTextsController<'a> {
        SeoTextsController {
            db: self.db,
            user: caps,
            admin_path: crate::admin::ADMIN_PATH,
        }
    }

    /// The redirect rules controller, run as the user with `caps`.
    fn seo_redirects<'a>(&'a self, caps: &'a UserCaps) -> SeoRedirectsController<'a> {
        SeoRedirectsController {
            db: self.db,
            user: caps,
        }
    }

    /// The post schemas controller, run as the user with `caps`.
    fn seo_schemas<'a>(&'a self, caps: &'a UserCaps) -> SeoSchemasController<'a> {
        SeoSchemasController {
            db: self.db,
            user: caps,
        }
    }

    /// The SEO titles and sitemaps controller, run as the user with `caps`.
    fn seo_settings<'a>(&'a self, caps: &'a UserCaps) -> SeoSettingsController<'a> {
        SeoSettingsController {
            db: self.db,
            user: caps,
        }
    }

    /// The settings controller, run as the user with `caps`.
    fn settings<'a>(&'a self, caps: &'a UserCaps) -> SettingsController<'a> {
        SettingsController {
            db: self.db,
            settings: self.settings,
            user: caps,
            kses: self.kses,
        }
    }
}

/// The routes, at `rank`: before the posts and terms routes.
pub(crate) fn routes(rank: isize) -> Vec<Route> {
    let mut routes = rocket::routes![
        types,
        post_type,
        taxonomies,
        taxonomy,
        statuses,
        status,
        settings_get,
        settings_post,
        settings_put,
        settings_patch,
        seo_llms_get,
        seo_llms_post,
        seo_llms_put,
        seo_robots_get,
        seo_robots_post,
        seo_robots_put,
        seo_redirects_index,
        seo_redirects_store,
        seo_redirects_destroy,
        seo_schemas_get,
        seo_schemas_post,
        seo_schemas_put,
        seo_titles_get,
        seo_titles_put,
        seo_sitemaps_get
    ];
    for route in &mut routes {
        route.rank = rank;
    }
    routes
}

#[rocket::get("/mc-json/mc/v2/types")]
async fn types(origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.controller(&caps).types(query_of(origin)).await)
}

#[rocket::get("/mc-json/mc/v2/types/<name>")]
async fn post_type(name: Name<'_>, origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(
        app.controller(&caps)
            .post_type(name.0, query_of(origin))
            .await,
    )
}

#[rocket::get("/mc-json/mc/v2/taxonomies")]
async fn taxonomies(origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.controller(&caps).taxonomies(query_of(origin)).await)
}

#[rocket::get("/mc-json/mc/v2/taxonomies/<name>")]
async fn taxonomy(name: Name<'_>, origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(
        app.controller(&caps)
            .taxonomy(name.0, query_of(origin))
            .await,
    )
}

#[rocket::get("/mc-json/mc/v2/statuses")]
async fn statuses(origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.controller(&caps).statuses(query_of(origin)).await)
}

#[rocket::get("/mc-json/mc/v2/statuses/<name>")]
async fn status(name: Name<'_>, origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.controller(&caps).status(name.0, query_of(origin)).await)
}

#[rocket::get("/mc-json/mc/v2/settings")]
async fn settings_get(origin: &Origin<'_>, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.settings(&caps).get(query_of(origin)).await)
}

/// A settings update by any of WordPress's editable methods.
async fn settings_update(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.settings(&caps).update(&params).await)
}

#[rocket::post("/mc-json/mc/v2/settings", data = "<data>")]
async fn settings_post(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    settings_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::get("/mc-json/mc/v2/seo/llms")]
async fn seo_llms_get(auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_texts(&caps).llms_get().await)
}

/// The llms.txt text's update, by POST or PUT.
async fn seo_llms_update(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.seo_texts(&caps).llms_update(&params).await)
}

#[rocket::post("/mc-json/mc/v2/seo/llms", data = "<data>")]
async fn seo_llms_post(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_llms_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::put("/mc-json/mc/v2/seo/llms", data = "<data>")]
async fn seo_llms_put(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_llms_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::get("/mc-json/mc/v2/seo/robots")]
async fn seo_robots_get(auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_texts(&caps).robots_get().await)
}

/// The robots.txt text's update, by POST or PUT.
async fn seo_robots_update(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.seo_texts(&caps).robots_update(&params).await)
}

#[rocket::post("/mc-json/mc/v2/seo/robots", data = "<data>")]
async fn seo_robots_post(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_robots_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::put("/mc-json/mc/v2/seo/robots", data = "<data>")]
async fn seo_robots_put(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_robots_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::get("/mc-json/mc/v2/seo/redirects")]
async fn seo_redirects_index(auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_redirects(&caps).list().await)
}

#[rocket::post("/mc-json/mc/v2/seo/redirects", data = "<data>")]
async fn seo_redirects_store(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.seo_redirects(&caps).create(&params).await)
}

#[rocket::delete("/mc-json/mc/v2/seo/redirects/<id>")]
async fn seo_redirects_destroy(id: i64, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_redirects(&caps).delete(id).await)
}

#[rocket::get("/mc-json/mc/v2/seo/titles")]
async fn seo_titles_get(auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_settings(&caps).titles().await)
}

#[rocket::put("/mc-json/mc/v2/seo/titles", data = "<data>")]
async fn seo_titles_put(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.seo_settings(&caps).update_titles(&params).await)
}

#[rocket::get("/mc-json/mc/v2/seo/sitemaps")]
async fn seo_sitemaps_get(auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_settings(&caps).sitemaps().await)
}

#[rocket::get("/mc-json/mc/v2/seo/posts/<id>/schemas")]
async fn seo_schemas_get(id: i64, auth: RestAuth, app: App<'_>) -> Reply {
    let caps = auth.caps();
    Reply(app.seo_schemas(&caps).get(id).await)
}

/// The post schemas' update, by POST or PUT.
async fn seo_schemas_update(
    id: i64,
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    let params = match write_params(&auth, origin, content_type, limits, data).await {
        Ok(params) => params,
        Err(e) => return Reply(Err(e)),
    };
    let caps = auth.caps();
    Reply(app.seo_schemas(&caps).update(id, &params).await)
}

#[rocket::post("/mc-json/mc/v2/seo/posts/<id>/schemas", data = "<data>")]
async fn seo_schemas_post(
    id: i64,
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_schemas_update(id, origin, content_type, limits, auth, app, data).await
}

#[rocket::put("/mc-json/mc/v2/seo/posts/<id>/schemas", data = "<data>")]
async fn seo_schemas_put(
    id: i64,
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    seo_schemas_update(id, origin, content_type, limits, auth, app, data).await
}

#[rocket::put("/mc-json/mc/v2/settings", data = "<data>")]
async fn settings_put(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    settings_update(origin, content_type, limits, auth, app, data).await
}

#[rocket::patch("/mc-json/mc/v2/settings", data = "<data>")]
async fn settings_patch(
    origin: &Origin<'_>,
    content_type: Option<&ContentType>,
    limits: &Limits,
    auth: RestAuth,
    app: App<'_>,
    data: Data<'_>,
) -> Reply {
    settings_update(origin, content_type, limits, auth, app, data).await
}
