//! The robots.txt and .htaccess editor (SEOPress PRO's feature 19).
//!
//! **robots.txt** is served by the front end's `/robots.txt` route ([`robots_txt`]). Until the
//! owner saves text of their own it is WordPress's default (`do_robots`): every user agent kept
//! out of the admin but its `admin-ajax`, then, when the site is public and serves its sitemaps,
//! the `Sitemap:` line that `WP_Sitemaps::add_robots` adds. Saved text is served exactly as
//! written, as SEOPress's virtual robots.txt is. Saving the default text, or nothing, goes back
//! to the default, which keeps following the site's settings.
//!
//! **.htaccess** is the block of rules Mission Control manages, written as WordPress writes its
//! own (`save_mod_rewrite_rules`, `insert_with_markers`): between `# BEGIN WordPress` and
//! `# END WordPress`, the rest of the file untouched, and only when the site runs on Apache (or
//! LiteSpeed, which reads the same file; `$is_apache`), the file is writable (or, when it is
//! missing, its folder is and the permalinks need rewrite rules) and the markers are whole.
//! Otherwise the screen shows the rules and says why nothing was written. The file's name is fixed
//! and its folder is the site's own, so nothing is ever written elsewhere. The previous file is
//! kept as `.htaccess.mc-backup`, and the new one is written to a temporary file and renamed, so
//! a failed write leaves the old one whole.
//!
//! The text of both is the option [`OPTION`] ([`Settings`]).

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use crate::content::{MetaError, PermalinkStructure, get_option, set_option};

/// The option that holds the saved robots.txt and .htaccess text.
pub const OPTION: &str = "mc_seo_robots";

/// The most text either file accepts.
pub const MAX_BYTES: usize = 128 * 1024;

/// The saved text of the two files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The robots.txt text; empty is the default.
    pub robots_txt: String,
    /// The .htaccess rules last saved; empty until a save.
    pub htaccess: String,
}

impl Settings {
    /// Reads the saved text.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        let value = match get_option(db, OPTION).await {
            Ok(Some(value)) => value,
            Ok(None) | Err(MetaError::InvalidJson(_)) => return Ok(Self::default()),
            Err(MetaError::Database(e)) => return Err(e),
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Self {
            robots_txt: text("robots_txt"),
            htaccess: text("htaccess"),
        })
    }

    /// Stores the text.
    ///
    /// # Errors
    ///
    /// Fails with the database's error.
    pub async fn save(&self, db: &Database) -> Result<(), Error> {
        let value = json!({"robots_txt": self.robots_txt, "htaccess": self.htaccess});
        match set_option(db, OPTION, &value).await {
            Ok(()) => Ok(()),
            Err(MetaError::Database(e)) => Err(e),
            Err(MetaError::InvalidJson(e)) => Err(Error::Database(
                orbit_orm::__sqlx::Error::Protocol(e.to_string()),
            )),
        }
    }
}

/// Text with Windows line breaks as `\n`, as a browser's textarea may send it.
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// WordPress's default robots.txt (`do_robots` and `WP_Sitemaps::add_robots`): `admin_path` is
/// the admin's address (`/mc-admin`), `sitemap` the sitemap index's address when the site is
/// public and serves its sitemaps.
pub fn default_text(admin_path: &str, sitemap: Option<&str>) -> String {
    let admin = admin_path.trim_end_matches('/');
    let mut out = format!("User-agent: *\nDisallow: {admin}/\nAllow: {admin}/admin-ajax\n");
    if let Some(sitemap) = sitemap {
        out.push_str(&format!("\nSitemap: {sitemap}\n"));
    }
    out
}

async fn text_option(db: &Database, name: &str) -> Result<String, Error> {
    match get_option(db, name).await {
        Ok(Some(Value::String(s))) => Ok(s),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(String::new()),
        Err(MetaError::Database(e)) => Err(e),
    }
}

/// The default text for this site: the sitemap line follows the site's settings.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn default_for_site(db: &Database, admin_path: &str) -> Result<String, Error> {
    let public = match get_option(db, "blog_public").await {
        Ok(Some(Value::String(s))) => !matches!(s.as_str(), "" | "0"),
        Ok(Some(Value::Number(n))) => n.as_i64() != Some(0),
        Ok(Some(Value::Bool(b))) => b,
        Ok(Some(Value::Null)) => false,
        Ok(Some(_)) | Ok(None) | Err(MetaError::InvalidJson(_)) => true,
        Err(MetaError::Database(e)) => return Err(e),
    };
    let sitemaps = super::sitemaps::Settings::load(db).await?;
    let home = crate::front::site_address(&text_option(db, "home").await?);
    let sitemap = if super::sitemaps::served(&sitemaps, public) && !home.is_empty() {
        let plain = text_option(db, "permalink_structure")
            .await?
            .parse::<PermalinkStructure>()
            .map_or(true, |s| s.is_plain());
        Some(if plain {
            format!("{home}/?sitemap=index")
        } else {
            format!("{home}/wp-sitemap.xml")
        })
    } else {
        None
    };
    Ok(default_text(admin_path, sitemap.as_deref()))
}

