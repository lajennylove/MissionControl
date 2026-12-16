//! The `import wordpress <file>` command (WP2MC W10): the W9 import run on the site's database,
//! from the binary's command line.
//!
//! `mission-control-app import wordpress <file> [options]` reads a WordPress export (WXR 1.2) and
//! runs [`mission_control_import::wp2mc::run`] on the database `DATABASE_URL` names, read from the
//! environment or `.env` as the app reads it. It prints the report's summary and, with `--report`,
//! writes the report as JSON. It does not run migrations: the site must be installed first.
//!
//! Rulings, where the plan leaves a choice open (WordPress and the owner's decisions):
//! - The importing admin is the administrator with the lowest user ID, the account the install
//!   made first. The command has no user of its own to import as (WordPress uses the current user).
//! - The site address the ledger keys on is the channel's `base_site_url`, or `base_blog_url` when
//!   that is empty.
//! - `--dry-run` writes no database rows and no files. A `--report` file is still written, because
//!   the operator asked for it; it says `"dry_run": true`.
//! - Skipped items do not fail the command: exit status 0 with the skips in the summary. Status 1
//!   is a failure that stops the run (no file, no database, a lost connection), and nothing is
//!   committed then.
//! - `--fetch-attachments` is off unless given (WordPress has the same default, `class-wp-import.php:74`).
//!   It fetches only an attachment with no local file under `--uploads`, and the address check of
//!   the fetch module applies: a loopback, private or other non-public address is skipped and
//!   listed, never connected to. A dry run fetches nothing.
//! - The relative addresses of `wp:attachment_url` are resolved against the site address above.
//! - `--rewrite-urls` is off unless given (WordPress's importer has the same default). It rewrites
//!   the links in post content that point to the old site to the new addresses: attachments to
//!   their new uploads path, pages and posts to their new permalink. The rules are in
//!   `mission_control_import::wp2mc::rewrite`. A dry run rewrites nothing.

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;

use mission_control_core::config;
use mission_control_core::media::{ImageSizes, LocalStorage, Storage};
use mission_control_core::users::ignite_roles::users_with_cap;
use mission_control_import::wp2mc::fetch::HttpMedia;
use mission_control_import::wp2mc::media::LocalMedia;
use mission_control_import::wp2mc::report::write_json;
use mission_control_import::wp2mc::run::{RunOptions, run};
use mission_control_import::wxr::parse_reader;
use orbit_orm::Database;

/// The help text, printed by `--help` and after a bad command line.
pub const USAGE: &str = "\
Usage: mission-control-app import wordpress <file> [options]

Imports a WordPress export (Tools > Export, All content, WXR 1.2) into the database named by
DATABASE_URL. The passes run in order: terms, users, media, posts. Prints the summary.

Options:
  --uploads <dir>        the wp-content/uploads folder of the WordPress site; attachment files
                         are copied from it
  --fetch-attachments    fetch attachment files over HTTP when there is no local copy of them
  --rewrite-urls         rewrite links to the old site in post content to the new addresses
  --dry-run              report what a run would do; write no rows and no files
  --report <file>        also write the report as JSON to <file>
  -h, --help             show this help
";

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `--help`.
    Help,
    /// An import.
    Import(ImportOptions),
}

/// The options of an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    /// The WXR export.
    pub file: PathBuf,
    /// The WordPress uploads folder, if any.
    pub uploads: Option<PathBuf>,
    /// `--fetch-attachments`.
    pub fetch_attachments: bool,
    /// `--rewrite-urls`.
    pub rewrite_urls: bool,
    /// `--dry-run`.
    pub dry_run: bool,
    /// `--report <file>`.
    pub report: Option<PathBuf>,
}

/// Reads the arguments after `import`: `wordpress`, then the file and the flags, in any order.
/// `--flag value` and `--flag=value` are both accepted.
///
/// # Errors
///
/// A message that says what is wrong: an unknown source or option, a missing or repeated file, a
/// flag without its value, or a switch given a value.
pub fn parse<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    match args.first().map(String::as_str) {
        Some("wordpress") => {}
        Some(other) => {
            return Err(format!(
                "unknown import source {other:?}; the only one is `import wordpress <file>`"
            ));
        }
        None => return Err("import needs a source: `import wordpress <file>`".to_owned()),
    }

    let mut options = ImportOptions {
        file: PathBuf::new(),
        uploads: None,
        fetch_attachments: false,
        rewrite_urls: false,
        dry_run: false,
        report: None,
    };
    let mut file: Option<PathBuf> = None;
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match name {
            "--uploads" => options.uploads = Some(value(name, inline, &mut rest)?.into()),
            "--report" => options.report = Some(value(name, inline, &mut rest)?.into()),
            "--fetch-attachments" | "--rewrite-urls" | "--dry-run" => {
                if inline.is_some() {
                    return Err(format!("{name} takes no value"));
                }
                match name {
                    "--fetch-attachments" => options.fetch_attachments = true,
                    "--rewrite-urls" => options.rewrite_urls = true,
                    _ => options.dry_run = true,
                }
            }
            other if other.starts_with('-') && other != "-" => {
                return Err(format!("unknown option {other}"));
            }
            _ => {
                if file.replace(PathBuf::from(arg)).is_some() {
                    return Err("import takes one file".to_owned());
                }
            }
        }
    }
    options.file = file.ok_or_else(|| {
        "import wordpress needs the export file: `import wordpress <file>`".to_owned()
    })?;
    Ok(Command::Import(options))
}

