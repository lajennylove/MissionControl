//! The admin side of the settings that act (Task A9):
//!
//! - **A new post's Discussion box** (`post-new`): "Allow comments" and "Allow trackbacks and
//!   pingbacks" start as the Discussion screen's defaults, as WordPress's
//!   `get_default_post_to_edit` (`wp-admin/includes/post.php`) gives a new post
//!   `get_default_comment_status`. Ignite's create form has no default values, so the boxes are
//!   ticked in the New screen's HTML.
//! - **The administration email's confirmation** (`wp-admin/options.php`):
//!   `GET /mc-admin/options?adminhash=<hash>`, the link mailed to the new address, makes it the
//!   admin email and goes to the General screen with "Administration email updated."; a link
//!   that does not match goes there unchanged (`updated=false`). `GET
//!   /mc-admin/options?dismiss=new_admin_email&_wpnonce=<token>` is the "Cancel request" link,
//!   checked with the session's token as `check_admin_referer` checks its nonce. Both need
//!   `manage_options`, as `options.php` does; a signed-out visitor is sent to the login page.
//! - **The General screen's notices** (`options-general.php`): the field's description ("If you
//!   change this, an email will be sent to your new address to confirm it."), and, while a change
//!   waits, "The administration email address has not been updated yet. ..." above the form and
//!   "There is a pending change of the administration email to ..." under the field, each with
//!   the "Cancel request" link.
//!
//! The rules are the core's ([`mission_control_core::admin::admin_email`] and
//! [`mission_control_core::content::get_default_comment_status`]); this module is the Rocket
//! side.

use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::admin_email::{
    ADMIN_EMAIL_DESCRIPTION, ADMIN_EMAIL_UPDATED, cancel_admin_email_change,
    confirm_admin_email_change, pending_admin_email,
};
use mission_control_core::admin::{SETTINGS_RECORD, SettingsScreen};
use mission_control_core::content::{CommentKind, OPEN, get_default_comment_status};
use mission_control_core::hooks::Hooks;
use mission_control_core::types::{PostTypeResources, Support};
use mission_control_core::users::has_cap;
use orbit_orm::Database;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Method, Status};
use rocket::request::Outcome;
use rocket::response::Redirect;
use rocket::{Request, Response, Route, State};

use super::locks::App;
use super::media::{escape, token_matches};
use super::post_tools::caps_of;
use super::{ADMIN_PATH, ADMIN_SEGMENT};

/// The rank of the route: before Ignite's `/<slug>` (between -12 and -1).
const RANK: isize = -24;

/// The General screen's edit form.
fn general_edit() -> String {
    format!(
        "{ADMIN_PATH}/{}/{SETTINGS_RECORD}/edit",
        SettingsScreen::General.slug()
    )
}

/// The routes, at [`RANK`].
pub(super) fn routes() -> Vec<Route> {
    let mut routes = rocket::routes![options];
    for route in &mut routes {
        route.rank = RANK;
    }
    routes
}

/// `GET options?adminhash=` and `GET options?dismiss=new_admin_email`: see the
/// [module](self). Any other `options` request is WordPress's unknown admin page (404).
#[rocket::get("/options?<adminhash>&<dismiss>&<_wpnonce>")]
async fn options(
    adminhash: Option<&str>,
    dismiss: Option<&str>,
    _wpnonce: Option<&str>,
    user: Option<AdminUser>,
    token: CsrfToken,
    app: App,
    hooks: &State<Arc<Hooks>>,
) -> Result<Redirect, Status> {
    let Some(user) = user else {
        return Ok(Redirect::to(format!("{ADMIN_PATH}/login")));
    };
    let caps = caps_of(&app, &user)
        .await
        .ok_or(Status::InternalServerError)?;
    if !has_cap(&caps, "manage_options") {
        return Err(Status::Forbidden);
    }
    let db = &*app.db;
    if let Some(hash) = adminhash.filter(|h| !h.is_empty()) {
        let changed = confirm_admin_email_change(db, Some(hooks.inner().as_ref()), hash)
            .await
            .map_err(|e| {
                log::error!("The admin email change could not be confirmed: {e}");
                Status::InternalServerError
            })?;
        let query = if changed {
            "updated=true&admin_email_updated=true"
        } else {
            "updated=false"
        };
        return Ok(Redirect::to(format!("{}?{query}", general_edit())));
    }
    if dismiss == Some("new_admin_email") {
        if !token_matches(&token, _wpnonce) {
            // `check_admin_referer`: "The link you followed has expired."
            return Err(Status::Forbidden);
        }
        cancel_admin_email_change(db).await.map_err(|e| {
            log::error!("The admin email change could not be cancelled: {e}");
            Status::InternalServerError
        })?;
        return Ok(Redirect::to(format!("{}?updated=true", general_edit())));
    }
    Err(Status::NotFound)
}

