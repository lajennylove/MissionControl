//! The bundled plugins, copied into the install folder's `plugins/` folder by the installer, as
//! WordPress ships Akismet and Hello Dolly in the install. A bundled plugin is copied in
//! inactive: the copy writes no setting, and the plugin runs only when it is activated (the
//! `active_plugins` option). The copy and the start-up restore are `mission_control_core::bundle`'s.
//!
//! The bundle is the repository's `plugins/` folder, and it is empty until a plugin is bundled.

use std::io;
use std::path::Path;

use mission_control_core::bundle;

include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));

/// The slugs of the bundled plugins, sorted.
pub fn bundled_slugs() -> Vec<&'static str> {
    let mut slugs: Vec<&str> = BUNDLED_PLUGINS
        .iter()
        .filter_map(|(path, _)| path.split_once('/').map(|(slug, _)| slug))
        .collect();
    slugs.sort_unstable();
    slugs.dedup();
    slugs
}

/// Copies each bundled plugin that `plugins_dir` does not have yet (see
/// [`bundle::copy_missing`]). Writes no setting: the copied plugins are inactive.
///
/// # Errors
///
/// Fails with the first file-system error.
pub fn copy_missing(plugins_dir: &Path) -> io::Result<Vec<String>> {
    bundle::copy_missing(BUNDLED_PLUGINS, plugins_dir, "plugin")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_bundle_copies_exactly_its_plugins_and_no_others() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let copied = copy_missing(&plugins).unwrap();
        assert_eq!(
            copied,
            bundled_slugs()
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;
    use mission_control_core::plugins::Manifest;

    #[test]
    fn each_bundled_plugin_folder_is_named_for_its_manifest_slug() {
        for slug in bundled_slugs() {
            let (_, bytes) = BUNDLED_PLUGINS
                .iter()
                .find(|(path, _)| *path == format!("{slug}/plugin.toml"))
                .unwrap_or_else(|| panic!("{slug} has no plugin.toml"));
            let manifest = Manifest::parse_bytes(bytes).expect("the manifest parses");
            assert_eq!(
                manifest.slug, slug,
                "the folder `{slug}` names another slug"
            );
        }
    }

    #[test]
    fn each_bundled_plugin_ships_its_module() {
        for slug in bundled_slugs() {
            assert!(
                BUNDLED_PLUGINS
                    .iter()
                    .any(|(path, _)| *path == format!("{slug}/plugin.wasm")),
                "the bundled `{slug}` has no plugin.wasm"
            );
        }
    }
}