/// The text `/robots.txt` serves: what was saved, else the default.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn robots_txt(db: &Database, admin_path: &str) -> Result<String, Error> {
    let saved = Settings::load(db).await?.robots_txt;
    if saved.trim().is_empty() {
        default_for_site(db, admin_path).await
    } else {
        Ok(saved)
    }
}

// ---------------------------------------------------------------------------------------------
// The .htaccess file

/// Where the site's files are and what serves them: the folder of the `.htaccess` file, and the
/// web server's name (`SERVER_SOFTWARE`).
#[derive(Debug, Clone, Default)]
pub struct SiteFiles {
    /// The site's own folder.
    pub root: PathBuf,
    /// The web server's name, as CGI's `SERVER_SOFTWARE` gives it; `None` when unknown.
    pub server_software: Option<String>,
}

/// The environment variable that names the site's folder when it is not the working directory.
pub const SITE_ROOT_ENV: &str = "MC_SITE_ROOT";

impl SiteFiles {
    /// The site's folder (`MC_SITE_ROOT`, else the working directory) and the web server's name
    /// (`SERVER_SOFTWARE`) from the environment.
    pub fn from_environment() -> Self {
        let root = std::env::var_os(SITE_ROOT_ENV)
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        Self {
            root,
            server_software: std::env::var("SERVER_SOFTWARE").ok(),
        }
    }

    /// Whether the site runs on Apache or LiteSpeed (WordPress's `$is_apache`).
    pub fn is_apache(&self) -> bool {
        self.server_software.as_deref().is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            name.contains("apache") || name.contains("litespeed")
        })
    }

    /// The file's address.
    pub fn htaccess_path(&self) -> PathBuf {
        self.root.join(".htaccess")
    }

    /// The rules in the file, when it exists and is text.
    pub fn read(&self) -> Option<String> {
        fs::read_to_string(self.htaccess_path()).ok()
    }

    /// Whether the folder looks writable (a read-only folder is not; a permission the process
    /// lacks shows only when the write fails).
    pub fn is_writable(&self) -> bool {
        fs::metadata(&self.root).is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
    }

    /// Why the rules would not be written, or `None` when they would be: WordPress's
    /// `save_mod_rewrite_rules` writes only when `got_mod_rewrite()` (Apache), the file exists
    /// and is writable, or it does not exist, its folder is writable and the permalink structure
    /// needs rewrite rules (`using_mod_rewrite_permalinks`, `rewrites`); and `insert_with_markers`
    /// writes nothing when it cannot find the markers whole.
    pub fn blocker(&self, rewrites: bool) -> Option<String> {
        let path = self.htaccess_path();
        if !self.is_apache() {
            return Some(format!(
                "This site does not run on Apache or LiteSpeed (SERVER_SOFTWARE is {}), so \
                 these rules are shown, not written. A file is written to {} on Apache.",
                self.server_software
                    .as_deref()
                    .map_or("not set".to_owned(), |s| format!("`{s}`")),
                path.display()
            ));
        }
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() {
                return Some(format!(
                    "{} is a symbolic link, so these rules are shown, not written.",
                    path.display()
                ));
            }
            if meta.permissions().readonly() || !self.is_writable() {
                return Some(format!(
                    "The file {} is not writable, so these rules are shown, not written. \
                     Make the file and its folder writable, or copy the rules into the file \
                     yourself.",
                    path.display()
                ));
            }
            let text = fs::read_to_string(&path).unwrap_or_default();
            if split_markers(&text).is_none() {
                return Some(format!(
                    "The markers in {} are not valid (# BEGIN {MARKER} and # END {MARKER} must \
                     each appear, in that order), so nothing is written. Fix or remove the \
                     markers.",
                    path.display()
                ));
            }
            return None;
        }
        if !self.is_writable() {
            return Some(format!(
                "The folder of {} is not writable, so these rules are shown, not written. \
                 Make the folder writable, or copy the rules into a file yourself.",
                path.display()
            ));
        }
        if !rewrites {
            return Some(format!(
                "The permalink structure does not need rewrite rules (plain permalinks), so {} \
                 is not created and these rules are shown, not written.",
                path.display()
            ));
        }
        None
    }

    /// What the screen says about the file.
    pub fn status(&self, rewrites: bool) -> String {
        self.blocker(rewrites).unwrap_or_else(|| {
            format!(
                "The rules are written to {} between # BEGIN {MARKER} and # END {MARKER} when \
                 you save; the rest of the file is kept. The file it replaces is kept as \
                 .htaccess.mc-backup.",
                self.htaccess_path().display()
            )
        })
    }

    /// Writes `rules` between the markers of the file (`insert_with_markers`), when
    /// [`blocker`](Self::blocker) finds nothing in the way. The rest of the file is kept; a file
    /// that is missing is created. Nothing outside the site's folder is touched: the name is
    /// fixed and a link in its place is not followed.
    ///
    /// # Errors
    ///
    /// Fails with the file system's error when the write itself fails.
    pub fn write_rules(&self, rules: &str, rewrites: bool) -> std::io::Result<Outcome> {
        if let Some(reason) = self.blocker(rewrites) {
            return Ok(Outcome::Skipped(reason));
        }
        // The rules cannot hold a marker of their own: the file would not parse again.
        if rules
            .lines()
            .any(|l| l.contains(&begin_marker()) || l.contains(&end_marker()))
        {
            return Ok(Outcome::Skipped(format!(
                "The rules contain a # BEGIN {MARKER} or # END {MARKER} line, so nothing is \
                 written."
            )));
        }
        let path = self.htaccess_path();
        let existing = fs::read_to_string(&path).ok();
        let Some(data) = insert_with_markers(existing.as_deref().unwrap_or(""), rules) else {
            return Ok(Outcome::Skipped("The markers are not valid.".to_owned()));
        };
        if existing.as_deref() == Some(data.as_str()) {
            return Ok(Outcome::Unchanged);
        }
        if existing.is_some() {
            fs::copy(&path, self.root.join(".htaccess.mc-backup"))?;
        }
        let temporary = self.root.join(".htaccess.mc-new");
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(data.as_bytes())?;
            file.sync_all()?;
        }
        // The file keeps its permissions; a new one is readable by the web server (0644).
        if let Ok(meta) = fs::metadata(&path) {
            let _ = fs::set_permissions(&temporary, meta.permissions());
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o644));
            }
        }
        if let Err(e) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(e);
        }
        Ok(Outcome::Written)
    }
}

