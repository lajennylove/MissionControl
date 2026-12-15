//! Tests for reading field values as ACF's `get_field` reads them (MC-T09): the field found through
//! its reference row first, the formats ACF applies by default (`return_format`, `new_lines`), the
//! `format` and `escape` options, and ACF's refusal of `escape` without `format`. They run on the
//! database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::content::set_post_meta;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldOptions, LocationOperator, LocationParam, LocationRule, Origin,
    Registry, create_auto_draft, get_field, get_field_with,
};
use mission_control_testing::database;
use orbit_orm::Database;
use serde_json::{Value, json};

/// The choices of the select fields.
fn choices() -> Vec<(String, String)> {
    vec![
        ("hardcover".to_owned(), "Hardcover".to_owned()),
        ("paperback".to_owned(), "Paperback".to_owned()),
    ]
}

/// A field with `return_format` set to `format`, when given.
fn with_format(mut field: FieldDef, format: &str) -> FieldDef {
    field
        .settings
        .insert("return_format".to_owned(), json!(format));
    field
}

/// A group on `slug` with one field of each formatted kind.
fn register_fields(registry: &Registry, slug: &str) {
    let fields = vec![
        FieldDef::new(
            "field_format",
            "format",
            "Format",
            FieldKindDef::Select(choices()),
        ),
        with_format(
            FieldDef::new(
                "field_shelf",
                "shelf",
                "Shelf",
                FieldKindDef::Select(choices()),
            ),
            "label",
        ),
        with_format(
            FieldDef::new(
                "field_pack",
                "pack",
                "Pack",
                FieldKindDef::Select(choices()),
            ),
            "array",
        ),
        FieldDef::new(
            "field_published",
            "published",
            "Published",
            FieldKindDef::Date,
        ),
        with_format(
            FieldDef::new("field_opens", "opens", "Opens", FieldKindDef::Date),
            "Y-m-d",
        ),
        FieldDef::new(
            "field_in_stock",
            "in_stock",
            "In stock",
            FieldKindDef::Checkbox,
        ),
        FieldDef::new(
            "field_features",
            "features",
            "Features",
            FieldKindDef::CheckboxList(choices()),
        ),
        with_format(
            FieldDef::new(
                "field_feature_names",
                "feature_names",
                "Feature names",
                FieldKindDef::CheckboxList(choices()),
            ),
            "label",
        ),
        {
            let mut notes = FieldDef::new("field_notes", "notes", "Notes", FieldKindDef::Textarea);
            notes.settings.insert("new_lines".to_owned(), json!("br"));
            notes
        },
    ];
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields,
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_reads", "Reads")
        })
        .unwrap();
}

/// Stores the raw values the fields hold, as a save writes them.
async fn store_raw(db: &Database, id: i64) {
    for (name, value) in [
        ("format", json!("hardcover")),
        ("shelf", json!("paperback")),
        ("pack", json!("hardcover")),
        ("published", json!("20261115")),
        ("opens", json!("20261115")),
        ("in_stock", json!(true)),
        ("features", json!(["hardcover", "paperback"])),
        ("feature_names", json!(["paperback"])),
        ("notes", json!("first\nsecond")),
    ] {
        set_post_meta(db, id, name, &value).await.unwrap();
    }
}

#[tokio::test]
async fn the_formats_are_the_ones_acf_applies_by_default() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_read")).unwrap();
    register_fields(&registry, "rs_read");
    let draft = create_auto_draft(db, "rs_read", author).await.unwrap();
    store_raw(db, draft.id).await;

    // A select returns its value unless `return_format` says otherwise.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "format")
            .await
            .unwrap()
            .as_deref(),
        Some("hardcover")
    );
    // `label` gives the choice's label; `array` gives both.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "shelf")
            .await
            .unwrap()
            .as_deref(),
        Some("Paperback")
    );
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "pack")
            .await
            .unwrap(),
        Some(json!({"value": "hardcover", "label": "Hardcover"}))
    );
    // A date picker returns `d/m/Y` by default; its own `return_format` changes it.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "published")
            .await
            .unwrap()
            .as_deref(),
        Some("15/11/2026")
    );
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "opens")
            .await
            .unwrap()
            .as_deref(),
        Some("2026-11-15")
    );
    // A checkbox list returns its values by default, and its labels with `label`.
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "features")
            .await
            .unwrap(),
        Some(json!(["hardcover", "paperback"]))
    );
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "feature_names")
            .await
            .unwrap(),
        Some(json!(["Paperback"]))
    );
    // A textarea with `new_lines` `br` gets WordPress's `nl2br`.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "notes")
            .await
            .unwrap()
            .as_deref(),
        Some("first<br />\nsecond")
    );
}

#[tokio::test]
async fn format_off_returns_the_value_as_stored() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_read")).unwrap();
    register_fields(&registry, "rs_read");
    let draft = create_auto_draft(db, "rs_read", author).await.unwrap();
    store_raw(db, draft.id).await;

    let raw = FieldOptions {
        format: false,
        escape: false,
    };
    assert_eq!(
        get_field_with(db, &registry, draft.id, "published", raw)
            .await
            .unwrap(),
        Some(json!("20261115")),
        "ACF's stored Ymd"
    );
    assert_eq!(
        get_field_with(db, &registry, draft.id, "pack", raw)
            .await
            .unwrap(),
        Some(json!("hardcover"))
    );
    assert_eq!(
        get_field_with(db, &registry, draft.id, "notes", raw)
            .await
            .unwrap(),
        Some(json!("first\nsecond")),
        "no new_lines formatting without format"
    );
}

#[tokio::test]
async fn escape_without_format_gives_nothing_as_acf_does() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_read")).unwrap();
    register_fields(&registry, "rs_read");
    let draft = create_auto_draft(db, "rs_read", author).await.unwrap();
    store_raw(db, draft.id).await;

    // ACF's `get_field` returns `false` (here `None`) when `escape_html` is asked without
    // `format_value`, and it also notes the mistake.
    let refused = FieldOptions {
        format: false,
        escape: true,
    };
    assert_eq!(
        get_field_with(db, &registry, draft.id, "notes", refused)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn the_reference_row_names_the_field_when_two_groups_share_a_name() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_read")).unwrap();
    for (key, title, order, default) in [
        ("field_first_venue", "First", 0, "First default"),
        ("field_second_venue", "Second", 1, "Second default"),
    ] {
        let mut venue = FieldDef::new(key, "venue", "Venue", FieldKindDef::Text);
        venue.default_value = json!(default);
        registry
            .register(FieldGroupDef {
                origin: Origin::Code,
                fields: vec![venue],
                menu_order: order,
                location: vec![vec![LocationRule {
                    param: LocationParam::PostType,
                    operator: LocationOperator::Is,
                    value: "rs_read".into(),
                }]],
                ..FieldGroupDef::new(&format!("group_{title}"), title)
            })
            .unwrap();
    }
    let draft = create_auto_draft(db, "rs_read", author).await.unwrap();

    // Without a reference the name finds the first group's field, as ACF's name search does.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "venue")
            .await
            .unwrap()
            .as_deref(),
        Some("First default")
    );
    // The reference row names the second group's field, and its default is used.
    set_post_meta(db, draft.id, "_venue", &json!("field_second_venue"))
        .await
        .unwrap();
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "venue")
            .await
            .unwrap()
            .as_deref(),
        Some("Second default")
    );
}
