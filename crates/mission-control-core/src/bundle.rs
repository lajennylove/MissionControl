//! The bundled themes and plugins: the folders the binary ships, which the installer copies into
//! the install folder, and which the app restores at start-up when they are missing (WordPress
//! ships its default themes and plugins in the install).
//!
//! A bundle is two lists of files, one entry per file, with the path starting with the folder's
//! slug (`twentytwentysix/theme.toml`). The binary embeds them (the app crate's `build.rs`).
//!
//! The state is one option, [`BUNDLED_ITEMS_OPTION`], with two lists of keys, `theme:<slug>` and
//! `plugin:<slug>`:
//!
//! - `installed`: the bundled items the install has taken (at install, and once restored). An
//!   item is new when it is not in this list.
//! - `deleted`: the items the owner deleted. They are never restored.
//!
//! [`restore`] copies in each bundled item that is missing and not deleted: a missing item that
//! was installed, and a new one (an upgrade's), alike. A folder that exists is never overwritten.
//! [`record_deleted`] is called when the owner deletes a plugin (the Plugins screen's Delete).

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use orbit_orm::Database;
use serde_json::{Value, json};

use crate::content::{MetaError, get_option, set_option};

/// One bundled file: its path, starting with the folder's slug, and its bytes.
pub type Entry = (&'static str, &'static [u8]);

/// The bundled themes and plugins.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bundle {
    /// The bundled theme folders' files.
    pub themes: &'static [Entry],
    /// The bundled plugin folders' files.
    pub plugins: &'static [Entry],
}

/// The option that holds the bundled items the install has taken, and the ones the owner
/// deleted.
pub const BUNDLED_ITEMS_OPTION: &str = "bundled_items";

/// The suffix of the folder a bundled folder is written to before it is renamed into place, so
/// an interrupted copy never leaves a half folder that looks installed.
const PARTIAL_SUFFIX: &str = ".installing";

/// The state of the bundled items, as stored in [`BUNDLED_ITEMS_OPTION`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct State {
    /// The keys (`theme:<slug>`, `plugin:<slug>`) of the items the install has taken.
    pub installed: BTreeSet<String>,
    /// The keys of the items the owner deleted: never restored.
    pub deleted: BTreeSet<String>,
}

impl State {
    fn to_json(&self) -> Value {
        json!({
            "installed": self.installed.iter().collect::<Vec<_>>(),
            "deleted": self.deleted.iter().collect::<Vec<_>>(),
        })
    }

    /// Reads the state leniently: a value that is not an object, or a list that is not a list
    /// of text, counts as empty.
    fn from_json(value: Option<&Value>) -> Self {
        let keys = |name: &str| -> BTreeSet<String> {
            value
                .and_then(|v| v.get(name))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            installed: keys("installed"),
            deleted: keys("deleted"),
        }
    }
}

/// Why [`restore`] failed.
#[derive(Debug)]
pub enum RestoreError {
    /// The state could not be read or saved.
    State(MetaError),
    /// A bundled folder could not be copied.
    Copy(io::Error),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State(e) => write!(f, "the bundled items' state could not be saved: {e}"),
            Self::Copy(e) => write!(f, "a bundled folder could not be copied: {e}"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// The state of the bundled items: empty when none is recorded (an install from before the
/// state existed).
///
/// # Errors
///
/// Fails with the database's error.
pub async fn state(db: &Database) -> Result<State, MetaError> {
    Ok(State::from_json(
        get_option(db, BUNDLED_ITEMS_OPTION).await?.as_ref(),
    ))
}

async fn save(db: &Database, state: &State) -> Result<(), MetaError> {
    set_option(db, BUNDLED_ITEMS_OPTION, &state.to_json()).await
}

/// The key of a bundled item, `theme:<slug>` or `plugin:<slug>`.
fn key(kind: &str, slug: &str) -> String {
    format!("{kind}:{slug}")
}

/// Records every bundled item as installed (the installer calls this once, at the end of an
/// install). The deleted items are kept.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn record_installed(db: &Database, bundle: &Bundle) -> Result<(), MetaError> {
    let mut state = state(db).await?;
    for slug in slugs(bundle.themes) {
        state.installed.insert(key("theme", slug));
    }
    for slug in slugs(bundle.plugins) {
        state.installed.insert(key("plugin", slug));
    }
    save(db, &state).await
}

/// Records that the owner deleted the item `slug` of `kind` (`"theme"` or `"plugin"`), so that
/// [`restore`] never brings it back.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn record_deleted(db: &Database, kind: &str, slug: &str) -> Result<(), MetaError> {
    let mut state = state(db).await?;
    state.deleted.insert(key(kind, slug));
    save(db, &state).await
}

/// The start-up restore: copies in each bundled theme and plugin that is missing and not deleted
/// by the owner, and records the new ones as installed. A folder that exists is never touched.
/// Returns the keys of the items restored, `theme:<slug>` or `plugin:<slug>`.
///
/// # Errors
///
/// Fails with the first copy or state error. What was restored before it stays restored.
pub async fn restore(
    db: &Database,
    themes_dir: &Path,
    plugins_dir: &Path,
    bundle: &Bundle,
) -> Result<Vec<String>, RestoreError> {
    let mut state = state(db).await.map_err(RestoreError::State)?;
    let before = state.clone();
    let mut restored = Vec::new();
    for (kind, dir, entries) in [
        ("theme", themes_dir, bundle.themes),
        ("plugin", plugins_dir, bundle.plugins),
    ] {
        for slug in slugs(entries) {
            let item = key(kind, slug);
            if state.deleted.contains(&item) {
                continue;
            }
            // An existing folder is kept as it is, and counts as installed.
            if dir.join(slug).symlink_metadata().is_err() {
                let only: Vec<Entry> = entries
                    .iter()
                    .filter(|(path, _)| path.split('/').next() == Some(slug))
                    .copied()
                    .collect();
                copy_missing(&only, dir, kind).map_err(RestoreError::Copy)?;
                restored.push(item.clone());
            }
            state.installed.insert(item);
        }
    }
    if state != before {
        save(db, &state).await.map_err(RestoreError::State)?;
    }
    Ok(restored)
}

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

/// One folder of the bundle: its slug, and its files as `(path inside the folder, bytes)`.
type Folder = (&'static str, Vec<(&'static str, &'static [u8])>);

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

/// The distinct slugs of `entries`, sorted.
fn slugs(entries: &[Entry]) -> Vec<&'static str> {
    group(entries).into_iter().map(|(slug, _)| slug).collect()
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

    #[test]
    fn the_state_reads_leniently() {
        assert_eq!(State::from_json(None), State::default());
        assert_eq!(State::from_json(Some(&json!("nonsense"))), State::default());
        let s = State::from_json(Some(
            &json!({"installed": ["theme:a", 3], "deleted": ["plugin:b"]}),
        ));
        assert!(s.installed.contains("theme:a") && s.installed.len() == 1);
        assert!(s.deleted.contains("plugin:b"));
    }
}
