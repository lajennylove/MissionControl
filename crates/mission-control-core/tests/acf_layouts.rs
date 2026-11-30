//! Tests for group and flexible content storage and reading as ACF does them (MC-T09, gap 3): a
//! group has no value of its own, each sub-field is stored as `group_sub` with its own reference
//! row; a flexible content field stores its layout names under its name, and each row's values as
//! `name_{i}_{sub}` with reference rows `_name_{i}_{sub}`. A read gives a group as an object and a
//! flexible content field as rows with `acf_fc_layout`, and formats the values inside them. They
//! run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::content::{get_post_meta, set_post_meta};
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldOptions, LayoutDef, LocationOperator, LocationParam,
    LocationRule, Origin, Registry, create_auto_draft, get_field, get_field_with, update_field,
};
use mission_control_testing::database;
use orbit_orm::Database;
use serde_json::{Map, Value, json};

/// A layout `name` with the `sub_fields`.
fn layout(name: &str, sub_fields: Vec<FieldDef>) -> LayoutDef {
    LayoutDef {
        key: format!("layout_{name}"),
        name: name.to_owned(),
        label: name.to_owned(),
        sub_fields,
        settings: Map::new(),
    }
}

/// The text field `key`/`name`.
fn text(key: &str, name: &str) -> FieldDef {
    FieldDef::new(key, name, name, FieldKindDef::Text)
}

/// A group on `post_type` `slug`: an address group (city and a date opened), a repeater of rows
/// each with a group of a tag, and a flexible content field with a paragraph and an image layout,
/// where the paragraph has a date.
fn register_fields(registry: &Registry, slug: &str) {
    let address = FieldDef::new(
        "field_address",
        "address",
        "Address",
        FieldKindDef::Group(Vec::new()),
    )
    .with_sub_fields(vec![
        text("field_city", "city"),
        FieldDef::new("field_opened", "opened", "Opened", FieldKindDef::Date),
    ]);
    let rows = FieldDef::new(
        "field_rows",
        "rows",
        "Rows",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![
        FieldDef::new(
            "field_extra",
            "extra",
            "Extra",
            FieldKindDef::Group(Vec::new()),
        )
        .with_sub_fields(vec![text("field_tag", "tag")]),
    ]);
    let content = FieldDef::new(
        "field_content",
        "content",
        "Content",
        FieldKindDef::FlexibleContent(Vec::new()),
    )
    .with_layouts(vec![
        layout(
            "paragraph",
            vec![
                text("field_body", "body"),
                FieldDef::new("field_when", "when", "When", FieldKindDef::Date),
            ],
        ),
        layout("image", vec![text("field_caption", "caption")]),
    ]);
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![address, rows, content],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_layouts", "Layouts")
        })
        .unwrap();
}

/// The raw value stored under `name` of post `id`, `None` when nothing is stored.
async fn raw(db: &Database, id: i64, name: &str) -> Option<Value> {
    get_post_meta(db, id, name).await.unwrap()
}

#[tokio::test]
async fn a_group_is_stored_as_its_sub_fields_with_no_value_of_its_own() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();

    assert!(
        update_field(
            db,
            &registry,
            draft.id,
            "address",
            json!({"city": "Paris", "opened": "2026-11-15"}),
        )
        .await
        .unwrap()
    );
    assert_eq!(
        raw(db, draft.id, "address_city").await,
        Some(json!("Paris"))
    );
    assert_eq!(
        raw(db, draft.id, "_address_city").await,
        Some(json!("field_city"))
    );
    // The date is stored as a date, as its own field stores it.
    assert_eq!(
        raw(db, draft.id, "address_opened").await,
        Some(json!("20261115"))
    );
    assert_eq!(raw(db, draft.id, "address").await, None);

    // The read gives the object, its sub-fields formatted (a date as d/m/Y).
    let address = get_field::<Value>(db, &registry, draft.id, "address")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(address, json!({"city": "Paris", "opened": "15/11/2026"}));
    let stored = get_field_with(
        db,
        &registry,
        draft.id,
        "address",
        FieldOptions {
            format: false,
            escape: false,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored, json!({"city": "Paris", "opened": "20261115"}));
}

