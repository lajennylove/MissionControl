//! The Themes screen as a theme browser (WordPress's `themes.php`), in both admin themes.
//!
//! - **The grid:** one card per installed theme ([`ThemeCard`]), with the theme's screenshot
//!   (the theme folder's `screenshot.png`, served at `/mc-admin/themes/{slug}/screenshot`; a
//!   blank card for a theme without one), its name, version and author, and an "Active" mark on
//!   the active theme. Activate (every theme but the active one) posts to Ignite's `activate`
//!   action of the screen, as before, so the rules and the notice are the screen's own.
//! - **The details:** each card has a details panel (WordPress's Theme Details dialog) with the
//!   description, version, author, tags, features and the widget areas the theme declares. It
//!   is part of the page and opens with the CSS `:target`, so it needs no script.
//! - **Live Preview:** `/mc-admin/themes?preview={slug}` shows a full-screen frame of the site
//!   with that theme applied (`/?customize_theme={slug}`, see `front`), a heading with the
//!   theme's name, and Activate and Cancel. Only a user with `switch_themes` has the link or the
//!   frame; for anyone else the parameter is ignored. The preview writes nothing: the stored
//!   active theme changes only with Activate.
//! - **How it is drawn:** [`ThemeBrowserViews`], a response fairing, replaces the table (and the
//!   pager) of Ignite's list page of the Themes screen with the grid, in the page's own admin
//!   theme: `browser_wordpress.propel` has wp-admin's markup and styles, `browser_ignite.propel`
//!   Ignite's components. The screen's resource, its details page (`/themes/{slug}/edit`) and
//!   its actions are unchanged. Propel has no loops over queries and no comparisons, so the
//!   cards are prepared here ([`context`]).

use std::io::{self, Cursor};
use std::sync::Arc;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::appearance::DELETE_THEMES;
use mission_control_core::admin::{
    PREVIEW_CAPABILITY, PREVIEW_PARAM, THEMES, ThemeCard, active_theme_slug, theme_cards,
    theme_screenshot,
};
use orbit_orm::Database;
use propel_runtime::Loader;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::RawStr;
use rocket::http::{ContentType, Header, Method, Status};
use rocket::{Request, Response, Route, State};
use serde_json::{Value, json};

use super::ADMIN_PATH;
use super::wordpress_theme::NAME as WORDPRESS;
use crate::front::ThemesDir;
use mission_control_core::front::{DEFAULT_THEME, is_theme_slug};

/// What opening the screen's files needs, as the screen does.
const EDIT_THEME_OPTIONS: &str = "edit_theme_options";

/// The admin's query argument of a Live Preview.
const PREVIEW_QUERY: &str = "preview";

/// The search box's query argument: the same `q` as Ignite's list search.
const SEARCH_QUERY: &str = "q";

/// The rank of the screenshot route: before Ignite's `/<slug>/<id>/...`.
const SCREENSHOT_RANK: isize = -20;

const WORDPRESS_VIEW: &str = "themes.browser_wordpress";
const IGNITE_VIEW: &str = "themes.browser_ignite";

/// The views and their styles, built into the binary.
struct Views;

impl Loader for Views {
    fn source(&self, name: &str) -> io::Result<String> {
        let source = match name {
            WORDPRESS_VIEW => include_str!("../../views/admin/themes/browser_wordpress.propel"),
            IGNITE_VIEW => include_str!("../../views/admin/themes/browser_ignite.propel"),
            _ => return Err(io::Error::from(io::ErrorKind::NotFound)),
        };
        Ok(source.to_owned())
    }
}

const WORDPRESS_CSS: &str = include_str!("../../views/admin/themes/browser_wordpress.css");
const IGNITE_CSS: &str = include_str!("../../views/admin/themes/browser_ignite.css");

/// The screen's address.
fn themes_url() -> String {
    format!("{ADMIN_PATH}/{THEMES}")
}

