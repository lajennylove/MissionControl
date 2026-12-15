//! The boxes of the field groups whose rules depend on the post or the signed-in user (Task A7,
//! G47): ACF's Post Status, Post Template, Page Template and Current User Role rules.
//!
//! WordPress builds the edit screen on the server: `edit-form-advanced.php` registers the boxes
//! for the post (`register_and_do_post_meta_boxes`, where ACF's `add_meta_boxes` adds one box per
//! group that `acf_get_field_groups` returns for the post's id and type) and renders them with
//! `do_meta_boxes`. Ignite's form is one resource with fixed fields, so these groups are not its
//! fields: the post resource declares one field, `acf`, which carries their inputs, and this
//! fairing replaces its card, on the New screen and the edit form (and the form shown again
//! after a refused save), with the boxes of the groups that match the post as stored and the
//! signed-in user's roles, rendered by Mission Control
//! ([`PostTypeResources::location_boxes`]). The save is Mission Control's too (see
//! `mission_control_core::admin::location_fields`). A form without the field is left as it is.

use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::AdminUser;
use mission_control_core::admin::PostScreen;
use mission_control_core::admin::location_fields::ACF_INPUT;
use mission_control_core::types::PostTypeResources;
use orbit_orm::Database;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Status};
use rocket::outcome::Outcome;
use rocket::{Request, Response};

use super::ADMIN_SEGMENT;
use crate::rest::auth::AuthSettings;

/// Renders the post-dependent field group boxes; see the [module](self).
pub(super) struct LocationBoxes;

#[rocket::async_trait]
impl Fairing for LocationBoxes {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control field group boxes",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        if response.content_type() != Some(ContentType::HTML) {
            return;
        }
        let Some((slug, post_id)) = form_of(request, response.status()) else {
            return;
        };
        let rocket = request.rocket();
        let Some(resources) = rocket.state::<Arc<PostTypeResources>>() else {
            return;
        };
        if resources.post_type(&slug).is_none() {
            return;
        }
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        let boxes = boxes(request, resources, &slug, post_id)
            .await
            .unwrap_or_default();
        let html = with_boxes(&html, &boxes).unwrap_or(html);
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}

/// The post type and the post (`None`: the New screen) of a post form the response shows: the
/// New screen and the edit form, and the form Ignite shows again when it refuses a save (422).
fn form_of(request: &Request<'_>, status: Status) -> Option<(String, Option<i64>)> {
    let mut segments = request.uri().path().segments();
    if segments.next()? != ADMIN_SEGMENT {
        return None;
    }
    let slug = segments.next()?.to_owned();
    let rest: Vec<&str> = segments.take(3).collect();
    match (PostScreen::parse(request.method().as_str(), &rest), status) {
        (PostScreen::New, Status::Ok) | (PostScreen::Create, Status::UnprocessableEntity) => {
            Some((slug, None))
        }
        (PostScreen::Edit(id), Status::Ok)
        | (PostScreen::Update(id), Status::UnprocessableEntity) => Some((slug, Some(id))),
        _ => None,
    }
}

/// The boxes of post `post_id` of `slug` for the signed-in user; none when nobody is signed in
/// or the database fails (logged): the form then shows no box.
async fn boxes(
    request: &Request<'_>,
    resources: &PostTypeResources,
    slug: &str,
    post_id: Option<i64>,
) -> Option<String> {
    let Outcome::Success(user) = request.guard::<AdminUser>().await else {
        return Some(String::new());
    };
    let rocket = request.rocket();
    let db = rocket.state::<Arc<Database>>()?;
    let settings = rocket.state::<AuthSettings>()?;
    let roles = match settings.user_roles.roles(db, user.user_id()).await {
        Ok(assignment) => assignment.user_caps(user.user_id()).roles().to_vec(),
        Err(e) => {
            log::error!("Could not read the roles of user {}: {e}", user.user_id());
            return Some(String::new());
        }
    };
    match resources.location_boxes(db, slug, post_id, &roles).await {
        Ok(html) => Some(html),
        Err(e) => {
            log::error!("Could not build the field group boxes of the `{slug}` form: {e}");
            Some(String::new())
        }
    }
}

/// `html` with the card of the `acf` field replaced by `boxes` (removed when `boxes` is empty);
/// `None` when the form has no such card.
fn with_boxes(html: &str, boxes: &str) -> Option<String> {
    let marker = format!("data-ignite-field=\"{ACF_INPUT}\"");
    let field = html.find(&marker)?;
    let start = html[..field].rfind("<section")?;
    let end = field + html[field..].find("</section>")? + "</section>".len();
    Some(format!("{}{boxes}{}", &html[..start], &html[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_of_the_carrier_is_replaced_by_the_boxes() {
        let html = "<form><section class=\"ig-card\">a</section>\
                    <section class=\"ig-card\">\n<div data-ignite-field=\"acf\"><label>x</label>\
                    <textarea name=\"acf\"></textarea></div></section><button>Save</button></form>";
        assert_eq!(
            with_boxes(html, "<section>box</section>").unwrap(),
            "<form><section class=\"ig-card\">a</section><section>box</section>\
             <button>Save</button></form>"
        );
        assert_eq!(
            with_boxes(html, "").unwrap(),
            "<form><section class=\"ig-card\">a</section><button>Save</button></form>"
        );
        assert_eq!(with_boxes("<form></form>", "x"), None);
    }
}
