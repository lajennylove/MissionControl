//! The bundled folders the installer copies into the install folder, as WordPress ships its
//! default themes and plugins in the install: the themes (`themes/`) and the plugins
//! (`plugins/`), each embedded in the binary at build time (`build.rs`).
//!
//! [`copy_missing`] writes each bundled folder whose slug is not in the install folder yet. A
//! folder already there is never overwritten: the owner's copy stays. The copy writes files only;
//! it never changes a setting, so a bundled plugin copied in is inactive until it is activated
//! (as WordPress ships Akismet and Hello Dolly inactive).

use std::fs;
use std::io;
use std::path::Path;

/// One bundled file: its path, starting with the folder's slug, and its bytes.
pub type Entry = (&'static str, &'static [u8]);

/// One folder of the bundle: its slug, and its files as `(path inside the folder, bytes)`.
type Folder = (&'static str, Vec<(&'static str, &'static [u8])>);

/// The suffix of the folder a bundled folder is written to before it is renamed into place, so
/// an interrupted copy never leaves a half folder that looks installed.
const PARTIAL_SUFFIX: &str = ".installing";

/// Copies each bundled folder that `dir` does not have yet into `dir`, and logs one line per
/// folder copied (`kind` names what it is in the line: "theme", "plugin"). Creates `dir` only
/// when there is something to copy. Returns the slugs copied, sorted.
///
/// # Errors
///
/// Fails with the first file-system error. A folder copied before it stays; a folder that was
/// interrupted is removed on the next call.
pub fn copy_missing(entries: &[Entry], dir: &Path, kind: &str) -> io::Result<Vec<String>> {
    let mut copied = Vec::new();
    for (slug, files) in group(entries) {
        let target = dir.join(slug);
        // `symlink_metadata`: an entry that is a link counts as present, and is left alone.
        if target.symlink_metadata().is_ok() {
            continue;
        }
        fs::create_dir_all(dir)?;
        let partial = dir.join(format!("{slug}{PARTIAL_SUFFIX}"));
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
        log::info!("Copied the bundled {kind} `{slug}` into {}.", dir.display());
        copied.push(slug.to_owned());
    }
    Ok(copied)
}

/// The start-up repair: [`copy_missing`], with a failure logged rather than returned, so the
/// start goes on (the front end then falls back to the default theme, or stops with its own
/// error).
pub fn restore_at_start(entries: &[Entry], dir: &Path, kind: &str) {
    if let Err(e) = copy_missing(entries, dir, kind) {
        log::error!(
            "The bundled {kind}s could not be copied into {}: {e}",
            dir.display()
        );
    }
}

/// The entries grouped by slug (the first path component), each with its path inside the
/// folder, sorted by slug.
fn group(entries: &[Entry]) -> Vec<Folder> {
    let mut slugs: Vec<Folder> = Vec::new();
    for (path, bytes) in entries {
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

    const FAKE: &[Entry] = &[
        ("fake/plugin.toml", b"name = \"Fake\"\n"),
        ("fake/src/lib.rs", b"// fake\n"),
    ];

    #[test]
    fn an_empty_list_copies_nothing_and_creates_no_folder() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        assert!(copy_missing(&[], &plugins, "plugin").unwrap().is_empty());
        assert!(!plugins.exists());
    }

    #[test]
    fn a_bundled_folder_is_copied_once_with_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        assert_eq!(
            copy_missing(FAKE, &plugins, "plugin").unwrap(),
            vec!["fake".to_owned()]
        );
        assert!(plugins.join("fake").join("plugin.toml").is_file());
        assert!(plugins.join("fake").join("src").join("lib.rs").is_file());
        assert!(!plugins.join("fake.installing").exists());
        assert!(copy_missing(FAKE, &plugins, "plugin").unwrap().is_empty());
    }

    #[test]
    fn an_existing_folder_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        fs::create_dir_all(plugins.join("fake")).unwrap();
        fs::write(
            plugins.join("fake").join("plugin.toml"),
            "name = \"Owner\"\n",
        )
        .unwrap();
        assert!(copy_missing(FAKE, &plugins, "plugin").unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(plugins.join("fake").join("plugin.toml")).unwrap(),
            "name = \"Owner\"\n"
        );
        assert!(!plugins.join("fake").join("src").exists());
    }
}