/// What [`SiteFiles::write_rules`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The block was written.
    Written,
    /// The file already had these rules between the markers.
    Unchanged,
    /// Nothing was written, for this reason.
    Skipped(String),
}

/// The marker WordPress uses in `.htaccess` (`# BEGIN WordPress` and `# END WordPress`).
pub const MARKER: &str = "WordPress";

fn begin_marker() -> String {
    format!("# BEGIN {MARKER}")
}

fn end_marker() -> String {
    format!("# END {MARKER}")
}

/// The lines of the managed block's comment (`insert_with_markers`).
fn instructions() -> Vec<String> {
    format!(
        "The directives (lines) between \"BEGIN {MARKER}\" and \"END {MARKER}\" are\n\
         dynamically generated, and should only be modified via Mission Control.\n\
         Any changes to the directives between these markers will be overwritten."
    )
    .lines()
    .map(|l| format!("# {l}"))
    .collect()
}

/// The lines of `text` (without line ends, and without the empty one a final newline makes).
fn file_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// The lines before the markers, the lines between them and the lines after, or `None` when the
/// markers are not valid: only one of them, or the end before the beginning. A file with neither
/// is all "before".
fn split_markers(text: &str) -> Option<(Vec<&str>, Vec<&str>, Vec<&str>)> {
    let lines = file_lines(text);
    let (begin, end) = (begin_marker(), end_marker());
    let start = lines.iter().position(|l| l.contains(&begin));
    let stop = lines.iter().position(|l| l.contains(&end));
    match (start, stop) {
        (None, None) => Some((lines, Vec::new(), Vec::new())),
        (Some(a), Some(b)) if a < b => Some((
            lines[..a].to_vec(),
            lines[a + 1..b].to_vec(),
            lines[b + 1..].to_vec(),
        )),
        _ => None,
    }
}

/// `text` with the block of `rules` between the markers (`insert_with_markers`): replaced when
/// the markers are there, appended after the rest of the file when they are not. `None` when
/// the markers in `text` are not valid.
pub fn insert_with_markers(text: &str, rules: &str) -> Option<String> {
    let (before, between, after) = split_markers(text)?;
    let insertion: Vec<String> = instructions()
        .into_iter()
        .chain(rules.trim_end_matches('\n').lines().map(str::to_owned))
        .collect();
    if between == insertion.iter().map(String::as_str).collect::<Vec<_>>() {
        return Some(file_lines(text).join("\n") + "\n");
    }
    let mut out: Vec<&str> = before;
    let (begin, end) = (begin_marker(), end_marker());
    out.push(&begin);
    out.extend(insertion.iter().map(String::as_str));
    out.push(&end);
    out.extend(after);
    Some(out.join("\n") + "\n")
}