/// Ticks a new post's Discussion boxes and adds the General screen's admin email notices; see
/// the [module](self).
pub(crate) struct SettingsEffects;

#[rocket::async_trait]
impl Fairing for SettingsEffects {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control settings effects",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        if response.content_type() != Some(ContentType::HTML) {
            return;
        }
        let status = response.status();
        let path = request.uri().path().as_str().to_owned();
        let mut segments = path.trim_start_matches('/').split('/');
        if segments.next() != Some(ADMIN_SEGMENT) {
            return;
        }
        let Some(slug) = segments.next() else {
            return;
        };
        let rest: Vec<&str> = segments.collect();
        let general = SettingsScreen::General.slug();
        let record = SETTINGS_RECORD.to_string();
        match (request.method(), status, rest.as_slice()) {
            // The New screen, or its create refused and shown again (the boxes as typed).
            (Method::Get, Status::Ok, ["new"]) => new_post(request, response, slug).await,
            (Method::Get, Status::Ok, [id, "edit"]) if slug == general && *id == record => {
                general_screen(request, response).await;
            }
            (Method::Post, Status::UnprocessableEntity, [id])
                if slug == general && *id == record =>
            {
                general_screen(request, response).await;
            }
            _ => {}
        }
    }
}

/// The New screen of a post type with a Discussion box: each box ticked when its default is
/// `open`.
async fn new_post<'r>(request: &'r Request<'_>, response: &mut Response<'r>, slug: &str) {
    let rocket = request.rocket();
    let (Some(resources), Some(db)) = (
        rocket.state::<Arc<PostTypeResources>>(),
        rocket.state::<Arc<Database>>(),
    ) else {
        return;
    };
    let Some(def) = resources.post_type(slug) else {
        return;
    };
    let mut tick = Vec::new();
    for (field, support, kind) in [
        ("comment_status", Support::Comments, CommentKind::Comment),
        ("ping_status", Support::Trackbacks, CommentKind::Ping),
    ] {
        if !def.supports(support) {
            continue;
        }
        match get_default_comment_status(db, slug, true, kind).await {
            Ok(status) if status == OPEN => tick.push(field),
            Ok(_) => {}
            Err(e) => log::error!("Could not read the discussion default of {slug}: {e}"),
        }
    }
    if tick.is_empty() {
        return;
    }
    let Ok(mut html) = response.body_mut().to_string().await else {
        return;
    };
    for field in tick {
        html = checked(&html, field);
    }
    response.set_sized_body(html.len(), Cursor::new(html));
}

/// `html` with the checkbox named `field` ticked.
fn checked(html: &str, field: &str) -> String {
    let marker = format!("name=\"{field}\"");
    let mut from = 0;
    while let Some(found) = html[from..].find(&marker) {
        let at = from + found;
        from = at + marker.len();
        let Some(open) = html[..at].rfind('<') else {
            continue;
        };
        let Some(close) = html[at..].find('>').map(|i| at + i) else {
            continue;
        };
        let tag = &html[open..close];
        if !tag.starts_with("<input") || !tag.contains("type=\"checkbox\"") {
            continue;
        }
        if tag.split_whitespace().any(|part| part == "checked") {
            return html.to_owned();
        }
        let close = if html[..close].ends_with('/') {
            close - 1
        } else {
            close
        };
        return format!("{} checked{}", &html[..close], &html[close..]);
    }
    html.to_owned()
}

/// The General screen's admin email description and notices.
async fn general_screen<'r>(request: &'r Request<'_>, response: &mut Response<'r>) {
    let Some(db) = request.rocket().state::<Arc<Database>>() else {
        return;
    };
    let pending = match pending_admin_email(db).await {
        Ok(pending) => pending,
        Err(e) => {
            log::error!("Could not read the pending admin email: {e}");
            None
        }
    };
    let token = match request.guard::<CsrfToken>().await {
        Outcome::Success(token) => Some(token.value().to_owned()),
        _ => None,
    };
    let updated = request
        .query_value::<&str>("admin_email_updated")
        .and_then(Result::ok)
        == Some("true");
    let Ok(html) = response.body_mut().to_string().await else {
        return;
    };
    let html = general_html(&html, pending.as_deref(), token.as_deref(), updated);
    response.set_sized_body(html.len(), Cursor::new(html));
}

