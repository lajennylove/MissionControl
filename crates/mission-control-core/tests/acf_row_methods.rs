//! The row methods of a flexible content field (MC-T09, gap 4): as ACF's `get_rows`, `add_row`,
//! `update_row` and `delete_row` work on a flexible content field, a row is a layout's values with
//! its `acf_fc_layout`, and `add_row` and `update_row` refuse a row whose layout the field does
//! not have. A group has no rows, so the methods leave it alone, as ACF's do.

mod common;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldOptions, LayoutDef, LocationOperator, LocationParam,
    LocationRule, Origin, Registry, add_row, create_auto_draft, delete_row, get_rows, update_row,
};
use mission_control_testing::database;
use serde_json::{Map, json};

fn layout(name: &str, sub_fields: Vec<FieldDef>) -> LayoutDef {
    LayoutDef {
        key: format!("layout_{name}"),
        name: name.to_owned(),
        label: name.to_owned(),
        sub_fields,
        settings: Map::new(),
    }
}

fn register_fields(registry: &Registry, slug: &str) {
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new(
                    "field_content",
                    "content",
                    "Content",
                    FieldKindDef::FlexibleContent(Vec::new()),
                )
                .with_layouts(vec![
                    layout(
                        "quote",
                        vec![FieldDef::new(
                            "field_words",
                            "words",
                            "Words",
                            FieldKindDef::Text,
                        )],
                    ),
                    layout(
                        "note",
                        vec![FieldDef::new(
                            "field_body",
                            "body",
                            "Body",
                            FieldKindDef::Text,
                        )],
                    ),
                ]),
                FieldDef::new(
                    "field_address",
                    "address",
                    "Address",
                    FieldKindDef::Group(Vec::new()),
                )
                .with_sub_fields(vec![FieldDef::new(
                    "field_city",
                    "city",
                    "City",
                    FieldKindDef::Text,
                )]),
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_rows", "Rows")
        })
        .unwrap();
}

#[tokio::test]
async fn the_row_methods_work_on_a_flexible_content_field() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_flex")).unwrap();
    register_fields(&registry, "rs_flex");
    let post = create_auto_draft(db, "rs_flex", author).await.unwrap();

    // add_row appends a row of a layout the field has, and gives the new count.
    assert_eq!(
        add_row(
            db,
            &registry,
            post.id,
            "content",
            json!({"acf_fc_layout": "quote", "words": "hi"})
        )
        .await
        .unwrap(),
        Some(1)
    );
    assert_eq!(
        add_row(
            db,
            &registry,
            post.id,
            "content",
            json!({"acf_fc_layout": "note", "body": "b"})
        )
        .await
        .unwrap(),
        Some(2)
    );
    // A row without a layout the field has is refused.
    assert_eq!(
        add_row(
            db,
            &registry,
            post.id,
            "content",
            json!({"acf_fc_layout": "nope"})
        )
        .await
        .unwrap(),
        None
    );

    let rows = get_rows(db, &registry, post.id, "content", FieldOptions::default())
        .await
        .unwrap()
        .expect("a flexible content field has rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.rows()[0].get_sub_field("acf_fc_layout"),
        Some(&json!("quote"))
    );
    assert_eq!(rows.rows()[0].get_sub_field("words"), Some(&json!("hi")));
    assert_eq!(rows.rows()[1].get_sub_field("body"), Some(&json!("b")));

    // update_row replaces row 1, and keeps the layout it is given.
    assert!(
        update_row(
            db,
            &registry,
            post.id,
            "content",
            1,
            json!({"acf_fc_layout": "quote", "words": "bye"}),
        )
        .await
        .unwrap()
    );
    let rows = get_rows(db, &registry, post.id, "content", FieldOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rows.rows()[0].get_sub_field("words"), Some(&json!("bye")));

    // delete_row removes row 1; the row after it moves up.
    assert!(
        delete_row(db, &registry, post.id, "content", 1)
            .await
            .unwrap()
    );
    let rows = get_rows(db, &registry, post.id, "content", FieldOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows.rows()[0].get_sub_field("acf_fc_layout"),
        Some(&json!("note"))
    );
}

#[tokio::test]
async fn a_group_has_no_row_methods() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_group_rows")).unwrap();
    register_fields(&registry, "rs_group_rows");
    let post = create_auto_draft(db, "rs_group_rows", author)
        .await
        .unwrap();

    assert!(
        get_rows(db, &registry, post.id, "address", FieldOptions::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        add_row(db, &registry, post.id, "address", json!({"city": "x"}))
            .await
            .unwrap(),
        None
    );
    assert!(
        !delete_row(db, &registry, post.id, "address", 1)
            .await
            .unwrap()
    );
}
