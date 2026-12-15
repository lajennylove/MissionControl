//! The Plugins screen's install form and notices, and the upload route (WordPress's
//! `plugin-install.php?tab=upload`, `update.php?action=upload-plugin`), in both admin themes.
//! The list itself, its Activate, Deactivate and Delete actions and its settings link are an
//! Ignite resource (`mission_control_core::admin::plugins`).
//!
//! - **Install form:** above the list, for a user with `install_plugins`: a file field for the
//!   plugin zip, posting to `POST /mc-admin/plugins/install`. The route checks the form token
//!   and the capability, reads the zip and calls [`Plugins::install`], which checks it whole and
//!   unpacks it (inactive). The browser is sent back to the list (303) with the result in the
//!   query (`installed=<slug>` or `install_error=<message>`), shown as a notice.
//! - **Notices:** a plugin that failed and was deactivated has a notice
//!   ([`Plugins::notices`], WordPress's recovery mode message); it is shown above the list with a
//!   Dismiss button (`POST /mc-admin/plugins/dismiss`). Text is escaped as HTML.
//!
//! The fairing draws the form and the notices in the page's admin theme, as the theme browser
//! does: WordPress's markup and classes in the WordPress theme, Ignite's components in Ignite's.

use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::{ACTIVATE_PLUGINS, INSTALL_PLUGINS, PLUGINS};
use mission_control_core::plugins::Plugins;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::form::{Form, FromForm};
use rocket::fs::TempFile;
use rocket::http::{ContentType, Method, Status};
use rocket::response::Redirect;
use rocket::response::content::RawHtml;
use rocket::tokio::io::AsyncReadExt;
use rocket::{Request, Response, Route, State};

use super::media::{escape, token_matches};
use super::wordpress_theme::NAME as WORDPRESS;
use super::{ADMIN_PATH, error_page};

/// The rank of the routes: before Ignite's `/<slug>/<id>/...`.
const RANK: isize = -20;

fn plugins_url() -> String {
    format!("{ADMIN_PATH}/{PLUGINS}")
}

/// The largest zip the upload route reads: the app's `file` body limit, at least
/// [`crate::PROFILE_PICTURE_BODY_LIMIT`] (10 MiB). A larger zip gets the admin's 413 page.
const MAX_UPLOAD_BYTES: u64 = crate::PROFILE_PICTURE_BODY_LIMIT;

/// The upload form's field.
const ZIP_FIELD: &str = "pluginzip";

#[derive(FromForm)]
struct InstallForm<'r> {
    #[field(name = "_token")]
    token: Option<String>,
    #[field(name = "pluginzip")]
    zip: Option<TempFile<'r>>,
}

fn expired() -> (Status, RawHtml<String>) {
    (
        Status::new(419),
        error_page(
            "Error",
            None,
            "The link you followed has expired. Please try again.",
        ),
    )
}

/// `POST /mc-admin/plugins/install`: installs the uploaded zip (inactive) and goes back to the
/// list with the result.
#[rocket::post("/plugins/install", data = "<form>")]
async fn install(
    user: AdminUser,
    token: CsrfToken,
    plugins: &State<Arc<Plugins>>,
    form: Form<InstallForm<'_>>,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    if !token_matches(&token, form.token.as_deref()) {
        return Err(expired());
    }
    if !user.can(INSTALL_PLUGINS) {
        return Err((
            Status::Forbidden,
            error_page(
                "Error",
                None,
                "Sorry, you are not allowed to install plugins on this site.",
            ),
        ));
    }
    let back = |query: String| Redirect::to(format!("{}?{query}", plugins_url()));
    let Some(file) = form.zip.as_ref().filter(|file| file.len() > 0) else {
        return Ok(back(format!(
            "install_error={}",
            rocket::http::RawStr::new("Choose a plugin zip to upload.").percent_encode()
        )));
    };
    let mut bytes = Vec::new();
    let mut reader = file
        .open()
        .await
        .map_err(|_| {
            (
                Status::InternalServerError,
                error_page("Error", None, "The upload could not be read."),
            )
        })?
        .take(MAX_UPLOAD_BYTES + 1);
    if reader.read_to_end(&mut bytes).await.is_err() {
        return Err((
            Status::InternalServerError,
            error_page("Error", None, "The upload could not be read."),
        ));
    }
    Ok(match plugins.install(&bytes) {
        Ok(manifest) => back(format!("installed={}", manifest.slug)),
        Err(e) => back(format!(
            "install_error={}",
            rocket::http::RawStr::new(&e.to_string()).percent_encode()
        )),
    })
}