/// The General screen's `html` with the admin email's description under its field, the waiting
/// address's notices (with "Cancel request" when the session's `token` is known), and
/// "Administration email updated." after a confirmation.
fn general_html(html: &str, pending: Option<&str>, token: Option<&str>, updated: bool) -> String {
    let mut field_html = format!(
        "<p class=\"description\" id=\"new-admin-email-description\">{ADMIN_EMAIL_DESCRIPTION}</p>"
    );
    let mut html = html.to_owned();
    if let Some(address) = pending {
        let cancel = token.map_or_else(String::new, |token| {
            format!(
                " <a href=\"{ADMIN_PATH}/options?dismiss=new_admin_email&amp;_wpnonce={}\">\
                 Cancel request</a>",
                escape(token)
            )
        });
        let address = escape(address);
        field_html.push_str(&format!(
            "<div class=\"notice notice-info inline\" role=\"status\"><p>There is a pending change \
             of the administration email to <code>{address}</code>.{cancel}</p></div>"
        ));
        html = with_notice(
            &html,
            "notice-info",
            &format!(
                "The administration email address has not been updated yet. Please check the \
                 inbox at <code>{address}</code> for a confirmation email.{cancel}"
            ),
        );
    }
    if updated {
        html = with_notice(
            &html,
            "notice-success",
            &format!("<strong>{ADMIN_EMAIL_UPDATED}</strong>"),
        );
    }
    after_input(&html, "admin_email", &field_html)
}

/// `html` with `inner` (already HTML) as a notice above the form: in WordPress's admin theme
/// after `<div class="wrap">` with WordPress's `notice` classes, in Ignite's at the top of
/// `<main>`.
fn with_notice(html: &str, kind: &str, inner: &str) -> String {
    let wordpress = "<div class=\"wrap\">";
    if let Some(at) = html.find(wordpress) {
        let at = at + wordpress.len();
        return format!(
            "{}<div class=\"notice {kind}\" role=\"status\"><p>{inner}</p></div>{}",
            &html[..at],
            &html[at..]
        );
    }
    let Some(main) = html.find("<main") else {
        return html.to_owned();
    };
    let Some(at) = html[main..].find('>').map(|end| main + end + 1) else {
        return html.to_owned();
    };
    format!(
        "{}<p class=\"mb-5 rounded-md border border-primary/30 bg-lightprimary px-4 py-3 \
         text-heading\" role=\"status\">{inner}</p>{}",
        &html[..at],
        &html[at..]
    )
}

/// `html` with `extra` right after the visible `<input>` named `field`.
fn after_input(html: &str, field: &str, extra: &str) -> String {
    let marker = format!("name=\"{field}\"");
    let mut from = 0;
    while let Some(found) = html[from..].find(&marker) {
        let at = from + found;
        from = at + marker.len();
        let Some(open) = html[..at].rfind('<') else {
            continue;
        };
        let Some(close) = html[at..].find('>').map(|i| at + i + 1) else {
            continue;
        };
        let tag = &html[open..close];
        if !tag.starts_with("<input") || tag.contains("type=\"hidden\"") {
            continue;
        }
        return format!("{}{extra}{}", &html[..close], &html[close..]);
    }
    html.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkbox_is_ticked_once() {
        let html = r#"<input type="hidden" name="comment_status" value=""><input type="checkbox" class="x" name="comment_status" value="on">"#;
        let out = checked(html, "comment_status");
        assert!(
            out.ends_with(r#"name="comment_status" value="on" checked>"#),
            "{out}"
        );
        assert_eq!(checked(&out, "comment_status"), out);
        assert_eq!(checked(html, "ping_status"), html);
    }

    #[test]
    fn the_general_screen_shows_the_description_and_the_pending_change() {
        let html = r#"<main class="m"><form><input type="email" name="admin_email" value="a@example.test"></form></main>"#;
        let out = general_html(html, Some("b@example.test"), Some("tok"), false);
        assert!(out.contains(r#"value="a@example.test"><p class="description" id="new-admin-email-description">This address is used for admin purposes."#), "{out}");
        assert!(out.contains("There is a pending change of the administration email to <code>b@example.test</code>."), "{out}");
        assert!(
            out.contains("Please check the inbox at <code>b@example.test</code>"),
            "{out}"
        );
        assert!(
            out.contains(
                "/mc-admin/options?dismiss=new_admin_email&amp;_wpnonce=tok\">Cancel request</a>"
            ),
            "{out}"
        );
        let wordpress = r#"<div class="wrap"><input name="admin_email"></div>"#;
        let out = general_html(wordpress, None, None, true);
        assert!(out.starts_with(r#"<div class="wrap"><div class="notice notice-success" role="status"><p><strong>Administration email updated.</strong></p></div>"#), "{out}");
        assert!(!out.contains("pending change"));
    }
}
