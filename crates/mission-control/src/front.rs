//! The public site's routes: `/robots.txt`, and every GET the other routes leave, answered by the
//! active theme.

use std::sync::Arc;

use ignite_panel::AdminUser;
use mission_control_core::admin::{PREVIEW_CAPABILITY, PREVIEW_PARAM, preview_theme};
use mission_control_core::front::{Frontend, LiveFrontend, Query, Response};
use mission_control_core::rest::discovery;
use mission_control_core::seo::robots;
use mission_control_core::theme::Theme;
use orbit_orm::Database;

use std::path::PathBuf;

use crate::ADMIN_PATH;
use crate::admin::{App, may_preview};
use rocket::http::uri::Origin;
use rocket::http::{ContentType, Header, Status};
use rocket::request::{FromRequest, Outcome};
use rocket::response::content::{RawHtml, RawXml};
use rocket::response::{self, Redirect, Responder};
use rocket::{Request, Route, State};

/// The public site's routes, at `rank`.
pub(crate) fn routes(rank: isize) -> Vec<Route> {
    let mut routes = rocket::routes![front];
    for route in &mut routes {
        route.rank = rank;
    }
    routes.extend(rocket::routes![robots_txt, llms_txt]);
    routes
}

/// `/robots.txt`, as WordPress's `do_robots` writes it: every user agent kept out of the admin
/// but its `admin-ajax`, then the sitemap index when the site is public and serves its sitemaps,
/// or the text saved on SEO > robots.txt and .htaccess. WordPress sends the same file whatever
/// `blog_public` says (since 5.3 a site that discourages search engines says so with its pages'
/// robots meta tag, not with `Disallow: /`), and so does Mission Control.
#[rocket::get("/robots.txt")]
async fn robots_txt(db: &State<Arc<Database>>) -> (ContentType, String) {
    let text = match robots::robots_txt(db, ADMIN_PATH).await {
        Ok(text) => text,
        Err(e) => {
            log::error!("robots.txt could not be read from the database: {e}");
            robots::default_text(ADMIN_PATH, None)
        }
    };
    (ContentType::Plain, text)
}

/// `/llms.txt`: the text saved on SEO > llms.txt, or the default for the site (its title, its
/// tagline and its published posts as Markdown links).
#[rocket::get("/llms.txt")]
async fn llms_txt(db: &State<Arc<Database>>) -> (ContentType, String) {
    let text = match mission_control_core::seo::llms::llms_txt(db).await {
        Ok(text) => text,
        Err(e) => {
            log::error!("llms.txt could not be read from the database: {e}");
            String::new()
        }
    };
    (ContentType::Plain, text)
}

/// What the public site sends back: a rendered template with its status, or a redirect (an
/// old slug's 301). `api` is the address of the REST index, advertised in a `Link` header on a
/// page as WordPress does.
struct Page {
    response: Response,
    api: Option<String>,
    /// A preview: only for the user who asked, so no cache keeps it (`nocache_headers`).
    private: bool,
}

impl<'r> Responder<'r, 'static> for Page {
    fn respond_to(self, request: &'r Request<'_>) -> response::Result<'static> {
        match self.response {
            Response::Page { status, html } => {
                let mut response = (
                    Status::from_code(status).unwrap_or(Status::Ok),
                    RawHtml(html),
                )
                    .respond_to(request)?;
                if let Some(api) = self.api {
                    response.set_header(Header::new(
                        "Link",
                        format!("<{api}>; rel=\"https://api.w.org/\""),
                    ));
                }
                if self.private {
                    response.set_header(Header::new(
                        "Cache-Control",
                        "no-cache, must-revalidate, max-age=0, no-store, private",
                    ));
                }
                Ok(response)
            }
            Response::Feed { body, content_type } => {
                let mut response = RawXml(body).respond_to(request)?;
                response.set_header(Header::new("Content-Type", content_type));
                Ok(response)
            }
            Response::Document { content_type, body } => {
                let mut response = RawXml(body).respond_to(request)?;
                response.set_header(Header::new("Content-Type", content_type));
                Ok(response)
            }
            Response::Redirect { location, status } => match status {
                302 => Redirect::found(location),
                307 => Redirect::temporary(location),
                308 => Redirect::permanent(location),
                _ => Redirect::moved(location),
            }
            .respond_to(request),
        }
    }
}

/// The visitor's `Referer` and `User-Agent` headers, for the hooks (empty when a request has none).
struct VisitorHeaders(mission_control_core::front::Visitor);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for VisitorHeaders {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let header = |name: &str| {
            request
                .headers()
                .get_one(name)
                .unwrap_or_default()
                .to_owned()
        };
        Outcome::Success(Self(mission_control_core::front::Visitor {
            referrer: header("Referer"),
            user_agent: header("User-Agent"),
        }))
    }
}

