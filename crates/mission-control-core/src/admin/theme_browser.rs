//! What the Themes screen's theme browser shows (WordPress's `themes.php` grid): one card per
//! installed theme, from the themes folder and the `stylesheet` option. The `mission-control`
//! crate renders the cards in both admin themes (`admin::theme_browser`); nothing here needs
//! Rocket.
//!
//! - A card is a theme's name, version, author, screenshot, and whether it is active. Its
//!   details (the description, the tags, the parent theme and the widget areas the theme
//!   declares) are what WordPress's Theme Details dialog shows.
//! - The screenshot is the theme folder's `screenshot.png` (or `.jpg`, `.jpeg`, `.gif`, `.webp`,
//!   in WordPress's order), as `WP_Theme::get_screenshot` finds it. A theme without one has a
//!   blank card.
//! - **Live Preview** shows the site's front end with a theme applied without activating it.
//!   The front end reads [`PREVIEW_PARAM`] (WordPress's `customize_theme` query argument) and
//!   previews that theme only for a user with [`PREVIEW_CAPABILITY`]; nothing in this module or
//!   in the preview writes an option, so the stored active theme never changes except by
//!   Activate ([`activate_theme`](super::activate_theme)).

use std::path::{Path, PathBuf};

use orbit_orm::{Database, Error};

use super::appearance::{active_theme_slug, installed_themes};
use crate::front::is_theme_slug;
use crate::theme::{Support, Theme, load_theme};

/// The query argument that previews a theme on the front end (WordPress's `customize_theme`).
pub const PREVIEW_PARAM: &str = "customize_theme";

/// The capability that allows a theme preview and Activate (`switch_themes`).
pub const PREVIEW_CAPABILITY: &str = "switch_themes";

/// The screenshot file names, in the order WordPress tries them.
pub const SCREENSHOT_EXTENSIONS: [&str; 5] = ["png", "gif", "jpg", "jpeg", "webp"];

/// The largest screenshot served, in bytes (4 MiB).
pub const MAX_SCREENSHOT_BYTES: u64 = 4 * 1024 * 1024;

/// A theme's card and details on the Themes screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeCard {
    /// The theme's slug (its folder's name).
    pub slug: String,
    /// The theme's name.
    pub name: String,
    /// The version, empty when the manifest has none.
    pub version: String,
    /// The author, empty when the manifest has none.
    pub author: String,
    /// The author's web site, when the manifest has an http(s) one.
    pub author_uri: Option<String>,
    /// The description, empty when the manifest has none.
    pub description: String,
    /// The tags of the manifest, in order.
    pub tags: Vec<String>,
    /// The parent theme's name, for a child theme.
    pub parent: Option<String>,
    /// The theme's features, as the details list them.
    pub features: Vec<String>,
    /// The widget areas the theme declares (and its parent's): `(id, name)`.
    pub areas: Vec<(String, String)>,
    /// Whether the theme has a screenshot file.
    pub has_screenshot: bool,
    /// Whether this is the site's front theme.
    pub active: bool,
}

/// The cards of the themes in `themes_dir`, sorted by name, the active theme marked.
///
/// # Errors
///
/// The database's error when the `stylesheet` option cannot be read.
pub async fn theme_cards(db: &Database, themes_dir: &Path) -> Result<Vec<ThemeCard>, Error> {
    let active = active_theme_slug(db).await?;
    Ok(installed_themes(themes_dir)
        .iter()
        .map(|theme| card_of(theme, &active))
        .collect())
}

fn card_of(theme: &Theme, active: &str) -> ThemeCard {
    let manifest = theme.manifest();
    ThemeCard {
        slug: theme.slug().to_owned(),
        name: manifest.name.clone(),
        version: manifest.version.clone().unwrap_or_default(),
        author: manifest.author.clone().unwrap_or_default(),
        author_uri: manifest
            .author_uri
            .clone()
            .filter(|uri| uri.starts_with("https://") || uri.starts_with("http://")),
        description: manifest.description.clone().unwrap_or_default(),
        tags: manifest.tags.clone(),
        parent: theme.parent().map(|p| p.manifest().name.clone()),
        features: manifest
            .supports
            .iter()
            .map(|s| feature_label(*s))
            .collect(),
        areas: theme
            .sidebars()
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect(),
        has_screenshot: screenshot_file(theme.dir()).is_some(),
        active: theme.slug() == active,
    }
}

/// A feature as the details name it.
fn feature_label(feature: Support) -> String {
    match feature {
        Support::AutomaticFeedLinks => "Automatic feed links",
        Support::CustomBackground => "Custom background",
        Support::CustomHeader => "Custom header",
        Support::CustomLogo => "Custom logo",
        Support::EditorStyles => "Editor styles",
        Support::Html5 => "HTML5 markup",
        Support::Menus => "Menus",
        Support::PostFormats => "Post formats",
        Support::PostThumbnails => "Featured images",
        Support::ResponsiveEmbeds => "Responsive embeds",
        Support::TitleTag => "Title tag",
        Support::Widgets => "Widgets",
    }
    .to_owned()
}

/// The screenshot file in a theme's folder: `screenshot.{ext}`, a regular file (a link is not
/// followed) of at most [`MAX_SCREENSHOT_BYTES`].
fn screenshot_file(dir: &Path) -> Option<PathBuf> {
    SCREENSHOT_EXTENSIONS.iter().find_map(|ext| {
        let path = dir.join(format!("screenshot.{ext}"));
        let meta = std::fs::symlink_metadata(&path).ok()?;
        (meta.is_file() && meta.len() <= MAX_SCREENSHOT_BYTES).then_some(path)
    })
}

/// The screenshot of the theme `slug` in `themes_dir`: its file and its media type; `None` for a
/// slug that is not a theme's folder name, a theme that does not load, or one without a
/// screenshot.
pub fn theme_screenshot(themes_dir: &Path, slug: &str) -> Option<(PathBuf, &'static str)> {
    if !is_theme_slug(slug) {
        return None;
    }
    let theme = load_theme(&themes_dir.join(slug)).ok()?;
    let path = screenshot_file(theme.dir())?;
    let media_type = match path.extension()?.to_str()? {
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return None,
    };
    Some((path, media_type))
}

/// The theme `slug` of `themes_dir` for a preview, or `None` (the preview is ignored) when the
/// slug is not a theme's folder name or the theme does not load.
pub fn preview_theme(themes_dir: &Path, slug: &str) -> Option<Theme> {
    if !is_theme_slug(slug) {
        return None;
    }
    load_theme(&themes_dir.join(slug)).ok()
}
