//! The requests that fire hooks: `mc_admin_init` on each admin request and `mc_rest_api_init`
//! before the first REST request is answered.
//!
//! WordPress runs `admin_init` on every `wp-admin` load (`wp-admin/admin.php:180`) and
//! `rest_api_init` when the REST server is first built for a request
//! (`wp-includes/rest-api.php:657`). A fairing is Rocket's place for work that runs before the
//! route, as a Laravel middleware is.

use std::sync::Arc;

use mission_control_core::hooks::Hooks;
use mission_control_core::hooks::admin::AdminInit;
use mission_control_core::hooks::names::{MC_ADMIN_INIT, MC_REST_API_INIT};
use mission_control_core::hooks::payloads::RestApiInit;
use mission_control_core::rest::RestRoutes;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::tokio::sync::OnceCell;
use rocket::{Data, Request};

use crate::ADMIN_PATH;

/// Fires `mc_admin_init` and `mc_rest_api_init`.
#[derive(Default)]
pub(crate) struct RequestHooks {
    rest: OnceCell<()>,
}

#[rocket::async_trait]
impl Fairing for RequestHooks {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control request hooks",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut Data<'_>) {
        let Some(hooks) = request.rocket().state::<Arc<Hooks>>() else {
            return;
        };
        let path = request.uri().path().as_str().to_owned();
        let admin = ADMIN_PATH.trim_end_matches('/');
        if path == admin || path.starts_with(&format!("{admin}/")) {
            hooks.mc_do_action(MC_ADMIN_INIT, AdminInit { path }).await;
        } else if request.uri().path().segments().next() == Some("mc-json") {
            let Some(routes) = request.rocket().state::<Arc<RestRoutes>>() else {
                return;
            };
            self.rest
                .get_or_init(|| async {
                    hooks
                        .mc_do_action(
                            MC_REST_API_INIT,
                            RestApiInit {
                                routes: Arc::clone(routes),
                            },
                        )
                        .await;
                })
                .await;
        }
    }
}
