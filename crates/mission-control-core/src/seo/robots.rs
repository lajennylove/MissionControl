//! The robots.txt and .htaccess editor (SEOPress PRO's feature 19).
//!
//! **robots.txt** is served by the front end's `/robots.txt` route ([`robots_txt`]). Until the
//! owner saves text of their own it is WordPress's default (`do_robots`): every user agent kept
//! out of the admin but its `admin-ajax`, then, when the site is public and serves its sitemaps,
//! the `Sitemap:` line that `WP_Sitemaps::add_robots` adds. Saved text is served exactly as
//! written, as SEOPress's virtual robots.txt is. Saving the default text, or nothing, goes back
//! to the default, which keeps following the site's settings.
//!
//! **.htaccess** is a text editor over the file at the site's folder ([`SiteFiles`]). The file is
//! written only when the site runs on Apache (or LiteSpeed, which reads the same file; WordPress's
//! `$is_apache`) and the folder is writable; otherwise the screen shows the rules and says why
//! nothing was written. The file's name is fixed and its folder is the site's own, so nothing is
//! ever written elsewhere. The previous file is kept as `.htaccess.mc-backup`, and the new one is
//! written to a temporary file and renamed, so a failed write leaves the old one whole.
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

    /// What the screen says about the file.
    pub fn status(&self) -> String {
        let path = self.htaccess_path();
        if !self.is_apache() {
            format!(
                "This site does not run on Apache or LiteSpeed (SERVER_SOFTWARE is {}), so \
                 these rules are shown, not written. A file is written to {} on Apache.",
                self.server_software
                    .as_deref()
                    .map_or("not set".to_owned(), |s| format!("`{s}`")),
                path.display()
            )
        } else if !self.is_writable() {
            format!(
                "The folder of {} is not writable, so these rules are shown, not written. \
                 Make the folder writable, or copy the rules into the file yourself.",
                path.display()
            )
        } else {
            format!(
                "The rules are written to {} when you save. The file it replaces is kept as \
                 .htaccess.mc-backup.",
                path.display()
            )
        }
    }

    /// Writes `rules` to the file, when the site runs on Apache and the folder is writable.
    /// `Ok(true)` when it was written, `Ok(false)` when it was not (not Apache, or the folder
    /// is read-only).
    ///
    /// # Errors
    ///
    /// Fails with the file system's error when the write itself fails.
    pub fn write(&self, rules: &str) -> std::io::Result<bool> {
        if !self.is_apache() || !self.is_writable() {
            return Ok(false);
        }
        let path = self.htaccess_path();
        // Only this file, in this folder: the name is fixed, and a link in its place is not
        // followed.
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(std::io::Error::other(".htaccess is a symbolic link"));
        }
        if path.exists() {
            fs::copy(&path, self.root.join(".htaccess.mc-backup"))?;
        }
        let temporary = self.root.join(".htaccess.mc-new");
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(rules.as_bytes())?;
            file.sync_all()?;
        }
        if let Err(e) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(e);
        }
        Ok(true)
    }
}

/// The rules the editor starts with when there is no file and nothing was saved.
pub const DEFAULT_HTACCESS: &str = "# Add your Apache rules here.\n";

/// The .htaccess text to show: the file's, else what was saved, else [`DEFAULT_HTACCESS`].
pub fn htaccess_text(files: &SiteFiles, saved: &str) -> String {
    files
        .read()
        .or_else(|| (!saved.trim().is_empty()).then(|| saved.to_owned()))
        .unwrap_or_else(|| DEFAULT_HTACCESS.to_owned())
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
    fn the_file_is_written_only_on_apache_in_a_writable_folder() {
        let dir = tempfile::tempdir().unwrap();
        let nginx = SiteFiles {
            root: dir.path().to_path_buf(),
            server_software: Some("nginx".to_owned()),
        };
        assert!(!nginx.write("x\n").unwrap());
        assert!(!dir.path().join(".htaccess").exists());
        let apache = SiteFiles {
            server_software: Some("Apache".to_owned()),
            ..nginx
        };
        assert!(apache.write("first\n").unwrap());
        assert_eq!(apache.read().as_deref(), Some("first\n"));
        assert!(apache.write("second\n").unwrap());
        assert_eq!(apache.read().as_deref(), Some("second\n"));
        let backup = fs::read_to_string(dir.path().join(".htaccess.mc-backup")).unwrap();
        assert_eq!(backup, "first\n");
        assert!(!dir.path().join(".htaccess.mc-new").exists());
        // A folder that does not exist is not written.
        let missing = SiteFiles {
            root: dir.path().join("nope"),
            server_software: Some("Apache".to_owned()),
        };
        assert!(!missing.write("x\n").unwrap());
    }
}
