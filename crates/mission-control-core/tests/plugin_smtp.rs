//! MC-T49: the `smtp` import is gated by the manifest's `smtp` permission, like `http` and `env`.
//! The sample is `tests/plugins/smtp_import.wat`.

use std::sync::Arc;

use mission_control_core::hooks::Hooks;
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{HostError, Manifest, Permission, PluginHost};
use mission_control_testing::{create_users_table, database};

fn sample() -> Vec<u8> {
    let path = format!(
        "{}/tests/plugins/smtp_import.wat",
        env!("CARGO_MANIFEST_DIR")
    );
    wat::parse_file(&path).unwrap_or_else(|e| panic!("compiles {path}: {e}"))
}

fn manifest(extra: &str) -> Manifest {
    Manifest::parse(&format!(
        "slug = \"smtp-sample\"\nname = \"Sample\"\nversion = \"1.0.0\"\n\
         license = \"GPL-2.0-or-later\"\nrequires = \"0.1\"\n{extra}\n"
    ))
    .expect("a valid manifest")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_without_the_smtp_permission_cannot_import_smtp_send() {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.expect("migrates");
    let host = PluginHost::new(Arc::new(Hooks::new()), test.shared()).expect("starts the host");
    match host.load(manifest(""), &sample()).expect_err("refused") {
        HostError::MissingPermission { import, permission } => {
            assert_eq!(permission, Permission::Smtp);
            assert!(import.contains("smtp"), "{import}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_smtp_permission_is_in_the_manifest_names() {
    assert_eq!(Permission::Smtp.as_str(), "smtp");
    let m = manifest("permissions = [\"smtp\"]");
    assert_eq!(m.permissions, vec![Permission::Smtp]);
}
