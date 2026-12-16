//! End to end (WP2MC W11, plan section 7): `import wordpress` on a freshly installed site, with the
//! fixture export in `tests/fixtures/wordpress/` and its uploads folder.
//!
//! The first run is checked against the rows it writes and the report it prints and saves. A
//! second run must add nothing. A `--dry-run` writes nothing and reports what a run would do. A
//! corrupt export writes nothing.
//!
//! The fixture holds: terms (a parent category and its child, a tag, a custom term), two users, a
//! post of each status that maps (publish, draft, future, private), a parent page with a child,
//! an attachment with its image, an attachment whose file is missing, an author who is not in the
//! file, a post of an unknown type, a comment, a sticky post, `_edit_last`, `_edit_lock` and
//! `_thumbnail_id`.

mod wordpress_support;

use std::fs;

use orbit_orm::{Database, Value, raw};
use serde_json::Value as Json;
use wordpress_support::{Site, code, fixture_wxr, stderr, stdout};

/// One pass of the saved report.
fn pass<'a>(report: &'a Json, name: &str) -> &'a Json {
    report["passes"]
        .as_array()
        .expect("the report has passes")
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("the report has the {name} pass"))
}

/// The `(source_id, reason)` of each entry in a list of the pass.
fn entries(pass: &Json, list: &str) -> Vec<(i64, String)> {
    pass[list]
        .as_array()
        .expect("a list")
        .iter()
        .map(|e| {
            (
                e["source_id"].as_i64().expect("an ID"),
                e["reason"].as_str().expect("a reason").to_owned(),
            )
        })
        .collect()
}

fn read_report(path: &std::path::Path) -> Json {
    serde_json::from_str(&fs::read_to_string(path).expect("the report was written"))
        .expect("the report is JSON")
}

/// The first text value of one query, or `None` when no row matches.
async fn text(site: &Site, sql: &str, params: &[Value]) -> Option<String> {
    let db = Database::connect(site.scratch.url())
        .await
        .expect("connects");
    let row: Option<(String,)> = raw::fetch_optional(&db, sql, params)
        .await
        .expect("the query runs");
    db.close().await;
    row.map(|row| row.0)
}

/// The post ID of the post with `title`, or panics.
async fn post_id(site: &Site, title: &str) -> i64 {
    site.scalar(
        "SELECT id FROM posts WHERE title = ?",
        &[Value::from(title)],
    )
    .await
}

