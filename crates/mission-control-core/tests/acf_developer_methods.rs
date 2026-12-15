//! Tests for the developer methods that read and write field values as ACF's API does (MC-T09,
//! decision c): `get_fields`, `get_field_object`, the row loop (`get_rows`, a row's
//! `get_sub_field`), `add_row`, `update_row`, `delete_row` (1-based rows), and `update_field`.
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldOptions, LocationOperator, LocationParam, LocationRule, Origin,
    Registry, add_row, create_auto_draft, delete_row, get_field, get_field_object, get_fields,
    get_rows, update_field, update_row,
};
use mission_control_testing::database;
use serde_json::{Value, json};

/// A group on `slug` with a text `publisher`, a select `format` (`value` by default), a select
/// `shelf` with `return_format` `label`, and a repeater `chapters` of `title` and `pages`.
fn register(registry: &Registry, slug: &str) {
    let choices = vec![
        ("hardcover".to_owned(), "Hardcover".to_owned()),
        ("paperback".to_owned(), "Paperback".to_owned()),
    ];
    let mut shelf = FieldDef::new(
        "field_shelf",
        "shelf",
        "Shelf",
        FieldKindDef::Select(choices.clone()),
    );
    shelf
        .settings
        .insert("return_format".to_owned(), json!("label"));
    let chapters = FieldDef::new(
        "field_chapters",
        "chapters",
        "Chapters",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![
        FieldDef::new("field_chapter_title", "title", "Title", FieldKindDef::Text),
        FieldDef::new(
            "field_chapter_pages",
            "pages",
            "Pages",
            FieldKindDef::Number,
        ),
    ]);
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new(
                    "field_publisher",
                    "publisher",
                    "Publisher",
                    FieldKindDef::Text,
                ),
                FieldDef::new(
                    "field_format",
                    "format",
                    "Format",
                    FieldKindDef::Select(choices),
                ),
                shelf,
                chapters,
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_methods", "Methods")
        })
        .unwrap();
}

#[tokio::test]
async fn get_fields_gives_every_field_the_post_has_a_value_for() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_methods")).unwrap();
    register(&registry, "rs_methods");
    let draft = create_auto_draft(db, "rs_methods", author).await.unwrap();

    assert!(
        update_field(db, &registry, draft.id, "publisher", json!("Penguin"))
            .await
            .unwrap()
    );
    assert!(
        update_field(db, &registry, draft.id, "shelf", json!("paperback"))
            .await
            .unwrap()
    );

    let all = get_fields(db, &registry, draft.id, FieldOptions::default())
        .await
        .unwrap();
    assert_eq!(all.get("publisher"), Some(&json!("Penguin")));
    assert_eq!(
        all.get("shelf"),
        Some(&json!("Paperback")),
        "formatted, as get_field does"
    );
    assert!(
        !all.contains_key("format"),
        "no value, no reference: {all:?}"
    );
    assert!(!all.contains_key("chapters"), "{all:?}");
}

#[tokio::test]
async fn get_field_object_gives_the_field_and_its_value() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_methods")).unwrap();
    register(&registry, "rs_methods");
    let draft = create_auto_draft(db, "rs_methods", author).await.unwrap();
    update_field(db, &registry, draft.id, "shelf", json!("hardcover"))
        .await
        .unwrap();

    let object = get_field_object(db, &registry, draft.id, "shelf", FieldOptions::default())
        .await
        .unwrap()
        .expect("the field");
    assert_eq!(object.field.label, "Shelf");
    assert_eq!(object.field.key, "field_shelf");
    assert_eq!(object.value, json!("Hardcover"));
    assert!(
        get_field_object(db, &registry, draft.id, "no_such", FieldOptions::default())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn rows_are_numbered_from_one_and_read_by_sub_field() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_methods")).unwrap();
    register(&registry, "rs_methods");
    let draft = create_auto_draft(db, "rs_methods", author).await.unwrap();
    update_field(
        db,
        &registry,
        draft.id,
        "chapters",
        json!([{"title": "One", "pages": 10}, {"title": "Two", "pages": 12}]),
    )
    .await
    .unwrap();

    let rows = get_rows(db, &registry, draft.id, "chapters", FieldOptions::default())
        .await
        .unwrap()
        .expect("a repeater");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.rows()[0].index(), 1);
    assert_eq!(rows.rows()[1].index(), 2);
    assert_eq!(rows.rows()[1].get_sub_field("title"), Some(&json!("Two")));
    assert_eq!(rows.rows()[0].get_sub_field("pages"), Some(&json!(10)));

    assert!(
        get_rows(
            db,
            &registry,
            draft.id,
            "publisher",
            FieldOptions::default()
        )
        .await
        .unwrap()
        .is_none(),
        "have_rows on a field that is not a repeater has no rows"
    );
}

#[tokio::test]
async fn add_update_and_delete_rows_use_acf_row_numbers() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_methods")).unwrap();
    register(&registry, "rs_methods");
    let draft = create_auto_draft(db, "rs_methods", author).await.unwrap();
    update_field(
        db,
        &registry,
        draft.id,
        "chapters",
        json!([{"title": "One", "pages": 10}, {"title": "Two", "pages": 12}]),
    )
    .await
    .unwrap();

    assert_eq!(
        add_row(
            db,
            &registry,
            draft.id,
            "chapters",
            json!({"title": "Three", "pages": 3})
        )
        .await
        .unwrap(),
        Some(3),
        "add_row gives the new count"
    );
    assert!(
        update_row(
            db,
            &registry,
            draft.id,
            "chapters",
            1,
            json!({"title": "Uno", "pages": 11})
        )
        .await
        .unwrap()
    );
    assert!(
        delete_row(db, &registry, draft.id, "chapters", 2)
            .await
            .unwrap()
    );
    assert!(
        !delete_row(db, &registry, draft.id, "chapters", 9)
            .await
            .unwrap()
    );
    assert!(
        !delete_row(db, &registry, draft.id, "chapters", 0)
            .await
            .unwrap()
    );

    let titles: Vec<Value> = get_field::<Value>(db, &registry, draft.id, "chapters")
        .await
        .unwrap()
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["title"].clone())
        .collect();
    assert_eq!(titles, vec![json!("Uno"), json!("Three")]);
    assert_eq!(
        add_row(db, &registry, draft.id, "publisher", json!({}))
            .await
            .unwrap(),
        None,
        "a field that is not a repeater takes no rows"
    );
}

#[tokio::test]
async fn update_field_refuses_a_name_no_group_defines() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_methods")).unwrap();
    register(&registry, "rs_methods");
    let draft = create_auto_draft(db, "rs_methods", author).await.unwrap();

    assert!(
        !update_field(db, &registry, draft.id, "no_such", json!("x"))
            .await
            .unwrap(),
        "ACF's update_field gives false for a field it cannot find"
    );
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "publisher")
            .await
            .unwrap(),
        None
    );
}
