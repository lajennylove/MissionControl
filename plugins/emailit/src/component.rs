//! The WIT glue: the `plugin` world of `wit/mission-control.wit`. Only the `hooks`, `http` and
//! `env` imports are used, the ones the manifest grants. Everything else is in `emailit.rs`.

use crate::emailit::{self, HttpRequest, HttpResponse};

wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use exports::mission_control::plugin::handler::Guest;
use mission_control::plugin::{env, hooks, http};

struct Plugin;

fn to_wit_request(req: HttpRequest) -> http::Request {
    http::Request {
        method: req.method.to_owned(),
        url: req.url,
        headers: req.headers,
        body: Some(req.body.into_bytes()),
    }
}

fn from_wit_response(res: http::Response) -> HttpResponse {
    HttpResponse {
        status: res.status,
        body: String::from_utf8_lossy(&res.body).into_owned(),
    }
}

impl Guest for Plugin {
    fn init() -> Result<(), String> {
        hooks::add_filter(emailit::FILTER, 10)
    }

    fn activate() -> Result<(), String> {
        Ok(())
    }

    fn deactivate() -> Result<(), String> {
        Ok(())
    }

    fn on_action(_name: String, _payload_json: String) -> Result<(), String> {
        Ok(())
    }

    fn apply_filter(
        name: String,
        value_json: String,
        _args_json: String,
    ) -> Result<String, String> {
        emailit::apply_filter(&name, &value_json, &|key| env::env_get(key), &|req| {
            http::http_request(&to_wit_request(req)).map(from_wit_response)
        })
    }
}

export!(Plugin);