#[test]
fn a_fresh_site_takes_the_export_and_a_second_run_adds_nothing() {
    rocket::async_test(async {
        let site = Site::installed("wp_e2e").await;
        let uploads = site.uploads();
        let report = site.report_path();
        let first = site.import(&[
            "--uploads",
            uploads.to_str().unwrap(),
            "--report",
            report.to_str().unwrap(),
        ]);
        assert_eq!(code(&first), 0, "{}", stderr(&first));
        let json = read_report(&report);
        assert_eq!(json["dry_run"], false);
        let names: Vec<&str> = json["passes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["terms", "users", "media", "posts"]);

        // Rows: five posts, two pages and one attachment. The missing file makes no row, and the
        // event (an unknown type) makes none.
        assert_eq!(
            site.scalar("SELECT COUNT(*) FROM posts WHERE post_type = 'post'", &[])
                .await,
            5
        );
        assert_eq!(
            site.scalar("SELECT COUNT(*) FROM posts WHERE post_type = 'page'", &[])
                .await,
            2
        );
        assert_eq!(
            site.scalar(
                "SELECT COUNT(*) FROM posts WHERE post_type = 'attachment'",
                &[]
            )
            .await,
            1
        );
        assert_eq!(site.post_count().await, 8);

        // Statuses map one to one.
        for (title, status) in [
            ("Hello world", "publish"),
            ("Draft notes", "draft"),
            ("Launch day", "future"),
            ("Private plans", "private"),
            ("About", "publish"),
        ] {
            assert_eq!(
                text(
                    &site,
                    "SELECT status FROM posts WHERE title = ?",
                    &[Value::from(title)]
                )
                .await
                .as_deref(),
                Some(status),
                "the status of {title}"
            );
        }

        // The child category keeps its parent (launches under news).
        assert_eq!(
            site.scalar(
                "SELECT COUNT(*) FROM term_taxonomy child \
                 JOIN term_taxonomy parent ON child.parent_id = parent.id \
                 JOIN terms ct ON ct.id = child.term_id \
                 JOIN terms pt ON pt.id = parent.term_id \
                 WHERE child.taxonomy = 'category' AND ct.slug = 'launches' AND pt.slug = 'news'",
                &[]
            )
            .await,
            1,
            "launches is a child of news"
        );

        // A child page keeps its parent.
        assert_eq!(
            site.scalar(
                "SELECT COUNT(*) FROM posts child JOIN posts parent ON child.parent_id = parent.id \
                 WHERE child.title = 'Team' AND parent.title = 'About'",
                &[]
            )
            .await,
            1,
            "Team is a child of About"
        );

        // The featured image is the attachment, and the attachment belongs to its post.
        let image = post_id_of_attachment(&site, "Image").await;
        let hello = post_id(&site, "Hello world").await;
        assert_eq!(
            text(
                &site,
                "SELECT m.meta_value FROM post_meta m JOIN posts p ON m.post_id = p.id \
                 WHERE p.title = 'Hello world' AND m.meta_key = '_thumbnail_id'",
                &[]
            )
            .await,
            Some(image.to_string()),
            "the featured image is the imported attachment"
        );
        assert_eq!(
            site.scalar(
                "SELECT parent_id FROM posts WHERE id = ?",
                &[Value::Int(image)]
            )
            .await,
            hello,
            "the image is linked to its post"
        );

        // _edit_last names the new user, and _edit_lock is not copied.
        let alice = site
            .scalar("SELECT id FROM users WHERE name = 'alice'", &[])
            .await;
        assert_eq!(
            text(
                &site,
                "SELECT m.meta_value FROM post_meta m JOIN posts p ON m.post_id = p.id \
                 WHERE p.title = 'Hello world' AND m.meta_key = '_edit_last'",
                &[]
            )
            .await,
            Some(alice.to_string()),
            "_edit_last is the new ID of alice"
        );
        assert_eq!(
            site.scalar(
                "SELECT COUNT(*) FROM post_meta WHERE meta_key = '_edit_lock'",
                &[]
            )
            .await,
            0
        );
        // Other meta is copied as it was read, the serialised array as JSON.
        assert!(
            text(
                &site,
                "SELECT meta_value FROM post_meta WHERE meta_key = 'layout'",
                &[]
            )
            .await
            .is_some_and(|v| v.contains("xl")),
            "the serialised layout meta is kept"
        );

        // The author who is not in the file is the importing admin.
        let admin = site
            .scalar("SELECT id FROM users WHERE name = 'admin'", &[])
            .await;
        assert_eq!(
            site.scalar(
                "SELECT author_id FROM posts WHERE title = 'Rocket news'",
                &[]
            )
            .await,
            admin
        );

        // The report: the missing file, the unknown type, the author note, the dropped fields.
        let media = pass(&json, "media");
        assert_eq!(media["imported"], 1, "the image is copied");
        let missing = entries(media, "skipped");
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_eq!(missing[0].0, 21);
        assert!(missing[0].1.contains("missing.pdf"), "{missing:?}");
        assert!(
            missing[0].1.contains("not in the uploads folder"),
            "{missing:?}"
        );
        let posts = pass(&json, "posts");
        assert_eq!(posts["imported"], 7, "five posts and two pages");
        let skipped = entries(posts, "skipped");
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert_eq!(skipped[0].0, 30);
        assert!(skipped[0].1.contains("event"), "{skipped:?}");
        assert_eq!(posts["dropped"]["comments"], 1);
        assert_eq!(posts["dropped"]["sticky"], 1);
        let notes = entries(posts, "notes");
        assert!(
            notes
                .iter()
                .any(|(id, reason)| *id == 40 && reason.contains("not in the file")),
            "{notes:?}"
        );
        let users = pass(&json, "users");
        assert_eq!(users["imported"], 2);
        let user_notes = entries(users, "notes");
        assert_eq!(
            user_notes
                .iter()
                .filter(|(_, reason)| reason.contains("no password is imported"))
                .count(),
            2,
            "each new user is listed: {user_notes:?}"
        );

        // The file and its sizes are in the store, at the WordPress folder.
        assert!(site.store().join("2003/05/image.jpg").is_file());
        assert!(site.store_files() > 1, "the sizes were made too");

        // A second run adds nothing: no table changes and every item is already imported.
        let after_first = site.snapshot().await;
        let second_report = site.folder.path().join("second.json");
        let second = site.import(&[
            "--uploads",
            uploads.to_str().unwrap(),
            "--report",
            second_report.to_str().unwrap(),
        ]);
        assert_eq!(code(&second), 0, "{}", stderr(&second));
        assert_eq!(site.snapshot().await, after_first, "no row was added");
        let again = read_report(&second_report);
        for name in ["terms", "users", "media", "posts"] {
            assert_eq!(pass(&again, name)["imported"], 0, "{name} imports nothing");
        }
        assert_eq!(pass(&again, "posts")["already_imported"], 7);
        assert_eq!(pass(&again, "media")["already_imported"], 1);
    });
}

/// The post ID of the attachment titled `title`.
async fn post_id_of_attachment(site: &Site, title: &str) -> i64 {
    site.scalar(
        "SELECT id FROM posts WHERE title = ? AND post_type = 'attachment'",
        &[Value::from(title)],
    )
    .await
}

#[test]
fn a_dry_run_writes_nothing_and_counts_what_a_run_would_do() {
    rocket::async_test(async {
        let site = Site::installed("wp_e2e_dry").await;
        let uploads = site.uploads();
        let dry_report = site.report_path();
        let before = site.snapshot().await;
        let dry = site.import(&[
            "--dry-run",
            "--uploads",
            uploads.to_str().unwrap(),
            "--report",
            dry_report.to_str().unwrap(),
        ]);
        assert_eq!(code(&dry), 0, "{}", stderr(&dry));
        assert!(stdout(&dry).starts_with("Dry run: nothing was written"));
        assert_eq!(site.snapshot().await, before, "no table changed");
        assert_eq!(site.store_files(), 0, "no file was written");
        let dry_json = read_report(&dry_report);
        assert_eq!(dry_json["dry_run"], true);

        // The real run that follows counts the same as the dry run did.
        let real_report = site.folder.path().join("real.json");
        let real = site.import(&[
            "--uploads",
            uploads.to_str().unwrap(),
            "--report",
            real_report.to_str().unwrap(),
        ]);
        assert_eq!(code(&real), 0, "{}", stderr(&real));
        let real_json = read_report(&real_report);
        for name in ["terms", "users", "media", "posts"] {
            for count in ["imported", "already_imported", "reimported"] {
                assert_eq!(
                    pass(&dry_json, name)[count],
                    pass(&real_json, name)[count],
                    "{name} {count} on a dry run and a real run"
                );
            }
        }
    });
}

#[test]
fn a_corrupt_export_exits_1_and_writes_nothing() {
    rocket::async_test(async {
        let site = Site::installed("wp_e2e_corrupt").await;
        let before = site.snapshot().await;
        // The first half of the fixture: the channel is never closed.
        let full = fs::read(fixture_wxr()).expect("the fixture is there");
        let corrupt = site.folder.path().join("corrupt.wxr");
        fs::write(&corrupt, &full[..full.len() / 2]).expect("writes the corrupt export");
        let uploads = site.uploads();
        let output = site
            .command_for(&corrupt, &["--uploads", uploads.to_str().unwrap()])
            .output()
            .expect("runs the import");
        assert_eq!(code(&output), 1, "{}", stdout(&output));
        assert!(
            stderr(&output).contains("nothing was imported"),
            "{}",
            stderr(&output)
        );
        assert_eq!(site.snapshot().await, before, "no table changed");
        assert_eq!(site.store_files(), 0);
    });
}
