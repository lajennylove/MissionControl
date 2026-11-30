//! Tests for ACF's layout-only field types (MC-T09 gap 1): a tab, an accordion, a message and a
//! separator take a place in the group but store nothing, and are not fields of the post screen.
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup, validated};
use ignite_core::FieldKindDef;
use mission_control_core::content::get_post_meta;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin, Registry,
    create_auto_draft, post_type_resource,
};
use mission_control_testing::database;
use serde_json::json;

/// A group on `slug`: a tab named `details_tab` (layout only), then a text `subtitle`.
fn register(registry: &Registry, slug: &str) {
    let mut tab = FieldDef::new(
        "field_details_tab",
        "details_tab",
        "Details",
        FieldKindDef::Text,
    );
    tab.settings.insert("acf_type".to_owned(), json!("tab"));
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                tab,
                FieldDef::new("field_subtitle", "subtitle", "Subtitle", FieldKindDef::Text),
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_layout", "Layout")
        })
        .unwrap();
}

#[tokio::test]
async fn a_layout_field_stores_nothing_and_is_not_a_field_of_the_post_screen() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_layout")).unwrap();
    register(&registry, "rs_layout");
    let draft = create_auto_draft(db, "rs_layout", author).await.unwrap();
    let def = post_type("rs_layout");
    let resource = post_type_resource(&def, &registry);
    assert!(
        resource
            .fields
            .iter()
            .all(|f| f.name != "field_details_tab"),
        "a layout field is not a field the screen edits"
    );
    let input = validated(
        post_type_resource(&def, &registry),
        &[
            ("title", "Hall"),
            ("status", "draft"),
            ("date", ""),
            ("field_details_tab", "left over"),
            ("field_subtitle", "Sub"),
        ],
    );
    resource.data.update(db, draft.id, input).await.unwrap();

    assert_eq!(
        get_post_meta(db, draft.id, "subtitle").await.unwrap(),
        Some(json!("Sub"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "details_tab").await.unwrap(),
        None
    );
    assert_eq!(
        get_post_meta(db, draft.id, "_details_tab").await.unwrap(),
        None
    );
}