fn screenshot_url(card: &ThemeCard) -> String {
    format!(
        "{ADMIN_PATH}/{THEMES}/{}/screenshot?ver={}",
        card.slug,
        card.version
            .replace(|c: char| !c.is_ascii_alphanumeric() && c != '.', "-")
    )
}

fn activate_url(card: &ThemeCard) -> String {
    format!("{ADMIN_PATH}/{THEMES}/{}/actions/activate", card.slug)
}

fn or_unknown(text: &str) -> &str {
    if text.is_empty() { "Unknown" } else { text }
}

/// The screen's address with the search `query` (the list's `q`), so that the Activate form's
/// `_back` returns to the same results: the plain address when there is no query.
fn themes_url_for(query: &str) -> String {
    if query.is_empty() {
        themes_url()
    } else {
        format!("{}?q={}", themes_url(), RawStr::new(query).percent_encode())
    }
}

/// What the views read: the cards (prepared with every flag a view tests), the form token, the
/// search box's `search` and the Live Preview of `preview` when the user may and the theme is
/// installed.
fn context(
    cards: &[ThemeCard],
    can_switch: bool,
    token: &str,
    preview: Option<&str>,
    css: &str,
    search: &str,
) -> Value {
    let list: Vec<Value> = cards
        .iter()
        .enumerate()
        .map(|(at, card)| {
            let prev = at.checked_sub(1).and_then(|p| cards.get(p));
            let next = cards.get(at + 1);
            json!({
                "slug": card.slug,
                "name": card.name,
                "version": or_unknown(&card.version),
                "author": or_unknown(&card.author),
                "author_uri": card.author_uri.clone().unwrap_or_default(),
                "has_author_uri": card.author_uri.is_some() && !card.author.is_empty(),
                "description": card.description,
                "tags": card.tags,
                "has_tags": !card.tags.is_empty(),
                "features": card.features,
                "has_features": !card.features.is_empty(),
                "parent": card.parent.clone().unwrap_or_default(),
                "has_parent": card.parent.is_some(),
                "areas": card.areas.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
                "has_areas": !card.areas.is_empty(),
                "has_screenshot": card.has_screenshot,
                "screenshot_url": screenshot_url(card),
                "active": card.active,
                "show_activate": can_switch && !card.active,
                "show_preview": can_switch,
                "activate_url": activate_url(card),
                "preview_url": format!("{}?{PREVIEW_QUERY}={}", themes_url(), card.slug),
                "has_prev": prev.is_some(),
                "prev_id": prev.map(|c| c.slug.clone()).unwrap_or_default(),
                "has_next": next.is_some(),
                "next_id": next.map(|c| c.slug.clone()).unwrap_or_default(),
            })
        })
        .collect();
    let previewed = preview
        .filter(|_| can_switch)
        .and_then(|slug| cards.iter().find(|card| card.slug == slug));
    let preview_value = previewed.map_or_else(
        || {
            json!({
                "name": "", "version": "", "author": "", "frame_url": "", "activate_url": "",
                "show_activate": false, "active": false,
            })
        },
        |card| {
            json!({
                "name": card.name,
                "version": or_unknown(&card.version),
                "author": or_unknown(&card.author),
                "frame_url": format!("/?{PREVIEW_PARAM}={}", card.slug),
                "activate_url": activate_url(card),
                "show_activate": !card.active,
                "active": card.active,
            })
        },
    );
    json!({
        "cards": list,
        "has_cards": !cards.is_empty(),
        "csrf": token,
        "back": themes_url_for(search),
        "search": search,
        "search_url": themes_url(),
        "css": css,
        "has_preview": previewed.is_some(),
        "preview": preview_value,
    })
}

/// The cards whose name contains `query`, ignoring case; every card for an empty query. Themes
/// are searched by name, as WordPress's Search Installed Themes finds them by name first.
fn search_cards(cards: Vec<ThemeCard>, query: &str) -> Vec<ThemeCard> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return cards;
    }
    cards
        .into_iter()
        .filter(|card| card.name.to_lowercase().contains(&query))
        .collect()
}