/// Any path: resolved as WordPress resolves a URL, and rendered with the theme's template.
/// HEAD requests are answered by this route too, without the body.
#[rocket::get("/<_..>")]
async fn front(
    origin: &Origin<'_>,
    live: &State<LiveFrontend>,
    themes: &State<ThemesDir>,
    db: &State<Arc<Database>>,
    preview: Preview,
    theme_preview: ThemePreview,
    visitor: VisitorHeaders,
) -> Result<Page, Status> {
    let path = origin.path().as_str();
    let query = origin.query().map_or("", |query| query.as_str());
    let preview = preview.0;
    // The active theme's front end: an activation shows on the next request.
    let active = live.current(db.inner(), &themes.0).await;
    // A theme preview renders with another theme's front end and stores nothing.
    let previewed = theme_preview.0.map(|theme| {
        let slug = theme.slug().to_owned();
        (active.for_preview(theme), slug)
    });
    let front: &Frontend = previewed
        .as_ref()
        .map_or(active.as_ref(), |(front, _)| front);
    let answer = match preview {
        Some(id) => front.respond_preview(path, query, id).await,
        None => front.respond_visitor(path, query, visitor.0).await,
    };
    match answer {
        Ok(mut response) => {
            if let (Some((_, slug)), Response::Page { html, .. }) = (&previewed, &mut response) {
                keep_preview(html, slug);
            }
            // Not worth failing a page for: without the home option the header is left out.
            let api = match &response {
                Response::Feed { .. } | Response::Document { .. } | Response::Redirect { .. } => {
                    None
                }
                Response::Page { .. } => match discovery::home_address(db).await {
                    Ok(home) => Some(discovery::index_url(&home)),
                    Err(e) => {
                        log::warn!("Could not read the home option for the Link header: {e}");
                        None
                    }
                },
            };
            Ok(Page {
                response,
                api,
                private: preview.is_some() || previewed.is_some(),
            })
        }
        Err(e) => {
            log::error!("Could not render `{path}`: {e}");
            Err(Status::InternalServerError)
        }
    }
}

/// Where the themes are, for the theme preview.
pub(crate) struct ThemesDir(pub(crate) PathBuf);

/// The theme a request previews (`?customize_theme=slug`), when the signed-in user may: a user
/// with `switch_themes` (the capability Activate needs) and a slug that is an installed theme.
/// Anyone else, a visitor included, gets the site as it is: the parameter is ignored, and the
/// session is looked up only for a request that carries it. The preview changes no option.
struct ThemePreview(Option<Theme>);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for ThemePreview {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let query = request.uri().query().map_or("", |query| query.as_str());
        let Some(slug) = Query::parse(query).get(PREVIEW_PARAM).map(str::to_owned) else {
            return Outcome::Success(Self(None));
        };
        let Some(themes) = request.rocket().state::<ThemesDir>() else {
            return Outcome::Success(Self(None));
        };
        if let Outcome::Success(user) = request.guard::<AdminUser>().await
            && user.can(PREVIEW_CAPABILITY)
        {
            return Outcome::Success(Self(preview_theme(&themes.0, &slug)));
        }
        Outcome::Success(Self(None))
    }
}

/// Keeps the preview while the user browses the framed site: a script that adds the preview
/// argument to the links of the site (WordPress's customizer rewrites them the same way).
/// `slug` is a theme's folder name (letters, digits, `-` and `_`), so it is safe in the script.
fn keep_preview(html: &mut String, slug: &str) {
    let script = format!(
        "<script>document.addEventListener('click',function(e){{var a=e.target.closest&&e.target.closest('a[href]');if(!a||a.origin!==location.origin||a.pathname.indexOf('{ADMIN_PATH}/')===0)return;var u=new URL(a.href);u.searchParams.set('{PREVIEW_PARAM}','{slug}');a.href=u.href;}},true);</script>"
    );
    match html.rfind("</body>") {
        Some(at) => html.insert_str(at, &script),
        None => html.push_str(&script),
    }
}

/// The post a request previews, when the signed-in user may see its preview: `?p=ID&preview=true`
/// (see [`preview_target`]) from a user who may edit the post. Anyone else gets what the URL
/// would give without the preview, a 404 for an unpublished post. The session is looked up only
/// for a request that asks for a preview, not on every page of the site.
struct Preview(Option<i64>);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for Preview {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let query = request.uri().query().map_or("", |query| query.as_str());
        let Some(id) = preview_target(query) else {
            return Outcome::Success(Self(None));
        };
        if let (Outcome::Success(user), Outcome::Success(app)) = (
            request.guard::<AdminUser>().await,
            request.guard::<App>().await,
        ) && may_preview(&app, &user, id).await
        {
            return Outcome::Success(Self(Some(id)));
        }
        Outcome::Success(Self(None))
    }
}

/// The post a preview request is for: `preview=true` with `p` or `page_id` (the links
/// `get_preview_post_link` makes for a draft, a page and a custom type).
fn preview_target(query: &str) -> Option<i64> {
    let query = Query::parse(query);
    if query.get("preview") != Some("true") {
        return None;
    }
    query
        .get("p")
        .or_else(|| query.get("page_id"))
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| *id > 0)
}

#[cfg(test)]
mod tests {
    use super::{keep_preview, preview_target};

    #[test]
    fn a_theme_preview_keeps_its_argument_on_links() {
        let mut html = "<html><body><a href=\"/\">x</a></body></html>".to_owned();
        keep_preview(&mut html, "default");
        assert!(html.contains("searchParams.set('customize_theme','default')"));
        assert!(html.ends_with("</script></body></html>"));
    }

    #[test]
    fn a_preview_names_its_post() {
        assert_eq!(preview_target("p=5&preview=true"), Some(5));
        assert_eq!(preview_target("page_id=12&preview=true"), Some(12));
        assert_eq!(preview_target("post_type=book&p=7&preview=true"), Some(7));
        assert_eq!(preview_target("p=5"), None);
        assert_eq!(preview_target("p=5&preview=false"), None);
        assert_eq!(preview_target("p=x&preview=true"), None);
        assert_eq!(preview_target("preview=true"), None);
    }
}
