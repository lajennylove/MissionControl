//! The `import wordpress <file>` command (WP2MC W10), run on the app's binary.
//!
//! The command reads a WXR export and runs the W9 import on the database `DATABASE_URL` names.
//! Each flow is a scratch database (SQLite, or the server `MC_TEST_DATABASE_URL` names) with the
//! installer's migrations and one administrator made with the app's own `ignite` console. The
//! binary runs from a temporary folder, so no `.env` is read.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use base64::Engine;
use ignite_panel::authz;
use mission_control_app::install::run::run_migrations;
use mission_control_app::wordpress_cli::{Command as CliCommand, ImportOptions, parse};
use mission_control_core::users::WORDPRESS_ROLES;
use mission_control_testing::{ScratchDatabase, scratch_database, tables};
use orbit_orm::{Database, raw};
use serde_json::Value as Json;

/// The fixture WXR file, reused from the import crate's tests.
fn fixture_wxr() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../mission-control-import/tests/fixtures/site.wxr")
}

/// The fixture image, which the attachment `2003/05/image.jpg` names.
fn fixture_image() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../mission-control-import/tests/fixtures/media/image.jpg")
}

/// A site: a migrated scratch database with one administrator, and a folder for the command to
/// run in, with a WordPress uploads folder (`uploads/`) and Mission Control's store (`store/`).
struct Site {
    scratch: ScratchDatabase,
    folder: tempfile::TempDir,
}

impl Site {
    async fn installed(label: &str) -> Self {
        let scratch = scratch_database(label).await;
        run_migrations(scratch.url())
            .await
            .expect("the installer's migrations run");
        // The installer creates the five WordPress roles before the administrator (as its wizard
        // does), so `administrator` exists for `ignite user role add`.
        let db = Database::connect(scratch.url()).await.expect("connects");
        for role in WORDPRESS_ROLES {
            authz::create_role(&db, role)
                .await
                .expect("the role is created");
        }
        db.close().await;
        let folder = tempfile::tempdir().expect("a temporary folder");
        fs::create_dir_all(folder.path().join("uploads/2003/05")).unwrap();
        fs::create_dir_all(folder.path().join("store")).unwrap();
        fs::copy(
            fixture_image(),
            folder.path().join("uploads/2003/05/image.jpg"),
        )
        .unwrap();
        let site = Self { scratch, folder };
        site.console(
            &[
                "user",
                "create",
                "--email",
                "admin@example.test",
                "--name",
                "admin",
                "--password-stdin",
            ],
            "a long console password\n",
        );
        site.console(
            &["user", "role", "add", "admin@example.test", "administrator"],
            "",
        );
        site
    }

    fn uploads(&self) -> PathBuf {
        self.folder.path().join("uploads")
    }

    fn store(&self) -> PathBuf {
        self.folder.path().join("store")
    }

    fn report_path(&self) -> PathBuf {
        self.folder.path().join("report.json")
    }

    /// The binary, with the site's environment and the given arguments after `import wordpress`.
    fn command(&self, extra: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mission-control-app"));
        command
            .arg("import")
            .arg("wordpress")
            .arg(fixture_wxr())
            .args(extra)
            .env("DATABASE_URL", self.scratch.url())
            .env("IGNITE_SECRET_KEY", secret_key())
            .env("MC_UPLOADS_DIR", self.store())
            .current_dir(self.folder.path());
        command
    }

    /// Runs the import with `extra` and returns its output.
    fn import(&self, extra: &[&str]) -> Output {
        self.command(extra).output().expect("runs the import")
    }

