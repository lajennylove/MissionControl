//! The bundled themes, copied into the install folder by the installer (WordPress ships its
//! default themes in the install and makes them available at install time, so the owner copies
//! nothing by hand).
//!
//! The themes are embedded in the binary at build time (`build.rs`), so a binary copied anywhere
//! carries them. [`copy_missing`] writes each bundled theme whose folder is not in the install's
//! `themes/` folder yet. A theme already there is never overwritten: the owner's copy stays.

use std::fs;
use std::io;
use std::path::Path;

include!(concat!(env!("OUT_DIR"), "/bundled_themes.rs"));

/// The suffix of the folder a theme is written to before it is renamed into place, so an
/// interrupted copy never leaves a half theme folder that looks installed.
const PARTIAL_SUFFIX: &str = ".installing";

/// Copies each bundled theme that `themes_dir` does not have yet into `themes_dir`, creating the
/// folder when it is missing. Returns the slugs copied, sorted.
///
/// # Errors
///
/// Fails with the first file-system error. A theme copied before it stays; a theme that was
/// interrupted is removed on the next call.
pub fn copy_missing(themes_dir: &Path) -> io::Result<Vec<String>> {
    fs::create_dir_all(themes_dir)?;
    let mut copied = Vec::new();
    for (slug, files) in by_slug() {
        let target = themes_dir.join(slug);
        // `symlink_metadata`: an entry that is a link counts as present, and is left alone.
        if target.symlink_metadata().is_ok() {
            continue;
        }
        let partial = themes_dir.join(format!("{slug}{PARTIAL_SUFFIX}"));
        if partial.symlink_metadata().is_ok() {
            fs::remove_dir_all(&partial)?;
        }
        for (path, bytes) in files {
            let file = partial.join(path);
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(file, bytes)?;
        }
        fs::rename(&partial, &target)?;
        log::info!(
            "Copied the bundled theme `{slug}` into {}.",
            themes_dir.display()
        );
        copied.push(slug.to_owned());
    }
    Ok(copied)
}

/// The start-up repair: copies in any bundled theme the install's `themes/` folder is missing,
/// as [`copy_missing`] does (a theme folder that exists is never touched). This is how an install
/// made before the installer shipped its themes gets them. A failure is logged and does not stop
/// the start: the front end then falls back to the default theme, or stops with its own error.
pub fn restore_at_start(themes_dir: &Path) {
    if let Err(e) = copy_missing(themes_dir) {
        log::error!(
            "The bundled themes could not be copied into {}: {e}",
            themes_dir.display()
        );
    }
}

/// One bundled file: its path inside the theme folder, and its bytes.
type ThemeFile = (&'static str, &'static [u8]);

/// One bundled theme: its slug and its files.
type ThemeFiles = (&'static str, Vec<ThemeFile>);

/// The bundled files grouped by theme slug (the first path component), each with its path
/// inside the theme folder, sorted by slug.
fn by_slug() -> Vec<ThemeFiles> {
    let mut slugs: Vec<ThemeFiles> = Vec::new();
    for (path, bytes) in BUNDLED_THEMES {
        let Some((slug, inside)) = path.split_once('/') else {
            continue;
        };
        match slugs.iter_mut().find(|(s, _)| *s == slug) {
            Some((_, files)) => files.push((inside, bytes)),
            None => slugs.push((slug, vec![(inside, bytes)])),
        }
    }
    slugs.sort_by_key(|(slug, _)| *slug);
    slugs
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let slugs = by_slug();
        assert!(slugs.iter().any(|(slug, _)| *slug == "twentytwentysix"));
        assert!(slugs.iter().any(|(slug, _)| *slug == "default"));
        for (slug, files) in &slugs {
            assert!(
                files.iter().any(|(path, _)| *path == "theme.toml"),
                "{slug} has a theme.toml"
            );
        }
    }
}
