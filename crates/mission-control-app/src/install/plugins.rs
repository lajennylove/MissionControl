//! The bundled plugins, copied into the install folder's `plugins/` folder by the installer and
//! at start-up, as WordPress ships Akismet and Hello Dolly in the install. A bundled plugin is
//! copied in inactive: the copy writes no setting, and the plugin runs only when it is activated
//! (the `active_plugins` option). The copy is [`bundle`]'s: a plugin folder that exists is never
//! overwritten.
//!
//! The bundle is the repository's `plugins/` folder, and it is empty until a plugin is bundled.

use std::io;
use std::path::Path;

use super::bundle;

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

/// The start-up repair for plugins (see [`bundle::restore_at_start`]).
pub fn restore_at_start(plugins_dir: &Path) {
    bundle::restore_at_start(BUNDLED_PLUGINS, plugins_dir, "plugin");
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
