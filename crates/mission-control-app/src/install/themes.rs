//! The bundled themes, copied into the install folder's `themes/` folder by the installer and at
//! start-up (WordPress ships its default themes in the install). The copy is [`bundle`]'s: a
//! theme folder that exists is never overwritten.

use std::io;
use std::path::Path;

use super::bundle;

include!(concat!(env!("OUT_DIR"), "/bundled_themes.rs"));

/// Copies each bundled theme that `themes_dir` does not have yet (see [`bundle::copy_missing`]).
///
/// # Errors
///
/// Fails with the first file-system error.
pub fn copy_missing(themes_dir: &Path) -> io::Result<Vec<String>> {
    bundle::copy_missing(BUNDLED_THEMES, themes_dir, "theme")
}

/// The start-up repair for themes (see [`bundle::restore_at_start`]).
pub fn restore_at_start(themes_dir: &Path) {
    bundle::restore_at_start(BUNDLED_THEMES, themes_dir, "theme");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn copy_missing_writes_the_bundled_themes_and_keeps_an_owners_theme() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        // The owner's own copy of the default theme is kept as it is.
        fs::create_dir_all(themes.join("default")).unwrap();
        fs::write(
            themes.join("default").join("theme.toml"),
            "name = \"Mine\"\n",
        )
        .unwrap();

        let copied = copy_missing(&themes).unwrap();
        assert_eq!(copied, vec!["twentytwentysix".to_owned()]);
        assert_eq!(
            fs::read_to_string(themes.join("default").join("theme.toml")).unwrap(),
            "name = \"Mine\"\n"
        );
        assert!(themes.join("twentytwentysix").join("theme.toml").is_file());
        assert!(!themes.join("twentytwentysix.installing").exists());
        // A second call copies nothing.
        assert!(copy_missing(&themes).unwrap().is_empty());
    }

    #[test]
    fn the_bundled_themes_have_a_manifest_each() {
        for slug in ["twentytwentysix", "default"] {
            let manifest = format!("{slug}/theme.toml");
            assert!(
                BUNDLED_THEMES.iter().any(|(path, _)| *path == manifest),
                "{slug} has a theme.toml"
            );
        }
    }
}
