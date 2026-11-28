//! The fixes after the browser E2E pass on the post and page editors, one section per item of
//! `docs/editor-fixes-report.md`.
//!
//! The panel runs on MySQL and MariaDB only (Ruling R119), so what the panel serves is checked
//! here through the files and functions it is made of, which run on SQLite: the editor's
//! scripts, the installer's views, and the core functions the routes call.

use std::path::{Path, PathBuf};

/// A file of the repository, read as text.
fn repository_file(relative: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// Item 11: the installer's Log In button keeps its text on one line.

#[test]
fn the_install_buttons_keep_their_text_on_one_line() {
    let layout = repository_file("crates/mission-control-app/views/install/layout.propel");
    let button = layout
        .lines()
        .find(|line| line.trim_start().starts_with(".button {"))
        .expect("the layout styles .button");
    assert!(button.contains("white-space: nowrap"), "{button}");
    // The wording is unchanged.
    let finished = repository_file("crates/mission-control-app/views/install/finished.propel");
    assert!(
        finished.contains("<a href=\"{{ $login }}\" class=\"button\">Log In</a>"),
        "{finished}"
    );
}

// Item 7: a custom taxonomy's box uses the taxonomy's own labels.

use ignite_panel::ignite_core::RuntimeResource;
use mission_control_core::types::{
    Origin, PostTypeDef, Registry, Support, TaxonomyDef, post_type_resource,
};

/// A public Books type with a hierarchical Genre taxonomy attached to it.
fn books_with_genres() -> (PostTypeDef, Registry) {
    let def = PostTypeDef {
        public: true,
        supports: vec![Support::Title, Support::Editor],
        ..PostTypeDef::new("book", "Books", "Book")
    };
    let genre = TaxonomyDef {
        hierarchical: true,
        origin: Origin::Code,
        ..TaxonomyDef::new("genre", &["book"], "Genres", "Genre")
    };
    let registry = Registry::default();
    registry.register(genre).unwrap();
    (def, registry)
}

fn label_of<'a>(resource: &'a RuntimeResource, name: &str) -> &'a str {
    &resource
        .fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the form has a `{name}` field"))
        .label
}

#[test]
fn the_genre_box_is_labelled_with_the_taxonomys_singular_name() {
    let (def, registry) = books_with_genres();
    let resource = post_type_resource(&def, &registry);
    assert_eq!(label_of(&resource, "tax_genre"), "Genres");
    // The text field of the new terms carries `add_new_item`: the box's link and button.
    assert_eq!(label_of(&resource, "new_genre"), "Add New Genre");

    // The script reads that label instead of a fixed "Category".
    let script = repository_file("assets/editor/terms.js");
    assert!(script.contains("newWrap.querySelector('label')"), "{script}");
    assert!(script.contains("button('+ ' + addNew,"), "{script}");
    assert!(!script.contains("button('+ Add New Category'"), "{script}");
    assert!(!script.contains("setAttribute('aria-label', 'New Category Name')"));
}

#[test]
fn the_category_box_keeps_wordpresss_words() {
    let def = mission_control_core::types::builtin_post_types()
        .into_iter()
        .find(|def| def.slug == "post")
        .unwrap();
    let resource = post_type_resource(&def, &Registry::default());
    assert_eq!(label_of(&resource, "new_category"), "Add New Category");
}