#[derive(FromForm)]
struct DismissForm {
    #[field(name = "_token")]
    token: Option<String>,
    slug: String,
}

/// `POST /mc-admin/plugins/dismiss`: removes a plugin's failure notice.
#[rocket::post("/plugins/dismiss", data = "<form>")]
async fn dismiss(
    user: AdminUser,
    token: CsrfToken,
    plugins: &State<Arc<Plugins>>,
    form: Form<DismissForm>,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    if !token_matches(&token, form.token.as_deref()) {
        return Err(expired());
    }
    if !user.can(ACTIVATE_PLUGINS) {
        return Err((
            Status::Forbidden,
            error_page(
                "Error",
                None,
                "Sorry, you are not allowed to manage plugins for this site.",
            ),
        ));
    }
    if let Err(e) = plugins.dismiss_notice(&form.slug).await {
        log::error!("A plugin notice could not be dismissed: {e}");
    }
    Ok(Redirect::to(plugins_url()))
}

/// The routes, mounted at the admin path.
pub(crate) fn routes() -> Vec<Route> {
    let mut routes = rocket::routes![install, dismiss];
    for route in &mut routes {
        route.rank = RANK;
    }
    routes
}

/// The notice, a message of `kind` (`success`, `error`) in the theme's markup.
fn notice(wordpress: bool, kind: &str, message: &str) -> String {
    if wordpress {
        format!(
            "<div class=\"notice notice-{kind}\"><p>{}</p></div>\n",
            escape(message)
        )
    } else {
        let tone = if kind == "error" {
            "ig-btn-danger"
        } else {
            "bg-lightprimary"
        };
        format!(
            "<div class=\"ig-card mb-6 {tone} shadow-none\" role=\"status\"><p>{}</p></div>\n",
            escape(message)
        )
    }
}

