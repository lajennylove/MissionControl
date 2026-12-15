//! The installer's Log In button (MC-T39): an inline-block with a line height of its own, so it
//! sits inside its line on the success page and does not paint over the line above it.
//!
//! The views are checked as files, the way `editor_fixes.rs` does, so the test runs on SQLite.

use std::path::{Path, PathBuf};

/// A file of the repository, read as text.
fn repository_file(relative: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_finished_page_uses_the_button_class_with_unchanged_wording() {
    let finished = repository_file("crates/mission-control-app/views/install/finished.propel");
    assert!(
        finished.contains("<a href=\"{{ $login }}\" class=\"button\">Log In</a>"),
        "{finished}"
    );
    assert!(finished.contains(
        "Mission Control is restarting with its new configuration. In a few seconds, visit "
    ));
    assert!(finished.contains("with your email address and password.</p>"));
}

#[test]
fn the_button_is_a_one_line_inline_block_aligned_in_its_line() {
    let layout = repository_file("crates/mission-control-app/views/install/layout.propel");
    let button = layout
        .lines()
        .find(|line| line.trim_start().starts_with(".button {"))
        .expect("the layout styles .button");
    for rule in [
        "white-space: nowrap",
        "display: inline-block",
        "vertical-align: middle",
        "line-height: 2",
    ] {
        assert!(button.contains(rule), "{rule} missing: {button}");
    }
    // Vertical padding would grow the box into the line above.
    assert!(button.contains("padding: 0 14px"), "{button}");
}
