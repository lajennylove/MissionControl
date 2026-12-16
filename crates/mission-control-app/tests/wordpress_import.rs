//! The `import wordpress <file>` command (WP2MC W10), run on the app's binary: the flags.
//!
//! The harness (a freshly installed site, the binary's environment) is in `wordpress_support`.
//! The end-to-end checks of a run are in `e2e.rs`.

mod wordpress_support;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use mission_control_app::wordpress_cli::{Command as CliCommand, ImportOptions, parse};
use serde_json::Value as Json;
use wordpress_support::{Site, code, fixture_wxr, secret_key, stderr, stdout};

/// The fixture's attachment without its file (`missing.pdf`), with its address in the export.
const MISSING_URL: &str = "https://example.test/wp-content/uploads/2003/05/missing.pdf";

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

// The fetch flag (WP2MC W11). The public fetch policy refuses loopback, so a local server is the
// one place a request could go: it must see no connection.

/// A loopback listener that is never answered. A connection that reaches it is a request the
/// fetch made, so the count of connections is the check.
fn loopback() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    listener
        .set_nonblocking(true)
        .expect("the listener is non-blocking");
    let base = format!("http://{}", listener.local_addr().expect("has an address"));
    (listener, base)
}

/// The connections the listener has been sent so far.
fn connections(listener: &TcpListener) -> usize {
    let mut count = 0;
    while listener.accept().is_ok() {
        count += 1;
    }
    count
}

/// The fixture export with the missing file's address pointed at `base`, written to `file`.
fn write_loopback_export(base: &str, file: &Path) {
    let text = fs::read_to_string(fixture_wxr()).expect("the fixture is there");
    let text = text.replace(
        MISSING_URL,
        &format!("{base}/wp-content/uploads/2003/05/missing.pdf"),
    );
    assert!(text.contains(base), "the address was replaced");
    fs::write(file, text).expect("writes the export");
}

/// The report's entry for the attachment `source_id` in the media pass, as JSON.
fn media_skip(report: &Json, source_id: i64) -> Option<String> {
    let media = report["passes"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == "media")?;
    media["skipped"]
        .as_array()?
        .iter()
        .find(|e| e["source_id"] == source_id)
        .map(|e| e["reason"].as_str().unwrap_or_default().to_owned())
}

#[test]
fn fetch_attachments_reaches_the_fetch_path() {
    rocket::async_test(async {
        let site = Site::installed("wp_fetch_flag").await;
        let (listener, base) = loopback();
        let file = site.folder.path().join("loopback.wxr");
        write_loopback_export(&base, &file);
        let report = site.report_path();
        let uploads = site.uploads();
        let output = site
            .command_for(
                &file,
                &[
                    "--fetch-attachments",
                    "--uploads",
                    uploads.to_str().unwrap(),
                    "--report",
                    report.to_str().unwrap(),
                ],
            )
            .output()
            .expect("runs the import");
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert!(
            !stderr(&output).contains("not available yet"),
            "{}",
            stderr(&output)
        );
        let json: Json = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
        let reason = media_skip(&json, 21).expect("the missing file is listed");
        assert!(
            reason.contains("is not fetched"),
            "the loopback address is refused by the fetch: {reason}"
        );
        assert_eq!(
            connections(&listener),
            0,
            "the refused address was never connected to"
        );
        // The local copy still comes first: the image is copied, not fetched.
        assert!(site.store().join("2003/05/image.jpg").is_file());
    });
}

#[test]
fn fetch_is_off_unless_the_flag_is_given() {
    rocket::async_test(async {
        let site = Site::installed("wp_fetch_off").await;
        let (listener, base) = loopback();
        let file = site.folder.path().join("loopback.wxr");
        write_loopback_export(&base, &file);
        let report = site.report_path();
        let uploads = site.uploads();
        let output = site
            .command_for(
                &file,
                &[
                    "--uploads",
                    uploads.to_str().unwrap(),
                    "--report",
                    report.to_str().unwrap(),
                ],
            )
            .output()
            .expect("runs the import");
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let json: Json = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
        let reason = media_skip(&json, 21).expect("the missing file is listed");
        assert!(reason.contains("not in the uploads folder"), "{reason}");
        assert_eq!(connections(&listener), 0);
    });
}

#[test]
fn a_dry_run_with_the_flag_makes_no_request_and_writes_nothing() {
    rocket::async_test(async {
        let site = Site::installed("wp_fetch_dry").await;
        let (listener, base) = loopback();
        let file = site.folder.path().join("loopback.wxr");
        write_loopback_export(&base, &file);
        let before = site.snapshot().await;
        let uploads = site.uploads();
        let output = site
            .command_for(
                &file,
                &[
                    "--dry-run",
                    "--fetch-attachments",
                    "--uploads",
                    uploads.to_str().unwrap(),
                ],
            )
            .output()
            .expect("runs the import");
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert!(
            stdout(&output).contains("not fetched in a dry run"),
            "{}",
            stdout(&output)
        );
        assert_eq!(site.snapshot().await, before, "no table changed");
        assert_eq!(site.store_files(), 0, "no file was written");
        assert_eq!(connections(&listener), 0, "a dry run makes no request");
    });
}