/// The grid for `cards` (the ones the search `search` keeps, see [`search_cards`]) as the page's
/// admin theme draws it, or `None` (logged) when the view cannot render.
fn render(
    cards: &[ThemeCard],
    wordpress: bool,
    can_switch: bool,
    token: &str,
    preview: Option<&str>,
    search: &str,
) -> Option<String> {
    let (view, css) = if wordpress {
        (WORDPRESS_VIEW, WORDPRESS_CSS)
    } else {
        (IGNITE_VIEW, IGNITE_CSS)
    };
    match propel_runtime::render(
        &Views,
        view,
        &context(cards, can_switch, token, preview, css, search),
    ) {
        Ok(html) => Some(html),
        Err(e) => {
            log::error!("The theme browser's view `{view}` could not be rendered: {e}");
            None
        }
    }
}

/// Puts `grid` in place of the list page's table and pager (and the count after its heading).
/// A page without the list's card is returned as it was.
fn with_grid(html: &str, grid: &str, count: usize) -> String {
    const SECTION: &str = "<section class=\"ig-card p-0\">";
    let Some(start) = html.find(SECTION) else {
        return html.to_owned();
    };
    let Some(end) = html[start..]
        .find("</section>")
        .map(|at| at + start + "</section>".len())
    else {
        return html.to_owned();
    };
    let mut out = String::with_capacity(html.len() + grid.len());
    out.push_str(&html[..start]);
    out.push_str(grid);
    let rest = &html[end..];
    // The pager ("Page 1 of 1"): the first `div` of the list's page that starts `mt-5`.
    match rest.find("<div class=\"mt-5") {
        Some(open) => {
            let close = rest[open..]
                .find("</div>")
                .map_or(rest.len(), |at| open + at + "</div>".len());
            out.push_str(&rest[..open]);
            out.push_str(&rest[close..]);
        }
        None => out.push_str(rest),
    }
    // The count after the heading, as WordPress's `title-count theme-count`.
    out.replacen(
            "<h1 class=\"wp-heading-inline\">Themes</h1>",
            &format!("<h1 class=\"wp-heading-inline\">Themes <span class=\"title-count theme-count\">{count}</span></h1>"),
            1,
        )
        .replacen(
            "<h1 class=\"mb-0\">Themes</h1>",
            &format!("<h1 class=\"mb-0\">Themes <span class=\"ig-badge ig-badge-info\">{count}</span></h1>"),
            1,
        )
}

/// Draws the Themes screen's list as the grid; see the [module](self).
pub(crate) struct ThemeBrowserViews;

#[rocket::async_trait]
impl Fairing for ThemeBrowserViews {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control theme browser",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        let path = request.uri().path();
        let base = themes_url();
        // A theme's details page (Ignite's read-only view) gets the Delete section.
        if let Some(slug) = details_slug(path.as_str(), &base) {
            if request.method() == Method::Get
                && response.status() == Status::Ok
                && response.content_type() == Some(ContentType::HTML)
            {
                inject_delete(request, response, &slug).await;
            }
            return;
        }
        if request.method() != Method::Get
            || response.status() != Status::Ok
            || !(path.as_str() == base || path.as_str() == format!("{base}/"))
            || response.content_type() != Some(ContentType::HTML)
        {
            return;
        }
        let rocket = request.rocket();
        let (Some(db), Some(themes)) =
            (rocket.state::<Arc<Database>>(), rocket.state::<ThemesDir>())
        else {
            return;
        };
        let (Some(user), Some(token)) = (
            request.guard::<AdminUser>().await.succeeded(),
            request.guard::<CsrfToken>().await.succeeded(),
        ) else {
            return;
        };
        let all = match theme_cards(db, &themes.0).await {
            Ok(cards) => cards,
            Err(e) => {
                log::error!("The theme browser could not list the themes: {e}");
                return;
            }
        };
        let preview = request
            .query_value::<&str>(PREVIEW_QUERY)
            .and_then(Result::ok);
        let search = request
            .query_value::<&str>(SEARCH_QUERY)
            .and_then(Result::ok)
            .unwrap_or_default();
        let cards = search_cards(all, search);
        let wordpress = user.admin_theme() == WORDPRESS;
        let Some(grid) = render(
            &cards,
            wordpress,
            user.can(PREVIEW_CAPABILITY),
            token.value(),
            preview,
            search,
        ) else {
            return;
        };
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        let html = with_grid(&html, &grid, cards.len());
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}