/// The rules of the site's rewrite block, as `WP_Rewrite::mod_rewrite_rules` writes them: empty
/// for plain permalinks, otherwise the `mod_rewrite` block that sends what is not a file or a
/// folder to the front controller. `home_root` is the path of the home address (`/`, or
/// `/blog/`).
pub fn mod_rewrite_rules(home_root: &str, structure: &PermalinkStructure) -> String {
    if structure.is_plain() {
        return String::new();
    }
    let home = format!("{}/", home_root.trim_end_matches('/'));
    format!(
        "<IfModule mod_rewrite.c>\n\
         RewriteEngine On\n\
         RewriteRule .* - [E=HTTP_AUTHORIZATION:%{{HTTP:Authorization}}]\n\
         RewriteBase {home}\n\
         RewriteRule ^index\\.php$ - [L]\n\
         RewriteCond %{{REQUEST_FILENAME}} !-f\n\
         RewriteCond %{{REQUEST_FILENAME}} !-d\n\
         RewriteRule . {home}index.php [L]\n\
         </IfModule>\n"
    )
}

/// The site's `.htaccess` facts from its options: whether the permalink structure needs rewrite
/// rules (`using_mod_rewrite_permalinks`), and the rules WordPress would write for it.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn site_rules(db: &Database) -> Result<(bool, String), Error> {
    let structure = text_option(db, "permalink_structure")
        .await?
        .parse::<PermalinkStructure>()
        .unwrap_or_else(|_| PermalinkStructure::plain());
    let home = text_option(db, "home").await?;
    let home_root = home
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|at| &rest[at..]))
        .unwrap_or("/");
    let home_root = home_root.split(['?', '#']).next().unwrap_or("/");
    Ok((
        !structure.is_plain(),
        mod_rewrite_rules(home_root, &structure),
    ))
}

/// The rules to show: the ones saved, else what WordPress would write for the site.
pub fn htaccess_text(saved: &str, generated: &str) -> String {
    if saved.trim().is_empty() {
        generated.to_owned()
    } else {
        saved.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_wordpresses() {
        assert_eq!(
            default_text("/mc-admin", None),
            "User-agent: *\nDisallow: /mc-admin/\nAllow: /mc-admin/admin-ajax\n"
        );
        assert_eq!(
            default_text("/mc-admin/", Some("https://x.test/wp-sitemap.xml")),
            "User-agent: *\nDisallow: /mc-admin/\nAllow: /mc-admin/admin-ajax\n\nSitemap: https://x.test/wp-sitemap.xml\n"
        );
    }

    #[test]
    fn apache_is_detected_as_wordpress_does() {
        let on = |name: Option<&str>| SiteFiles {
            root: PathBuf::new(),
            server_software: name.map(str::to_owned),
        };
        assert!(on(Some("Apache/2.4.58 (Unix)")).is_apache());
        assert!(on(Some("LiteSpeed")).is_apache());
        assert!(!on(Some("nginx/1.25")).is_apache());
        assert!(!on(None).is_apache());
    }

    #[test]
    fn the_block_goes_between_the_markers_and_the_rest_is_kept() {
        let first = insert_with_markers("Options -Indexes\n", "A\nB\n").unwrap();
        assert!(first.starts_with("Options -Indexes\n# BEGIN WordPress\n# The directives"));
        assert!(first.ends_with("A\nB\n# END WordPress\n"), "{first}");
        let again = insert_with_markers(&format!("top\n{first}bottom\n"), "C\n").unwrap();
        assert!(again.starts_with("top\nOptions -Indexes\n# BEGIN WordPress\n"));
        assert!(again.ends_with("C\n# END WordPress\nbottom\n"), "{again}");
        assert!(!again.contains("A\nB"));
        // Markers that are not whole write nothing.
        assert!(insert_with_markers("# BEGIN WordPress\nx\n", "A\n").is_none());
        assert!(insert_with_markers("# END WordPress\n# BEGIN WordPress\n", "A\n").is_none());
    }

    #[test]
    fn plain_permalinks_have_no_rules() {
        assert_eq!(mod_rewrite_rules("/", &PermalinkStructure::plain()), "");
        let rules = mod_rewrite_rules("/blog/", &PermalinkStructure::post_name());
        assert!(rules.starts_with("<IfModule mod_rewrite.c>\nRewriteEngine On\n"));
        assert!(rules.contains("RewriteBase /blog/\n"), "{rules}");
        assert!(rules.ends_with("RewriteRule . /blog/index.php [L]\n</IfModule>\n"));
    }
}