/// The value of a flag: after `=`, or the next argument.
fn value(
    name: &str,
    inline: Option<String>,
    rest: &mut std::slice::Iter<'_, String>,
) -> Result<String, String> {
    match inline {
        Some(value) => Ok(value),
        None => rest
            .next()
            .cloned()
            .ok_or_else(|| format!("{name} needs a value")),
    }
}

/// Runs the command with `args`, the arguments after `import`, and returns the exit status:
/// 0 when the command ran, 1 when it stopped with a failure, 2 for a bad command line.
pub fn run_command(args: &[String]) -> i32 {
    match parse(args) {
        Ok(Command::Help) => {
            print!("{USAGE}");
            0
        }
        Ok(Command::Import(options)) => match rocket::execute(import_file(options)) {
            Ok(()) => 0,
            Err(message) => {
                eprintln!("{message}");
                1
            }
        },
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            2
        }
    }
}

/// The import itself: checks the flags, reads the export, runs the W9 import, and reports.
async fn import_file(options: ImportOptions) -> Result<(), String> {
    if let Some(dir) = &options.uploads
        && !dir.is_dir()
    {
        return Err(format!(
            "--uploads {} is not a folder; nothing was imported",
            dir.display()
        ));
    }

    let file = File::open(&options.file)
        .map_err(|e| format!("cannot read {}: {e}", options.file.display()))?;
    let wxr = parse_reader(BufReader::new(file)).map_err(|e| {
        format!(
            "cannot import {}: it is not a WordPress export ({e}); nothing was imported",
            options.file.display()
        )
    })?;

    let config = config::load().map_err(|e| format!("Mission Control cannot import: {e}"))?;
    let db = Database::connect(&config.database_url).await.map_err(|_| {
        "the database could not be reached; check DATABASE_URL in .env or the environment"
            .to_owned()
    })?;
    let outcome = import_into(&db, &config, &wxr, &options).await;
    db.close().await;
    outcome
}

/// The import on an open database. Split from [`import_file`] so the connection is closed on every
/// path.
async fn import_into(
    db: &Database,
    config: &config::Config,
    wxr: &mission_control_import::wxr::Wxr,
    options: &ImportOptions,
) -> Result<(), String> {
    let admin = importing_admin(db).await?;

    let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(config.uploads_dir.clone()));
    let sizes = Arc::new(ImageSizes::new());
    let media = options.uploads.as_ref().map(|dir| {
        LocalMedia::new(
            dir.clone(),
            Arc::clone(&storage),
            Arc::clone(&sizes),
            config.upload_max_bytes,
        )
    });

    let channel = &wxr.channel;
    let site = if channel.base_site_url.is_empty() {
        channel.base_blog_url.as_str()
    } else {
        channel.base_site_url.as_str()
    };
    if site.is_empty() {
        return Err(
            "the export has no site address in its channel, so its rows cannot be keyed; \
             nothing was imported"
                .to_owned(),
        );
    }

    let fetch = options.fetch_attachments.then(|| {
        HttpMedia::new(
            Arc::clone(&storage),
            Arc::clone(&sizes),
            config.upload_max_bytes,
            site,
            true,
        )
    });

    let run_options = RunOptions {
        site,
        admin,
        dry_run: options.dry_run,
        media: media.as_ref(),
        fetch: fetch.as_ref(),
        rewrite_urls: options.rewrite_urls,
    };
    let report = run(db, wxr, &run_options)
        .await
        .map_err(|e| format!("the import stopped: {e}"))?;
    print!("{}", report.summary());
    if let Some(path) = &options.report {
        write_json(&report, path)
            .map_err(|e| format!("cannot write the report to {}: {e}", path.display()))?;
    }
    Ok(())
}

/// The importing admin: the administrator with the lowest user ID.
async fn importing_admin(db: &Database) -> Result<i64, String> {
    let admins = users_with_cap(db, "manage_options", usize::MAX)
        .await
        .map_err(|e| format!("the database refused the import: {e}"))?;
    admins.iter().map(|(id, _)| *id).min().ok_or_else(|| {
        "the database has no administrator; finish the installer before importing".to_owned()
    })
}