/// The slug of a theme's details page, `<base>/<slug>/edit`, or `None` for any other path.
fn details_slug(path: &str, base: &str) -> Option<String> {
    let rest = path
        .strip_prefix(base)?
        .strip_prefix('/')?
        .strip_suffix("/edit")?;
    (is_theme_slug(rest) && !rest.contains('/')).then(|| rest.to_owned())
}

/// Adds the Delete section to the details page of theme `slug` for a user who may delete themes
/// (`delete_themes`, the administrator), when the theme is inactive and not the default, as
/// WordPress shows Delete on a theme's details. The row action refuses everything else.
async fn inject_delete<'r>(request: &'r Request<'_>, response: &mut Response<'r>, slug: &str) {
    let rocket = request.rocket();
    let (Some(db), Some(themes)) = (rocket.state::<Arc<Database>>(), rocket.state::<ThemesDir>())
    else {
        return;
    };
    let (Some(user), Some(token)) = (
        request.guard::<AdminUser>().await.succeeded(),
        request.guard::<CsrfToken>().await.succeeded(),
    ) else {
        return;
    };
    let deletable = user.can(DELETE_THEMES)
        && slug != DEFAULT_THEME
        && themes.0.join(slug).is_dir()
        && matches!(active_theme_slug(db).await, Ok(active) if active != slug);
    if !deletable {
        return;
    }
    let Ok(html) = response.body_mut().to_string().await else {
        return;
    };
    let section = delete_section(slug, token.value(), &themes_url());
    let at = html.rfind("</main>").or_else(|| html.rfind("</body>"));
    let html = match at {
        Some(at) => format!("{}{section}{}", &html[..at], &html[at..]),
        None => html,
    };
    response.set_sized_body(html.len(), Cursor::new(html));
}

/// The Delete section: a confirmed POST to the theme's row action, with the session's token.
fn delete_section(slug: &str, token: &str, back: &str) -> String {
    let action = html_escape(&format!("{ADMIN_PATH}/{THEMES}/{slug}/actions/delete"));
    format!(
        "<section class=\"mc-theme-delete\" id=\"mc-theme-delete\" aria-labelledby=\"mc-theme-delete-title\">\
         <h2 id=\"mc-theme-delete-title\">Delete this theme</h2>\
         <p>Deleting removes the theme's files. The theme will not come back at start-up.</p>\
         <form method=\"post\" action=\"{action}\" onsubmit=\"return confirm('Delete this theme\\'s files? This cannot be undone.')\">\
         <input type=\"hidden\" name=\"_token\" value=\"{}\"><input type=\"hidden\" name=\"_back\" value=\"{}\">\
         <button type=\"submit\" class=\"ig-btn ig-btn-danger px-3 py-1.5\">Delete</button></form></section>",
        html_escape(token),
        html_escape(back)
    )
}

/// Escapes `text` for an HTML attribute.
fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The routes: a theme's screenshot, mounted at the admin path.
pub(crate) fn routes() -> Vec<Route> {
    let mut routes = rocket::routes![screenshot];
    for route in &mut routes {
        route.rank = SCREENSHOT_RANK;
    }
    routes
}

/// A screenshot file with its type; cached privately, as it is behind the sign-in.
struct Screenshot {
    bytes: Vec<u8>,
    media_type: &'static str,
}

