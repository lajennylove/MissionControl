//! Tests for a repeater's storage as ACF writes it (MC-T09, decision Q1): the row count under the
//! field's name, one value row per sub-field of each row (`name_{i}_{sub}`, 0-based), and the
//! reference row `_name_{i}_{sub}` holding the sub-field's key. They run on the database in
//! `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup, validated};
use ignite_core::FieldKindDef;
use mission_control_core::content::{get_post_meta, set_post_meta};
use mission_control_core::types::{
    FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin, Registry,
    create_auto_draft, get_field, post_type_resource,
};
use mission_control_testing::database;
use orbit_orm::Database;
use serde_json::{Value, json};

/// A field group on `slug` with one repeater, `chapters`, of a text and a number sub-field.
fn register_chapters(registry: &Registry, slug: &str) {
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
            fields: vec![chapters],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_chapters", "Chapters")
        })
        .unwrap();
}

/// Saves `rows` (a JSON text, as the form sends a repeater) to the post `id`.
async fn save_chapters(db: &Database, registry: &Registry, slug: &str, id: i64, rows: &str) {
    let def = post_type(slug);
    let resource = post_type_resource(&def, registry);
    let input = validated(
        post_type_resource(&def, registry),
        &[
            ("title", "Hall"),
            ("status", "draft"),
            ("date", ""),
            ("field_chapters", rows),
        ],
    );
    resource.data.update(db, id, input).await.unwrap();
}

const TWO_ROWS: &str = r#"[{"title":"One","pages":10},{"title":"Two","pages":12}]"#;

#[tokio::test]
async fn a_repeater_is_stored_as_acf_stores_it() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_book")).unwrap();
    register_chapters(&registry, "rs_book");
    let draft = create_auto_draft(db, "rs_book", author).await.unwrap();

    save_chapters(db, &registry, "rs_book", draft.id, TWO_ROWS).await;

    // The row count under the field's name, then one value row per sub-field of each row.
    assert_eq!(
        get_post_meta(db, draft.id, "chapters").await.unwrap(),
        Some(json!(2))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_title")
            .await
            .unwrap(),
        Some(json!("One"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_1_pages")
            .await
            .unwrap(),
        Some(json!(12))
    );
    // The reference rows: the field's key on the name, and the sub-field's key on each value.
    assert_eq!(
        get_post_meta(db, draft.id, "_chapters").await.unwrap(),
        Some(json!("field_chapters"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "_chapters_1_pages")
            .await
            .unwrap(),
        Some(json!("field_chapter_pages"))
    );
}

#[tokio::test]
async fn get_field_returns_the_rows_in_the_form_s_shape() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_book")).unwrap();
    register_chapters(&registry, "rs_book");
    let draft = create_auto_draft(db, "rs_book", author).await.unwrap();
    save_chapters(db, &registry, "rs_book", draft.id, TWO_ROWS).await;

    let rows = get_field::<Value>(db, &registry, draft.id, "chapters")
        .await
        .unwrap();
    assert_eq!(
        rows,
        Some(json!([
            {"title": "One", "pages": 10},
            {"title": "Two", "pages": 12}
        ]))
    );
}

#[tokio::test]
async fn a_smaller_repeater_removes_the_rows_it_no_longer_has() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_book")).unwrap();
    register_chapters(&registry, "rs_book");
    let draft = create_auto_draft(db, "rs_book", author).await.unwrap();
    save_chapters(db, &registry, "rs_book", draft.id, TWO_ROWS).await;

    save_chapters(
        db,
        &registry,
        "rs_book",
        draft.id,
        r#"[{"title":"Only","pages":3}]"#,
    )
    .await;

    assert_eq!(
        get_post_meta(db, draft.id, "chapters").await.unwrap(),
        Some(json!(1))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_1_title")
            .await
            .unwrap(),
        None,
        "row 1 is gone"
    );
    assert_eq!(
        get_post_meta(db, draft.id, "_chapters_1_pages")
            .await
            .unwrap(),
        None,
        "and its reference rows"
    );
}

