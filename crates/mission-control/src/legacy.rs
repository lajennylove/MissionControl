//! The admin's old `.php`-style addresses, kept only as permanent redirects.
//!
//! Mission Control has no PHP, so its admin addresses carry no `.php`: the installer is at
//! `/mc-admin/install`, the media endpoints at `/mc-admin/admin-ajax` and
//! `/mc-admin/async-upload`, the profile at `/mc-admin/profile` and the sign-in at
//! `/mc-admin/login` (WordPress's `install.php`, `admin-ajax.php`, `async-upload.php`,
//! `profile.php` and `wp-login.php`, without the extension). Each old address answers `301 Moved
//! Permanently` to its new one, keeping the query string. A trailing slash (`/mc-admin/install/`) needs no
//! route of its own: Rocket matches it to the same route as the address without it.
//!
//! The routes are plain routes, not behind the admin's sign-in, so a signed-out visitor, setup
//! mode and an admin that is not mounted all get the redirect. A request that is not a `GET` or a
//! `HEAD` gets `308 Permanent Redirect`, so a client that still posts to an old address repeats
//! the same method and body at the new one (a `301` would turn it into a `GET`).

use rocket::http::Method;
use rocket::http::uri::Origin;
use rocket::response::Redirect;
use rocket::route::{Handler, Outcome, Route};
use rocket::{Data, Request};

/// Before every other route: the installed site's installer page (rank -40) and the admin's.
const LEGACY_RANK: isize = -50;

/// The methods the redirects answer.
const METHODS: [Method; 6] = [
    Method::Get,
    Method::Post,
    Method::Put,
    Method::Patch,
    Method::Delete,
    Method::Options,
];

/// Each address that is only a redirect, and the address it goes to.
pub const REDIRECTS: &[(&str, &str)] = &[
    ("/mc-admin/install.php", "/mc-admin/install"),
    ("/mc-admin/admin-ajax.php", "/mc-admin/admin-ajax"),
    ("/mc-admin/async-upload.php", "/mc-admin/async-upload"),
    ("/mc-admin/profile.php", "/mc-admin/profile"),
    ("/mc-admin/login.php", "/mc-admin/login"),
];

/// Redirects to `target`, with the request's query string.
#[derive(Clone, Copy)]
struct MovedTo {
    target: &'static str,
}

#[rocket::async_trait]
impl Handler for MovedTo {
    async fn handle<'r>(&self, request: &'r Request<'_>, _data: Data<'r>) -> Outcome<'r> {
        let address = match request.uri().query() {
            Some(query) => format!("{}?{}", self.target, query.as_str()),
            None => self.target.to_owned(),
        };
        let origin = Origin::parse_owned(address)
            .unwrap_or_else(|_| Origin::parse(self.target).expect("a valid path"));
        let redirect = if matches!(request.method(), Method::Get | Method::Head) {
            Redirect::moved(origin)
        } else {
            Redirect::permanent(origin)
        };
        Outcome::from(request, redirect)
    }
}

/// The redirect routes of [`REDIRECTS`], mounted at `/`, at a rank before every other route.
pub fn routes() -> Vec<Route> {
    REDIRECTS
        .iter()
        .flat_map(|(old, new)| {
            METHODS
                .into_iter()
                .map(move |method| Route::ranked(LEGACY_RANK, method, old, MovedTo { target: new }))
        })
        .collect()
}
