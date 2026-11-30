//! Tests for field values on locations other than posts (MC-T09, gap 4): a user, a term and the
//! options page. A value is saved and read under the location, as ACF's `update_field` and
//! `get_field` do with `user_5`, `term_3` and `option`: a user's and a term's values are their meta,
//! and an options page's values are options named `options_{name}` with the reference
//! `_options_{name}`. They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite
//! file when it is unset.

mod common;

use std::borrow::Cow;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_option, get_term_meta, get_user_meta,
};
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldLocation, Origin, Registry, get_field, update_field,
};
use mission_control_testing::database;
use serde_json::json;

/// A code group with a text field `bio`, a text field `motto`, and a repeater `tags` of a text
/// `tag`, on no location: the field is found by name, as ACF finds a field of any group.
fn register_fields(registry: &Registry) {
    let tags = FieldDef::new(
        "field_tags",
        "tags",
        "Tags",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![FieldDef::new(
        "field_tag",
        "tag",
        "Tag",
        FieldKindDef::Text,
    )]);
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new("field_bio", "bio", "Bio", FieldKindDef::Text),
                FieldDef::new("field_motto", "motto", "Motto", FieldKindDef::Text),
                tags,
            ],
            ..FieldGroupDef::new("group_locations", "Locations")
        })
        .unwrap();
}

#[tokio::test]
async fn a_user_field_is_saved_and_read_as_the_users_meta() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_loc")).unwrap();
    register_fields(&registry);
    let user = FieldLocation::User(author);

    assert!(
        update_field(db, &registry, user.clone(), "bio", json!("Ada writes"))
            .await
            .unwrap()
    );
    assert_eq!(
        get_user_meta(db, author, "bio").await.unwrap(),
        Some(json!("Ada writes"))
    );
    assert_eq!(
        get_user_meta(db, author, "_bio").await.unwrap(),
        Some(json!("field_bio"))
    );
    assert_eq!(
        get_field::<String>(db, &registry, user, "bio")
            .await
            .unwrap(),
        Some("Ada writes".to_owned())
    );
}

#[tokio::test]
async fn a_term_field_is_saved_and_read_as_the_terms_meta() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    register_fields(&registry);
    let genre = Taxonomy {
        name: Cow::Borrowed("genre"),
        hierarchical: false,
        object_types: Cow::Borrowed(&[]),
    };
    let term = Term::create(db, &genre, NewTerm::new("Mysteries"))
        .await
        .unwrap();
    let _ = author;
    let location = FieldLocation::Term(term.term_id);

    assert!(
        update_field(
            db,
            &registry,
            location.clone(),
            "motto",
            json!("Who did it")
        )
        .await
        .unwrap()
    );
    assert_eq!(
        get_term_meta(db, term.term_id, "motto").await.unwrap(),
        Some(json!("Who did it"))
    );
    assert_eq!(
        get_field::<String>(db, &registry, location, "motto")
            .await
            .unwrap(),
        Some("Who did it".to_owned())
    );
}

#[tokio::test]
async fn an_options_field_is_saved_as_options_with_the_options_prefix() {
    let test = database().await;
    let db = test.db();
    let _author = setup(db).await;
    let registry = Registry::default();
    register_fields(&registry);
    let options = FieldLocation::Option;

    assert!(
        update_field(db, &registry, options.clone(), "motto", json!("Go further"))
            .await
            .unwrap()
    );
    assert_eq!(
        get_option(db, "options_motto").await.unwrap(),
        Some(json!("Go further"))
    );
    assert_eq!(
        get_option(db, "_options_motto").await.unwrap(),
        Some(json!("field_motto"))
    );
    assert_eq!(
        get_field::<String>(db, &registry, options, "motto")
            .await
            .unwrap(),
        Some("Go further".to_owned())
    );
}

#[tokio::test]
async fn a_repeater_on_the_options_page_nests_under_the_options_prefix() {
    let test = database().await;
    let db = test.db();
    let _author = setup(db).await;
    let registry = Registry::default();
    register_fields(&registry);
    let options = FieldLocation::Option;

    update_field(
        db,
        &registry,
        options.clone(),
        "tags",
        json!([{"tag": "space"}, {"tag": "moon"}]),
    )
    .await
    .unwrap();
    assert_eq!(
        get_option(db, "options_tags").await.unwrap(),
        Some(json!(2))
    );
    assert_eq!(
        get_option(db, "options_tags_1_tag").await.unwrap(),
        Some(json!("moon"))
    );
    assert_eq!(
        get_field::<serde_json::Value>(db, &registry, options, "tags")
            .await
            .unwrap(),
        Some(json!([{"tag": "space"}, {"tag": "moon"}]))
    );
}

/// A form save of the options page's fields (gap 1: the save path the options screen uses, gap 2
/// the screen itself) stores each value as ACF's `update_field( $name, $value, 'option' )` does.
#[tokio::test]
async fn an_options_form_save_stores_each_field_as_an_option() {
    use mission_control_core::admin::location_fields::{load_values, save_values, screen_fields};
    use mission_control_core::content::get_option;
    use serde_json::json;

    let test = database().await;
    let db = test.db();
    setup(db).await;
    let registry = Registry::default();
    register_fields(&registry);
    let groups = registry.all_field_groups();
    let mut names = std::collections::HashSet::new();
    let fields: Vec<_> = screen_fields("options", &groups, &mut names)
        .into_iter()
        .map(|(_, field)| field)
        .filter(|field| field.def.name == "bio")
        .collect();
    assert_eq!(fields.len(), 1);

    // The form's input is named by the field's key (`field_bio`).
    let input: serde_json::Map<String, serde_json::Value> =
        [(fields[0].field.clone(), json!("Rocket fan"))]
            .into_iter()
            .collect();
    save_values(db, None, &FieldLocation::Option, &fields, &input)
        .await
        .unwrap();

    assert_eq!(
        get_option(db, "options_bio").await.unwrap(),
        Some(json!("Rocket fan"))
    );
    let read = load_values(db, &FieldLocation::Option, &fields)
        .await
        .unwrap();
    assert_eq!(read.get(&fields[0].field), Some(&json!("Rocket fan")));
}
