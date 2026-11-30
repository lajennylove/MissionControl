//! Tests for ACF's clone field (MC-T09 gap 1): a seamless clone shows and stores the fields it
//! reuses as if they were in its group; a group clone stores them as one group under its own
//! name. A clone that reaches itself adds nothing. They run on the database in
//! `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup, validated};
use ignite_core::FieldKindDef;
use mission_control_core::content::get_post_meta;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin, Registry,
    ScreenContext, create_auto_draft, get_field, post_type_resource, update_field,
};
use mission_control_testing::database;
use serde_json::{Value, json};

fn on(slug: &str) -> Vec<Vec<LocationRule>> {
    vec![vec![LocationRule {
        param: LocationParam::PostType,
        operator: LocationOperator::Is,
        value: slug.into(),
    }]]
}

/// The group `group_address` (a city and a zip), and on `slug` a group `group_event` whose
/// clone field `field_place` reuses `group_address` with `display`.
fn register(registry: &Registry, slug: &str, display: Option<&str>) {
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new("field_city", "city", "City", FieldKindDef::Text),
                FieldDef::new("field_zip", "zip", "Zip", FieldKindDef::Text),
            ],
            ..FieldGroupDef::new("group_address", "Address")
        })
        .unwrap();
    let mut clone = FieldDef::new(
        "field_place",
        "place",
        "Place",
        FieldKindDef::Clone(Vec::new()),
    );
    clone.clone = vec!["group_address".to_owned()];
    if let Some(display) = display {
        clone.settings.insert("display".to_owned(), json!(display));
    }
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![clone],
            location: on(slug),
            ..FieldGroupDef::new("group_event", "Event")
        })
        .unwrap();
}

#[tokio::test]
async fn a_seamless_clone_shows_and_stores_the_fields_it_reuses_as_its_group_does() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_clone")).unwrap();
    register(&registry, "rs_clone", None);

    let screen = registry.groups_for(&ScreenContext::post("rs_clone"));
    let event = screen.iter().find(|g| g.key == "group_event").unwrap();
    let names: Vec<&str> = event.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["city", "zip"],
        "the cloned fields replace the clone"
    );

    let draft = create_auto_draft(db, "rs_clone", author).await.unwrap();
    let def = post_type("rs_clone");
    let resource = post_type_resource(&def, &registry);
    let input = validated(
        post_type_resource(&def, &registry),
        &[
            ("title", "Hall"),
            ("status", "draft"),
            ("date", ""),
            ("field_city", "Paris"),
            ("field_zip", "75001"),
        ],
    );
    resource.data.update(db, draft.id, input).await.unwrap();
    assert_eq!(
        get_post_meta(db, draft.id, "city").await.unwrap(),
        Some(json!("Paris"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "zip").await.unwrap(),
        Some(json!("75001"))
    );
    assert_eq!(get_post_meta(db, draft.id, "place").await.unwrap(), None);
}

#[tokio::test]
async fn a_group_clone_stores_its_fields_as_a_group_under_its_own_name() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_clone_group")).unwrap();
    register(&registry, "rs_clone_group", Some("group"));

    // The clone stays one field, a group of the reused fields, as ACF's `group` display is.
    let screen = registry.groups_for(&ScreenContext::post("rs_clone_group"));
    let event = screen.iter().find(|g| g.key == "group_event").unwrap();
    assert_eq!(event.fields.len(), 1, "the clone stays one field");
    let place = &event.fields[0];
    assert_eq!(place.name, "place");
    assert!(matches!(place.kind, FieldKindDef::Group(ref fields) if fields.len() == 2));

    // Stored as ACF's group: each sub-value under `place_{sub}` with its reference row, and no
    // value of its own under `place`.
    let draft = create_auto_draft(db, "rs_clone_group", author)
        .await
        .unwrap();
    assert!(
        update_field(
            db,
            &registry,
            draft.id,
            "place",
            json!({"city": "Paris", "zip": "75001"}),
        )
        .await
        .unwrap()
    );
    assert_eq!(
        get_post_meta(db, draft.id, "place_city").await.unwrap(),
        Some(json!("Paris"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "place_zip").await.unwrap(),
        Some(json!("75001"))
    );
    assert_eq!(get_post_meta(db, draft.id, "place").await.unwrap(), None);
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "place")
            .await
            .unwrap(),
        Some(json!({"city": "Paris", "zip": "75001"}))
    );
}

#[tokio::test]
async fn a_clone_that_reaches_itself_adds_nothing_and_does_not_hang() {
    let test = database().await;
    let db = test.db();
    setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_clone_loop")).unwrap();
    let mut clone = FieldDef::new(
        "field_again",
        "again",
        "Again",
        FieldKindDef::Clone(Vec::new()),
    );
    clone.clone = vec!["group_loop".to_owned()];
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new("field_title_of", "title_of", "Title", FieldKindDef::Text),
                clone,
            ],
            location: on("rs_clone_loop"),
            ..FieldGroupDef::new("group_loop", "Loop")
        })
        .unwrap();
    let screen = registry.groups_for(&ScreenContext::post("rs_clone_loop"));
    let group = screen.iter().find(|g| g.key == "group_loop").unwrap();
    let names: Vec<&str> = group.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["title_of"], "the self clone is dropped");
}
