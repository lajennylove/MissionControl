//! The WIT glue: the `plugin` world of `wit/mission-control.wit`. The imports are `hooks`,
//! `http`, `env` and `smtp`, the ones the manifest grants. Everything else is in `transport`.

use crate::emailit::{HttpRequest, HttpResponse};
use crate::settings::{Auth, Encryption};
use crate::smtp::Call;
use crate::transport::{self, Io};

wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use exports::mission_control::plugin::handler::Guest;
use mission_control::plugin::{config, hooks, http, smtp as wit_smtp};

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
        headers: res.headers,
        body: String::from_utf8_lossy(&res.body).into_owned(),
    }
}

fn to_wit_smtp(call: Call) -> wit_smtp::Config {
    wit_smtp::Config {
        host: call.host,
        port: call.port,
        encryption: match call.encryption {
            Encryption::None => wit_smtp::Encryption::None,
            Encryption::StartTls => wit_smtp::Encryption::Starttls,
            Encryption::Ssl => wit_smtp::Encryption::Tls,
        },
        username: call.username,
        password_env: call.password_env,
        auth: match call.auth {
            Auth::Plain => wit_smtp::AuthMechanism::Plain,
            Auth::Login => wit_smtp::AuthMechanism::Login,
        },
    }
}

impl Guest for Plugin {
    fn init() -> Result<(), String> {
        hooks::add_filter(transport::FILTER, 10)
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
        let env_get = |key: &str| config::config_get(key);
        let http_call =
            |req: HttpRequest| http::http_request(&to_wit_request(req)).map(from_wit_response);
        let smtp_call = |call: Call| {
            let message = call.message_json.clone();
            wit_smtp::smtp_send(&to_wit_smtp(call), &message)
        };
        let io = Io {
            env: &env_get,
            http: &http_call,
            smtp: &smtp_call,
        };
        transport::apply_filter(&name, &value_json, &io)
    }
}

export!(Plugin);
