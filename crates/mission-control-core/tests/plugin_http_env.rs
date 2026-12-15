//! MC-T34: the host's `http` and `env` imports, gated by the manifest's permissions, `hosts` and
//! `env`. The sample plugins are in `tests/plugins/` (`http_caller.wat`, `env_reader.wat`).
//! Nothing here reaches the network: a request to a host the manifest lists is not made in a
//! test.

use std::sync::Arc;

use mission_control_core::hooks::Hooks;
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{
    HostError, HostPattern, Manifest, Permission, PluginHost, check_http_target,
};
use mission_control_testing::{create_users_table, database};

fn sample(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/plugins/{name}", env!("CARGO_MANIFEST_DIR"));
    wat::parse_file(&path).unwrap_or_else(|e| panic!("compiles {path}: {e}"))
}

fn manifest(slug: &str, extra: &str) -> Manifest {
    Manifest::parse(&format!(
        "slug = \"{slug}\"\nname = \"Sample\"\nversion = \"1.0.0\"\n\
         license = \"GPL-2.0-or-later\"\nrequires = \"0.1\"\n{extra}\n"
    ))
    .expect("a valid manifest")
}

async fn host() -> (mission_control_testing::TestDatabase, PluginHost) {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.expect("migrates");
    let host = PluginHost::new(Arc::new(Hooks::new()), test.shared()).expect("starts the host");
    (test, host)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_without_the_http_permission_cannot_import_http_request() {
    let (_test, host) = host().await;
    let error = host
        .load(manifest("http-denied", ""), &sample("http_caller.wat"))
        .expect_err("refused");
    match error {
        HostError::MissingPermission { import, permission } => {
            assert_eq!(permission, Permission::Http);
            assert!(import.contains("http"), "{import}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_to_a_host_the_manifest_does_not_list_is_refused() {
    let (_test, host) = host().await;
    let plugin = host
        .load(
            manifest(
                "http-unlisted",
                "permissions = [\"http\"]\nhosts = [\"api.listed.example\"]",
            ),
            &sample("http_caller.wat"),
        )
        .expect("loads");
    plugin.init().expect("init");
    let error = plugin.activate().expect_err("the request is refused");
    match error {
        HostError::Activation(message) => assert!(
            message.contains("`unlisted.example` is not in the `hosts`"),
            "{message}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_target_of_a_request_is_checked() {
    let hosts = vec![
        HostPattern {
            host: "api.listed.example".into(),
            subdomains: false,
            port: None,
        },
        HostPattern {
            host: "cdn.listed.example".into(),
            subdomains: true,
            port: Some(8443),
        },
    ];
    assert!(check_http_target("https://api.listed.example/v1/send", &hosts).is_ok());
    assert!(check_http_target("https://API.listed.example:443/x", &hosts).is_ok());
    assert!(check_http_target("https://a.cdn.listed.example:8443/x", &hosts).is_ok());
    for bad in [
        "http://api.listed.example/",
        "https://api.listed.example:8443/",
        "https://cdn.listed.example:8443/",
        "https://evil.example/",
        "https://api.listed.example.evil.example/",
        "https://user:pw@api.listed.example/",
        "https://127.0.0.1/",
        "ftp://api.listed.example/",
        "not a url",
    ] {
        assert!(check_http_target(bad, &hosts).is_err(), "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_without_the_env_permission_cannot_import_env_get() {
    let (_test, host) = host().await;
    let error = host
        .load(manifest("env-denied", ""), &sample("env_reader.wat"))
        .expect_err("refused");
    assert!(
        matches!(
            error,
            HostError::MissingPermission {
                permission: Permission::Env,
                ..
            }
        ),
        "{error:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn env_get_gives_only_the_listed_names() {
    // SAFETY: this is the only test of the process that touches these two names.
    unsafe {
        std::env::set_var("MC_T34_LISTED", "listed-value");
        std::env::set_var("MC_T34_UNLISTED", "secret");
    }
    let (_test, host) = host().await;
    let plugin = host
        .load(
            manifest(
                "env-reader",
                "permissions = [\"env\"]\nenv = [\"MC_T34_LISTED\"]",
            ),
            &sample("env_reader.wat"),
        )
        .expect("loads");
    plugin.init().expect("init");
    // The sample fails its activation with what it read: the listed value, and no leak.
    match plugin.activate().expect_err("reports what it read") {
        HostError::Activation(message) => assert_eq!(message, "listed-value"),
        other => panic!("{other:?}"),
    }

    unsafe { std::env::remove_var("MC_T34_LISTED") };
    let again = host
        .load(
            manifest(
                "env-reader-two",
                "permissions = [\"env\"]\nenv = [\"MC_T34_LISTED\"]",
            ),
            &sample("env_reader.wat"),
        )
        .expect("loads");
    again.init().expect("init");
    match again
        .activate()
        .expect_err("the listed variable is not set")
    {
        HostError::Activation(message) => assert_eq!(message, "listed-missing"),
        other => panic!("{other:?}"),
    }
    unsafe { std::env::remove_var("MC_T34_UNLISTED") };
}