#[tokio::test]
async fn a_repeater_saved_as_one_json_row_is_read_and_converted_on_the_next_save() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_book")).unwrap();
    register_chapters(&registry, "rs_book");
    let draft = create_auto_draft(db, "rs_book", author).await.unwrap();
    // The layout before this change: the whole list in the name's row.
    set_post_meta(
        db,
        draft.id,
        "chapters",
        &json!([{"title": "Old", "pages": 3}]),
    )
    .await
    .unwrap();

    let legacy = get_field::<Value>(db, &registry, draft.id, "chapters")
        .await
        .unwrap();
    assert_eq!(legacy, Some(json!([{"title": "Old", "pages": 3}])));

    save_chapters(
        db,
        &registry,
        "rs_book",
        draft.id,
        r#"[{"title":"Old","pages":3}]"#,
    )
    .await;
    assert_eq!(
        get_post_meta(db, draft.id, "chapters").await.unwrap(),
        Some(json!(1)),
        "the list is now a row count"
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_title")
            .await
            .unwrap(),
        Some(json!("Old"))
    );
}

#[tokio::test]
async fn an_empty_repeater_stores_no_rows() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_book")).unwrap();
    register_chapters(&registry, "rs_book");
    let draft = create_auto_draft(db, "rs_book", author).await.unwrap();
    save_chapters(db, &registry, "rs_book", draft.id, TWO_ROWS).await;

    save_chapters(db, &registry, "rs_book", draft.id, "[]").await;

    assert_eq!(
        get_post_meta(db, draft.id, "chapters").await.unwrap(),
        Some(json!(0))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_title")
            .await
            .unwrap(),
        None
    );
}

/// A group on `slug` with a repeater `chapters`, each row with a `title` and a repeater `notes`
/// of `text` rows: ACF names the inner rows by concatenating the names (`chapters_0_notes_1_text`).
fn register_nested(registry: &Registry, slug: &str) {
    let notes = FieldDef::new(
        "field_notes",
        "notes",
        "Notes",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![FieldDef::new(
        "field_note_text",
        "text",
        "Text",
        FieldKindDef::Text,
    )]);
    let chapters = FieldDef::new(
        "field_chapters",
        "chapters",
        "Chapters",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![
        FieldDef::new("field_chapter_title", "title", "Title", FieldKindDef::Text),
        notes,
    ]);
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![chapters],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_nested", "Nested")
        })
        .unwrap();
}

#[tokio::test]
async fn a_repeater_inside_a_repeater_is_named_as_acf_names_it() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_nested")).unwrap();
    register_nested(&registry, "rs_nested");
    let draft = create_auto_draft(db, "rs_nested", author).await.unwrap();

    save_nested(
        db,
        &registry,
        "rs_nested",
        draft.id,
        r#"[{"title":"One","notes":[{"text":"a"},{"text":"b"}]}]"#,
    )
    .await;

    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_notes")
            .await
            .unwrap(),
        Some(json!(2))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_notes_1_text")
            .await
            .unwrap(),
        Some(json!("b"))
    );
    assert_eq!(
        get_post_meta(db, draft.id, "_chapters_0_notes_1_text")
            .await
            .unwrap(),
        Some(json!("field_note_text"))
    );
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "chapters")
            .await
            .unwrap(),
        Some(json!([{"title": "One", "notes": [{"text": "a"}, {"text": "b"}]}]))
    );

    // Fewer inner rows remove the inner rows they no longer have.
    save_nested(
        db,
        &registry,
        "rs_nested",
        draft.id,
        r#"[{"title":"One","notes":[{"text":"a"}]}]"#,
    )
    .await;
    assert_eq!(
        get_post_meta(db, draft.id, "chapters_0_notes_1_text")
            .await
            .unwrap(),
        None
    );
}

/// Saves `rows` of the nested group to post `id`, as the form sends them.
async fn save_nested(db: &Database, registry: &Registry, slug: &str, id: i64, rows: &str) {
    let def = post_type(slug);
    let resource = post_type_resource(&def, registry);
    let input = validated(
        post_type_resource(&def, registry),
        &[
            ("title", "Nested"),
            ("status", "draft"),
            ("date", ""),
            ("field_chapters", rows),
        ],
    );
    resource.data.update(db, id, input).await.unwrap();
}