#[tokio::test]
async fn a_group_saved_as_one_object_before_is_read_and_converted_on_its_next_save() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();
    set_post_meta(db, draft.id, "address", &json!({"city": "Lyon"}))
        .await
        .unwrap();

    let old = get_field::<Value>(db, &registry, draft.id, "address")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old, json!({"city": "Lyon"}));

    update_field(db, &registry, draft.id, "address", json!({"city": "Nice"}))
        .await
        .unwrap();
    assert_eq!(raw(db, draft.id, "address").await, None);
    assert_eq!(raw(db, draft.id, "address_city").await, Some(json!("Nice")));
}

#[tokio::test]
async fn a_flexible_content_field_stores_its_layout_names_and_each_rows_values() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();

    update_field(
        db,
        &registry,
        draft.id,
        "content",
        json!([
            {"acf_fc_layout": "paragraph", "body": "Hello", "when": "2026-11-15"},
            {"acf_fc_layout": "image", "caption": "Rocket"},
        ]),
    )
    .await
    .unwrap();

    assert_eq!(
        raw(db, draft.id, "content").await,
        Some(json!(["paragraph", "image"]))
    );
    assert_eq!(
        raw(db, draft.id, "_content").await,
        Some(json!("field_content"))
    );
    assert_eq!(
        raw(db, draft.id, "content_0_body").await,
        Some(json!("Hello"))
    );
    assert_eq!(
        raw(db, draft.id, "_content_0_body").await,
        Some(json!("field_body"))
    );
    assert_eq!(
        raw(db, draft.id, "content_0_when").await,
        Some(json!("20261115"))
    );
    assert_eq!(
        raw(db, draft.id, "content_1_caption").await,
        Some(json!("Rocket"))
    );

    // The read gives the rows in order, each with its layout and its values (dates formatted).
    let rows = get_field::<Value>(db, &registry, draft.id, "content")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rows,
        json!([
            {"acf_fc_layout": "paragraph", "body": "Hello", "when": "15/11/2026"},
            {"acf_fc_layout": "image", "caption": "Rocket"},
        ])
    );
}

#[tokio::test]
async fn a_saved_flexible_content_field_drops_the_rows_it_no_longer_has() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();
    update_field(
        db,
        &registry,
        draft.id,
        "content",
        json!([
            {"acf_fc_layout": "image", "caption": "One"},
            {"acf_fc_layout": "image", "caption": "Two"},
        ]),
    )
    .await
    .unwrap();

    update_field(
        db,
        &registry,
        draft.id,
        "content",
        json!([{"acf_fc_layout": "paragraph", "body": "Only"}]),
    )
    .await
    .unwrap();
    assert_eq!(
        raw(db, draft.id, "content").await,
        Some(json!(["paragraph"]))
    );
    assert_eq!(raw(db, draft.id, "content_1_caption").await, None);
    assert_eq!(raw(db, draft.id, "_content_1_caption").await, None);
    assert_eq!(
        raw(db, draft.id, "content_0_body").await,
        Some(json!("Only"))
    );
}

#[tokio::test]
async fn a_row_of_an_unknown_layout_reads_with_its_layout_name_only() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();
    set_post_meta(db, draft.id, "content", &json!(["gone"]))
        .await
        .unwrap();

    let rows = get_field::<Value>(db, &registry, draft.id, "content")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rows, json!([{"acf_fc_layout": "gone"}]));
}

#[tokio::test]
async fn a_group_inside_a_repeater_row_is_stored_with_the_nested_names() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_lay")).unwrap();
    register_fields(&registry, "rs_lay");
    let draft = create_auto_draft(db, "rs_lay", author).await.unwrap();

    update_field(
        db,
        &registry,
        draft.id,
        "rows",
        json!([{"extra": {"tag": "first"}}, {"extra": {"tag": "second"}}]),
    )
    .await
    .unwrap();
    assert_eq!(raw(db, draft.id, "rows").await, Some(json!(2)));
    assert_eq!(
        raw(db, draft.id, "rows_1_extra_tag").await,
        Some(json!("second"))
    );
    assert_eq!(
        raw(db, draft.id, "_rows_1_extra_tag").await,
        Some(json!("field_tag"))
    );

    let rows = get_field::<Value>(db, &registry, draft.id, "rows")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rows,
        json!([{"extra": {"tag": "first"}}, {"extra": {"tag": "second"}}])
    );
}
