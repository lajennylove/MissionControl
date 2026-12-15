//! Tests for the field value hooks (MC-T09, gap 5): ACF's `acf/load_value`, `acf/format_value` and
//! `acf/update_value` filters, as Mission Control's `mc_` filters named by the rule in
//! `hooks::names` (`mc_acf_load_value`, `mc_acf_format_value`, `mc_acf_update_value`). Each gets the
//! value and the field's name, key and location. They run on the database in `MC_TEST_DATABASE_URL`,
//! or on a fresh SQLite file when it is unset.

mod common;

use std::sync::Arc;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::content::{get_post_meta, set_post_meta};
use mission_control_core::hooks::names::{
    MC_ACF_FORMAT_VALUE, MC_ACF_LOAD_VALUE, MC_ACF_UPDATE_VALUE,
};
use mission_control_core::hooks::payloads::FieldFilterArgs;
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::types::{
    FieldDef, FieldGroupDef, FieldOptions, LocationOperator, LocationParam, LocationRule, Origin,
    Registry, create_auto_draft, get_field, get_field_with, update_field,
};
use mission_control_testing::database;
use serde_json::{Value, json};

/// A group on `slug` with a text field `motto` and a text field `title`.
fn register_fields(registry: &Registry, slug: &str) {
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new("field_motto", "motto", "Motto", FieldKindDef::Text),
                FieldDef::new("field_title", "title", "Title", FieldKindDef::Text),
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_hooks", "Hooks")
        })
        .unwrap();
}

#[tokio::test]
async fn the_load_filter_changes_the_stored_value_before_it_is_read() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_LOAD_VALUE,
        |value, args| async move {
            if args.name == "motto" {
                json!(format!("{} (loaded)", value.as_str().unwrap_or_default()))
            } else {
                value
            }
        },
        10,
    );
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_hook")).unwrap();
    register_fields(&registry, "rs_hook");
    let draft = create_auto_draft(db, "rs_hook", author).await.unwrap();
    set_post_meta(db, draft.id, "motto", &json!("Go"))
        .await
        .unwrap();
    set_post_meta(db, draft.id, "title", &json!("Plain"))
        .await
        .unwrap();

    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "motto")
            .await
            .unwrap(),
        Some("Go (loaded)".to_owned())
    );
    // A field the filter leaves alone reads as stored.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "title")
            .await
            .unwrap(),
        Some("Plain".to_owned())
    );
    // The filter runs with format off too: it is a load, not a format.
    assert_eq!(
        get_field_with(
            db,
            &registry,
            draft.id,
            "motto",
            FieldOptions {
                format: false,
                escape: false
            }
        )
        .await
        .unwrap(),
        Some(json!("Go (loaded)"))
    );
}

#[tokio::test]
async fn the_format_filter_changes_the_formatted_value() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_FORMAT_VALUE,
        |value, args| async move {
            if args.key == "field_motto" {
                json!(value.as_str().unwrap_or_default().to_uppercase())
            } else {
                value
            }
        },
        10,
    );
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_hook")).unwrap();
    register_fields(&registry, "rs_hook");
    let draft = create_auto_draft(db, "rs_hook", author).await.unwrap();
    set_post_meta(db, draft.id, "motto", &json!("go"))
        .await
        .unwrap();

    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "motto")
            .await
            .unwrap(),
        Some("GO".to_owned())
    );
    // Not formatted: the filter does not run, and the stored value comes back.
    assert_eq!(
        get_field_with(
            db,
            &registry,
            draft.id,
            "motto",
            FieldOptions {
                format: false,
                escape: false
            }
        )
        .await
        .unwrap(),
        Some(json!("go"))
    );
}

#[tokio::test]
async fn the_update_filter_changes_the_value_before_it_is_saved() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_UPDATE_VALUE,
        |value, args| async move {
            if args.name == "title" {
                json!(value.as_str().unwrap_or_default().trim())
            } else {
                value
            }
        },
        10,
    );
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_hook")).unwrap();
    register_fields(&registry, "rs_hook");
    let draft = create_auto_draft(db, "rs_hook", author).await.unwrap();

    update_field(db, &registry, draft.id, "title", json!("  Padded  "))
        .await
        .unwrap();
    assert_eq!(
        get_post_meta(db, draft.id, "title").await.unwrap(),
        Some(json!("Padded"))
    );
}

#[tokio::test]
async fn the_filter_arguments_name_the_field_and_its_location() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let seen = Arc::new(std::sync::Mutex::new(None::<(String, String, String)>));
    let hooks = Arc::new(Hooks::new());
    let sink = Arc::clone(&seen);
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_LOAD_VALUE,
        move |value, args| {
            let sink = Arc::clone(&sink);
            async move {
                if args.name == "motto" {
                    *sink.lock().unwrap() =
                        Some((args.name.clone(), args.key.clone(), args.location.clone()));
                }
                value
            }
        },
        10,
    );
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_hook")).unwrap();
    register_fields(&registry, "rs_hook");
    let draft = create_auto_draft(db, "rs_hook", author).await.unwrap();
    set_post_meta(db, draft.id, "motto", &json!("Go"))
        .await
        .unwrap();
    get_field::<String>(db, &registry, draft.id, "motto")
        .await
        .unwrap();

    let (name, key, location) = seen.lock().unwrap().clone().expect("the load filter ran");
    assert_eq!(name, "motto");
    assert_eq!(key, "field_motto");
    assert_eq!(location, draft.id.to_string());
}

/// Gap 3: `mc_acf_update_value` runs for each sub-field value of a row that `add_row` and
/// `update_row` write (ACF's `acf/update_value` runs for each sub-field's value there), with the
/// sub-field's name, key and the post's location.
#[tokio::test]
async fn the_update_filter_runs_for_each_sub_value_of_add_row_and_update_row() {
    use mission_control_core::types::{add_row, get_rows, update_row};

    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_UPDATE_VALUE,
        |value, args| async move {
            if args.name == "tag" {
                json!(value.as_str().unwrap_or_default().to_uppercase())
            } else {
                value
            }
        },
        10,
    );
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_rows")).unwrap();
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new(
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
                )]),
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: "rs_rows".into(),
            }]],
            ..FieldGroupDef::new("group_rows", "Rows")
        })
        .unwrap();
    let post = create_auto_draft(db, "rs_rows", author).await.unwrap();

    add_row(db, &registry, post.id, "tags", json!({"tag": "go"}))
        .await
        .unwrap();
    assert!(
        update_row(db, &registry, post.id, "tags", 1, json!({"tag": "stop"}))
            .await
            .unwrap()
    );

    let rows = get_rows(db, &registry, post.id, "tags", FieldOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.rows()[0].get_sub_field("tag"), Some(&json!("STOP")));
}