    /// Runs the app's `ignite` console with `stdin` as its input.
    fn console(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
            .arg("ignite")
            .args(args)
            .env("DATABASE_URL", self.scratch.url())
            .env("IGNITE_SECRET_KEY", secret_key())
            .current_dir(self.folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("runs the console");
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        let output = child.wait_with_output().expect("waits for the console");
        assert!(
            output.status.success(),
            "the console {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    /// Every table's row count, in name order: a run that writes nothing leaves this unchanged.
    async fn snapshot(&self) -> Vec<(String, i64)> {
        let db = Database::connect(self.scratch.url())
            .await
            .expect("connects");
        let mut counts = Vec::new();
        for name in tables(&db).await {
            let count: i64 = raw::fetch_scalar(&db, &format!("SELECT COUNT(*) FROM {name}"), &[])
                .await
                .expect("the rows are counted");
            counts.push((name, count));
        }
        db.close().await;
        counts
    }

    /// The number of files under the store.
    fn store_files(&self) -> usize {
        fn count(path: &Path) -> usize {
            let Ok(entries) = fs::read_dir(path) else {
                return 0;
            };
            entries
                .flatten()
                .map(|e| {
                    if e.path().is_dir() {
                        count(&e.path())
                    } else {
                        1
                    }
                })
                .sum()
        }
        count(&self.store())
    }

    async fn post_count(&self) -> i64 {
        let db = Database::connect(self.scratch.url())
            .await
            .expect("connects");
        let count = raw::fetch_scalar(&db, "SELECT COUNT(*) FROM posts", &[])
            .await
            .expect("the posts are counted");
        db.close().await;
        count
    }
}

/// A valid `IGNITE_SECRET_KEY`: base64 of 32 bytes.
fn secret_key() -> String {
    base64::engine::general_purpose::STANDARD.encode([7u8; 32])
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

// The argument parser (no database, no binary).

#[test]
fn the_parser_reads_the_file_and_every_flag() {
    let parsed = parse([
        "wordpress",
        "site.wxr",
        "--uploads",
        "up",
        "--dry-run",
        "--report",
        "r.json",
        "--rewrite-urls",
        "--fetch-attachments",
    ])
    .unwrap();
    assert_eq!(
        parsed,
        CliCommand::Import(ImportOptions {
            file: PathBuf::from("site.wxr"),
            uploads: Some(PathBuf::from("up")),
            fetch_attachments: true,
            rewrite_urls: true,
            dry_run: true,
            report: Some(PathBuf::from("r.json")),
        })
    );
}

#[test]
fn the_parser_accepts_the_equals_form_of_a_value() {
    let CliCommand::Import(options) =
        parse(["wordpress", "--uploads=up", "--report=r.json", "site.wxr"]).unwrap()
    else {
        panic!("an import");
    };
    assert_eq!(options.uploads, Some(PathBuf::from("up")));
    assert_eq!(options.report, Some(PathBuf::from("r.json")));
    assert_eq!(options.file, PathBuf::from("site.wxr"));
}

#[test]
fn the_parser_asks_for_help_and_refuses_bad_input() {
    assert_eq!(parse(["wordpress", "--help"]).unwrap(), CliCommand::Help);
    assert!(parse(["wordpress"]).unwrap_err().contains("file"));
    assert!(
        parse(["wordpress", "a.wxr", "b.wxr"])
            .unwrap_err()
            .contains("one file")
    );
    assert!(
        parse(["wordpress", "a.wxr", "--report"])
            .unwrap_err()
            .contains("--report")
    );
    assert!(
        parse(["wordpress", "a.wxr", "--bogus"])
            .unwrap_err()
            .contains("--bogus")
    );
    assert!(
        parse(["wordpress", "a.wxr", "--dry-run=yes"])
            .unwrap_err()
            .contains("--dry-run")
    );
    assert!(
        parse(["blogger", "a.wxr"])
            .unwrap_err()
            .contains("wordpress")
    );
    assert!(parse::<_, &str>([]).is_err());
}

// The binary.

#[test]
fn help_lists_every_flag_and_needs_no_database() {
    let output = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
        .args(["import", "wordpress", "--help"])
        .env_remove("DATABASE_URL")
        .env_remove("IGNITE_SECRET_KEY")
        .current_dir(std::env::temp_dir())
        .output()
        .expect("runs the binary");
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    for flag in [
        "import wordpress",
        "--uploads",
        "--fetch-attachments",
        "--rewrite-urls",
        "--dry-run",
        "--report",
    ] {
        assert!(text.contains(flag), "help lists {flag}: {text}");
    }
}

#[test]
fn a_bad_command_line_exits_2_with_the_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
        .args(["import", "wordpress", "site.wxr", "--bogus"])
        .env_remove("DATABASE_URL")
        .current_dir(std::env::temp_dir())
        .output()
        .expect("runs the binary");
    assert_eq!(code(&output), 2);
    assert!(stderr(&output).contains("--bogus"), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("--dry-run"),
        "the usage is printed: {}",
        stderr(&output)
    );
}

#[test]
fn fetch_attachments_is_refused_before_anything_runs() {
    // No DATABASE_URL: the refusal comes first, so the message is about the flag alone.
    let output = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
        .args(["import", "wordpress"])
        .arg(fixture_wxr())
        .arg("--fetch-attachments")
        .env_remove("DATABASE_URL")
        .current_dir(std::env::temp_dir())
        .output()
        .expect("runs the binary");
    assert_eq!(code(&output), 1);
    let err = stderr(&output);
    assert!(err.contains("--fetch-attachments"), "{err}");
    assert!(err.contains("not available yet"), "{err}");
    assert!(!err.contains("DATABASE_URL"), "{err}");
}

#[test]
fn rewrite_urls_is_accepted_and_says_it_is_not_done() {
    rocket::async_test(async {
        let site = Site::installed("wp_rewrite").await;
        let output = site.import(&["--rewrite-urls", "--dry-run"]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert!(
            stderr(&output).contains("--rewrite-urls"),
            "{}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("not done yet"),
            "{}",
            stderr(&output)
        );
    });
}

#[test]
fn a_run_prints_the_summary_and_imports_the_file() {
    rocket::async_test(async {
        let site = Site::installed("wp_run").await;
        let uploads = site.uploads();
        let output = site.import(&["--uploads", uploads.to_str().unwrap()]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let text = stdout(&output);
        for pass in ["terms:", "users:", "media:", "posts:"] {
            assert!(
                text.lines().any(|l| l.starts_with(pass)),
                "the summary has {pass}: {text}"
            );
        }
        let posts = text.lines().find(|l| l.starts_with("posts:")).unwrap();
        assert!(
            !posts.starts_with("posts: 0 imported"),
            "posts were imported: {posts}"
        );
        // The fixture's attachment without its file is listed, with its path.
        assert!(text.contains("missing.pdf"), "{text}");
        assert!(site.post_count().await > 0);
        // The original lands at its WordPress path; the image sizes are made beside it.
        assert!(
            site.store().join("2003/05/image.jpg").is_file(),
            "the image was copied into the store"
        );
        assert!(site.store_files() > 1, "the sizes were made too");
    });
}

#[test]
fn without_uploads_the_attachments_are_listed_as_skipped() {
    rocket::async_test(async {
        let site = Site::installed("wp_no_uploads").await;
        let output = site.import(&[]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert!(
            stdout(&output).contains("no uploads folder was given"),
            "{}",
            stdout(&output)
        );
        assert_eq!(site.store_files(), 0);
    });
}

#[test]
fn dry_run_writes_no_rows_and_no_files() {
    rocket::async_test(async {
        let site = Site::installed("wp_dry").await;
        let before = site.snapshot().await;
        let uploads = site.uploads();
        let output = site.import(&["--dry-run", "--uploads", uploads.to_str().unwrap()]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let text = stdout(&output);
        assert!(text.starts_with("Dry run: nothing was written"), "{text}");
        let posts = text.lines().find(|l| l.starts_with("posts:")).unwrap();
        assert!(
            !posts.starts_with("posts: 0 imported"),
            "a dry run counts what it would import: {posts}"
        );
        assert_eq!(
            site.snapshot().await,
            before,
            "no table changed on a dry run"
        );
        assert_eq!(site.store_files(), 0, "no file was copied on a dry run");

        // The same run for real does write: the dry run was not a no-op on an empty database.
        let real = site.import(&["--uploads", uploads.to_str().unwrap()]);
        assert_eq!(code(&real), 0, "{}", stderr(&real));
        assert!(site.post_count().await > 0);
    });
}

#[test]
fn report_is_written_as_json_for_a_run_and_a_dry_run() {
    rocket::async_test(async {
        let site = Site::installed("wp_report").await;
        let report = site.report_path();
        let output = site.import(&["--dry-run", "--report", report.to_str().unwrap()]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let json: Json = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
        assert_eq!(json["dry_run"], true);
        let names: Vec<&str> = json["passes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["terms", "users", "media", "posts"]);

        let output = site.import(&["--report", report.to_str().unwrap()]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let json: Json = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
        assert_eq!(json["dry_run"], false);
    });
}

#[test]
fn a_missing_file_exits_1_and_writes_nothing() {
    rocket::async_test(async {
        let site = Site::installed("wp_missing_file").await;
        let before = site.snapshot().await;
        let output = site
            .command(&[])
            .args(["--uploads", "/nonexistent-mc-w10"])
            .output()
            .unwrap();
        // The file exists; the uploads folder does not.
        assert_eq!(code(&output), 1);
        assert!(stderr(&output).contains("--uploads"), "{}", stderr(&output));
        assert_eq!(site.snapshot().await, before);

        let output = Command::new(env!("CARGO_BIN_EXE_mission-control-app"))
            .args(["import", "wordpress", "/nonexistent-mc-w10/site.wxr"])
            .env("DATABASE_URL", site.scratch.url())
            .env("IGNITE_SECRET_KEY", secret_key())
            .current_dir(site.folder.path())
            .output()
            .unwrap();
        assert_eq!(code(&output), 1);
        assert!(
            stderr(&output).contains("cannot read"),
            "{}",
            stderr(&output)
        );
        assert_eq!(site.snapshot().await, before);
    });
}