/// The block above the list: the flash, the failure notices and the install form.
fn block(
    wordpress: bool,
    token: &str,
    can_install: bool,
    flash: &[(&str, String)],
    notices: &[(String, String)],
) -> String {
    let mut out = String::new();
    for (kind, message) in flash {
        out.push_str(&notice(wordpress, kind, message));
    }
    for (slug, message) in notices {
        let form = format!(
            "<form method=\"post\" action=\"{}/dismiss\" class=\"mc-plugin-dismiss\"><input type=\"hidden\" name=\"_token\" value=\"{}\"><input type=\"hidden\" name=\"slug\" value=\"{}\"><button type=\"submit\" class=\"{}\">Dismiss</button></form>",
            plugins_url(),
            escape(token),
            escape(slug),
            if wordpress {
                "button-link"
            } else {
                "ig-btn ig-btn-ghost px-3 py-1"
            },
        );
        let text = format!("{message} {form}");
        if wordpress {
            out.push_str(&format!(
                "<div class=\"notice notice-error\"><p>{text}</p></div>\n"
            ));
        } else {
            out.push_str(&format!(
                "<div class=\"ig-card mb-6 ig-btn-danger shadow-none\"><p>{text}</p></div>\n"
            ));
        }
    }
    if can_install {
        let action = format!("{}/install", plugins_url());
        let token = escape(token);
        if wordpress {
            out.push_str(&format!(
                "<div class=\"upload-plugin\" id=\"mc-plugin-upload\"><p class=\"install-help\">If you have a plugin in a .zip format, you may install it by uploading it here.</p>\
                 <form method=\"post\" enctype=\"multipart/form-data\" class=\"wp-upload-form\" action=\"{action}\">\
                 <input type=\"hidden\" name=\"_token\" value=\"{token}\">\
                 <label class=\"screen-reader-text\" for=\"{ZIP_FIELD}\">Plugin zip file</label>\
                 <input type=\"file\" id=\"{ZIP_FIELD}\" name=\"{ZIP_FIELD}\" accept=\".zip,application/zip\">\
                 <input type=\"submit\" name=\"install-plugin-submit\" class=\"button\" value=\"Install Now\"></form></div>\n"
            ));
        } else {
            out.push_str(&format!(
                "<div class=\"ig-card mb-6\" id=\"mc-plugin-upload\"><p class=\"mb-3\">If you have a plugin in a .zip format, you may install it by uploading it here.</p>\
                 <form method=\"post\" enctype=\"multipart/form-data\" action=\"{action}\" class=\"flex items-center gap-3\">\
                 <input type=\"hidden\" name=\"_token\" value=\"{token}\">\
                 <label class=\"ig-label\" for=\"{ZIP_FIELD}\">Plugin zip file</label>\
                 <input type=\"file\" class=\"ig-input max-w-xs\" id=\"{ZIP_FIELD}\" name=\"{ZIP_FIELD}\" accept=\".zip,application/zip\">\
                 <button type=\"submit\" class=\"ig-btn ig-btn-primary\">Install Now</button></form></div>\n"
            ));
        }
    }
    out
}

/// Puts the install form and the notices above the list page's table.
fn with_block(html: &str, block: &str) -> String {
    const SECTION: &str = "<section class=\"ig-card p-0\">";
    match html.find(SECTION) {
        Some(at) => format!("{}{block}{}", &html[..at], &html[at..]),
        None => html.to_owned(),
    }
}

/// Draws the install form and the notices on the Plugins screen; see the [module](self).
pub(crate) struct PluginsViews;

#[rocket::async_trait]
impl Fairing for PluginsViews {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control plugins screen",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        let path = request.uri().path();
        let base = plugins_url();
        if request.method() != Method::Get
            || response.status() != Status::Ok
            || !(path.as_str() == base || path.as_str() == format!("{base}/"))
            || response.content_type() != Some(ContentType::HTML)
        {
            return;
        }
        let Some(plugins) = request.rocket().state::<Arc<Plugins>>() else {
            return;
        };
        let (Some(user), Some(token)) = (
            request.guard::<AdminUser>().await.succeeded(),
            request.guard::<CsrfToken>().await.succeeded(),
        ) else {
            return;
        };
        let mut flash: Vec<(&str, String)> = Vec::new();
        if let Some(Ok(slug)) = request.query_value::<&str>("installed") {
            flash.push((
                "success",
                format!("Plugin installed successfully: `{slug}`. Activate it from the list."),
            ));
        }
        if let Some(Ok(message)) = request.query_value::<&str>("install_error") {
            flash.push(("error", message.to_owned()));
        }
        let notices = match plugins.notices().await {
            Ok(notices) => notices
                .into_iter()
                .map(|n| {
                    (
                        n.slug.clone(),
                        format!(
                            "The plugin `{}` was deactivated after it failed ({}): {}",
                            n.slug, n.time, n.message
                        ),
                    )
                })
                .collect::<Vec<_>>(),
            Err(e) => {
                log::error!("The plugin notices could not be read: {e}");
                Vec::new()
            }
        };
        let wordpress = user.admin_theme() == WORDPRESS;
        let block = block(
            wordpress,
            token.value(),
            user.can(INSTALL_PLUGINS),
            &flash,
            &notices,
        );
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        let html = with_block(&html, &block);
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}
