//! The owner deletes a bundled plugin: the deletion is recorded, the folder goes, and the
//! start-up restore never brings it back (the record is what the restore checks).

use std::io::Write;
use std::sync::Arc;

use mission_control_core::bundle::{self, Bundle};
use mission_control_core::migrations::migrator;
use mission_control_core::plugins::{MANIFEST_FILE, MODULE_FILE, PluginLimits, Plugins};
use mission_control_core::rest::posts::PostTypes;
use mission_control_core::rest::terms::Taxonomies;
use mission_control_core::types::Registry;
use mission_control_testing::{create_users_table, scratch_database};
use orbit_orm::Database;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// The bundled plugin the test deletes: a folder `bundled-plugin` in the bundle.
const BUNDLED: &[(&str, &[u8])] = &[("bundled-plugin/plugin.toml", b"name = \"Bundled\"\n")];

/// A migrator module with no migrations, as the plugin tests build them.
fn module() -> Vec<u8> {
    let path = format!("{}/tests/plugins/migrator.wat", env!("CARGO_MANIFEST_DIR"));
    let template = std::fs::read_to_string(&path).expect("reads the template");
    let text = "[]";
    let escaped: String = text.bytes().map(|b| format!("\\{b:02x}")).collect();
    let wat = template
        .replace("@JSON@", &escaped)
        .replace("@LEN@", &text.len().to_string());
    wat::parse_str(&wat).expect("compiles the template")
}

fn plugin_zip(slug: &str) -> Vec<u8> {
    let toml = format!(
        "slug = \"{slug}\"\nname = \"Bundled\"\nversion = \"1.0.0\"\n\
         license = \"GPL-2.0-or-later\"\nrequires = \"0.1\"\npermissions = [\"migrations\"]\n"
    );
    let wasm = module();
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in [
        (format!("{slug}/{MANIFEST_FILE}"), toml.as_bytes()),
        (format!("{slug}/{MODULE_FILE}"), wasm.as_slice()),
    ] {
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_bundled_plugin_records_it_and_the_restore_never_brings_it_back() {
    let scratch = scratch_database("bundled_plugin_delete").await;
    let db = Database::connect(scratch.url()).await.expect("connects");
    create_users_table(&db).await;
    migrator()
        .unwrap()
        .run(&db)
        .await
        .expect("runs the core migrations");
    let db = Arc::new(db);
    let dir = tempfile::tempdir().unwrap();
    let plugins_dir = dir.path().join("plugins");
    let themes_dir = dir.path().join("themes");
    let plugins = Plugins::new(
        Arc::new(mission_control_core::hooks::Hooks::new()),
        Arc::clone(&db),
        Arc::new(Registry::new(
            Arc::new(PostTypes::new()),
            Arc::new(Taxonomies::new()),
        )),
        plugins_dir.clone(),
        PluginLimits::default(),
    )
    .expect("starts the plugin host");

    // The bundled plugin is installed (inactive) and restored at start-up.
    let bundle = Bundle {
        themes: &[],
        plugins: BUNDLED,
    };
    plugins
        .install(&plugin_zip("bundled-plugin"))
        .expect("installs the plugin");
    assert!(plugins_dir.join("bundled-plugin").is_dir());

    // The owner deletes it (the Plugins screen calls this delete).
    plugins
        .delete("bundled-plugin", false)
        .await
        .expect("deletes the inactive plugin");
    assert!(
        !plugins_dir.join("bundled-plugin").exists(),
        "the folder is removed"
    );
    assert!(
        bundle::state(&db)
            .await
            .unwrap()
            .deleted
            .contains("plugin:bundled-plugin"),
        "the deletion is recorded"
    );

    // The start-up restore skips the deleted plugin.
    let restored = bundle::restore(&db, &themes_dir, &plugins_dir, &bundle)
        .await
        .unwrap();
    assert!(restored.is_empty(), "{restored:?}");
    assert!(!plugins_dir.join("bundled-plugin").exists());
    db.close().await;
}
