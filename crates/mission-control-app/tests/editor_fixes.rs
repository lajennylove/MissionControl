//! The fixes after the browser E2E pass on the post and page editors, one section per item of
//! `docs/editor-fixes-report.md`.
//!
//! The panel runs on MySQL and MariaDB only (Ruling R119), so what the panel serves is checked
//! here through the files and functions it is made of, which run on SQLite: the editor's
//! scripts, the installer's views, and the core functions the routes call.

mod admin_support;

use std::path::{Path, PathBuf};

use admin_support::{get, location, post, run, sign_in, token, user};
use mission_control_core::admin::managers::field_groups::PHASE_ONE_TYPES;
use orbit_orm::raw;
use rocket::http::Status;
use serde_json::Value;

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
    assert!(
        script.contains("newWrap.querySelector('label')"),
        "{script}"
    );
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

// Item 5: the Field Groups manager offers Ignite's Repeater kind.

#[test]
fn the_field_type_list_has_the_repeater() {
    assert!(PHASE_ONE_TYPES.contains(&("repeater", "Repeater")));
}

/// MySQL and MariaDB only: a field group with a repeater of two sub-fields is stored as ACF
/// stores it, and the editor shows the sub-fields again.
#[test]
fn a_repeater_with_two_sub_fields_is_saved_and_shown_again() {
    run("editor_fixes_repeater", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/field-groups",
            &[
                ("_token", csrf.as_str()),
                ("title", "Tracks"),
                ("fields[0][label]", "Tracks"),
                ("fields[0][name]", "tracks"),
                ("fields[0][type]", "repeater"),
                ("fields[0][key]", "field_tracks00001"),
                ("fields[0][sub_fields][0][label]", "Title"),
                ("fields[0][sub_fields][0][name]", "title"),
                ("fields[0][sub_fields][0][type]", "text"),
                ("fields[0][sub_fields][1][label]", "Length"),
                ("fields[0][sub_fields][1][name]", "length"),
                ("fields[0][sub_fields][1][type]", "number"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let to = location(&response);
        let rows: Vec<(String,)> = raw::fetch_all(
            &*db,
            "SELECT definition FROM field_groups WHERE title = ?",
            &["Tracks".into()],
        )
        .await
        .unwrap();
        let stored: Value = serde_json::from_str(&rows.first().expect("stored").0).unwrap();
        assert_eq!(stored["fields"][0]["type"], "repeater", "{stored}");
        assert_eq!(stored["fields"][0]["sub_fields"][1]["name"], "length");
        let (status, html) = get(&client, &to).await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("fields[0][sub_fields][1][name]"), "{html}");
    });
}