impl<'r> rocket::response::Responder<'r, 'static> for Screenshot {
    fn respond_to(self, _: &'r Request<'_>) -> rocket::response::Result<'static> {
        let content_type =
            ContentType::parse_flexible(self.media_type).unwrap_or(ContentType::Binary);
        Response::build()
            .status(Status::Ok)
            .header(content_type)
            .header(Header::new("X-Content-Type-Options", "nosniff"))
            .header(Header::new("Cache-Control", "private, max-age=86400"))
            .sized_body(self.bytes.len(), Cursor::new(self.bytes))
            .ok()
    }
}

/// `GET /mc-admin/themes/{slug}/screenshot`: the theme's screenshot, for a user who may open
/// the Themes screen. 404 for a theme without one.
#[rocket::get("/themes/<slug>/screenshot")]
async fn screenshot(
    user: AdminUser,
    themes: &State<ThemesDir>,
    slug: &str,
) -> Result<Screenshot, Status> {
    if !user.can(EDIT_THEME_OPTIONS) {
        return Err(Status::Forbidden);
    }
    let (path, media_type) = theme_screenshot(&themes.0, slug).ok_or(Status::NotFound)?;
    match rocket::tokio::fs::read(&path).await {
        Ok(bytes) => Ok(Screenshot { bytes, media_type }),
        Err(e) => {
            log::warn!("The screenshot of the theme `{slug}` could not be read: {e}");
            Err(Status::NotFound)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(slug: &str, active: bool) -> ThemeCard {
        ThemeCard {
            slug: slug.to_owned(),
            name: slug.to_uppercase(),
            version: "1.0.0".to_owned(),
            author: "Ann".to_owned(),
            author_uri: None,
            description: "A theme.".to_owned(),
            tags: vec!["blog".to_owned()],
            parent: None,
            features: Vec::new(),
            areas: vec![("footer".to_owned(), "Footer".to_owned())],
            has_screenshot: false,
            active,
        }
    }

    #[test]
    fn both_views_render_the_cards_and_the_preview() {
        let cards = [card("one", true), card("two", false)];
        for wordpress in [true, false] {
            let html = render(&cards, wordpress, true, "tok", Some("two"), "").expect("renders");
            assert!(html.contains("id=\"theme-one\""), "{html}");
            assert!(html.contains("/mc-admin/themes/two/actions/activate"));
            assert!(!html.contains("/mc-admin/themes/one/actions/activate"));
            assert!(html.contains("/?customize_theme=two"));
            let plain = render(&cards, wordpress, false, "tok", Some("two"), "").expect("renders");
            assert!(!plain.contains("actions/activate"));
            assert!(!plain.contains("customize_theme"));
        }
    }

    #[test]
    fn the_grid_replaces_the_table_and_the_pager() {
        let page = "<h1 class=\"mb-0\">Themes</h1><section class=\"ig-card p-0\"><table></table></section>\n<div class=\"mt-5 flex\"><span>Page 1</span></div>\n<footer></footer>";
        let html = with_grid(page, "<GRID>", 2);
        assert!(html.contains("<GRID>") && !html.contains("<table>") && !html.contains("Page 1"));
        assert!(html.contains("<footer></footer>") && html.contains(">2</span>"));
        assert_eq!(with_grid("<p>x</p>", "<GRID>", 2), "<p>x</p>");
    }

    #[test]
    fn the_search_keeps_the_themes_whose_name_contains_the_query() {
        let cards = vec![card("one", true), card("two", false)];
        assert_eq!(search_cards(cards.clone(), "  ").len(), 2);
        let found = search_cards(cards.clone(), "ON");
        assert_eq!(
            found.iter().map(|c| c.slug.as_str()).collect::<Vec<_>>(),
            ["one"]
        );
        assert!(search_cards(cards, "three").is_empty());
        assert_eq!(themes_url_for(""), "/mc-admin/themes");
        assert!(themes_url_for("two").ends_with("?q=two"));
    }
}
