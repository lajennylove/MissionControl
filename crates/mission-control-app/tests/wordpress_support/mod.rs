//! The harness of the `import wordpress` tests: a freshly installed site (a migrated scratch
//! database with one administrator), a folder the binary runs in, and the binary itself.
//!
//! Shared by `wordpress_import.rs` (the flags) and `e2e.rs` (the end-to-end checks).

#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use base64::Engine;
use ignite_panel::authz;
use mission_control_app::install::run::run_migrations;
use mission_control_core::users::WORDPRESS_ROLES;
use mission_control_testing::{ScratchDatabase, scratch_database, tables};
use orbit_orm::{Database, raw};

/// The end-to-end fixture: the WXR export and its uploads folder.
pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wordpress")
}

/// The fixture export.
pub fn fixture_wxr() -> PathBuf {
    fixture_dir().join("site.wxr")
}

/// A site: a migrated scratch database with one administrator, and a folder for the command to
/// run in, with a WordPress uploads folder (`uploads/`) and Mission Control's store (`store/`).
pub struct Site {
    pub scratch: ScratchDatabase,
    pub folder: tempfile::TempDir,
}

impl Site {
    /// A freshly installed site: the migrations, the WordPress roles, the administrator, and the
    /// fixture's uploads folder copied in.
    pub async fn installed(label: &str) -> Self {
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
        fs::create_dir_all(folder.path().join("uploads")).unwrap();
        fs::create_dir_all(folder.path().join("store")).unwrap();
        copy_dir(
            &fixture_dir().join("uploads"),
            &folder.path().join("uploads"),
        );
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

    pub fn uploads(&self) -> PathBuf {
        self.folder.path().join("uploads")
    }

    pub fn store(&self) -> PathBuf {
        self.folder.path().join("store")
    }

    pub fn report_path(&self) -> PathBuf {
        self.folder.path().join("report.json")
    }

    /// The binary, with the site's environment and the given arguments after `import wordpress`
    /// (the fixture export is the file).
    pub fn command(&self, extra: &[&str]) -> Command {
        self.command_for(&fixture_wxr(), extra)
    }

    /// The binary for the export `file`.
    pub fn command_for(&self, file: &Path, extra: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mission-control-app"));
        command
            .arg("import")
            .arg("wordpress")
            .arg(file)
            .args(extra)
            .env("DATABASE_URL", self.scratch.url())
            .env("IGNITE_SECRET_KEY", secret_key())
            .env("MC_UPLOADS_DIR", self.store())
            .current_dir(self.folder.path());
        command
    }

    /// Runs the import of the fixture with `extra` and returns its output.
    pub fn import(&self, extra: &[&str]) -> Output {
        self.command(extra).output().expect("runs the import")
    }

    /// Runs the app's `ignite` console with `stdin` as its input.
    pub fn console(&self, args: &[&str], stdin: &str) -> Output {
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
    pub async fn snapshot(&self) -> Vec<(String, i64)> {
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
    pub fn store_files(&self) -> usize {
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

    pub async fn post_count(&self) -> i64 {
        self.scalar("SELECT COUNT(*) FROM posts", &[]).await
    }

    /// Runs one count or lookup on the site's database.
    pub async fn scalar(&self, sql: &str, params: &[orbit_orm::Value]) -> i64 {
        let db = Database::connect(self.scratch.url())
            .await
            .expect("connects");
        let value = raw::fetch_scalar(&db, sql, params)
            .await
            .expect("the query runs");
        db.close().await;
        value
    }
}

/// Copies the files and folders of `from` into `to`.
fn copy_dir(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).expect("the fixture folder is there") {
        let entry = entry.expect("reads the fixture folder");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A valid `IGNITE_SECRET_KEY`: base64 of 32 bytes.
pub fn secret_key() -> String {
    base64::engine::general_purpose::STANDARD.encode([7u8; 32])
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}
