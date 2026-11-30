//! `mc_acf_update_value` on the user, term and options save paths (MC-T09, gap 2): as ACF's
//! `acf/update_value` runs on every field value it saves, the filter changes a user's, a term's
//! and the options page's value before it is stored, as it does for a post. They run on the
//! database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use std::borrow::Cow;
use std::sync::Arc;

use common::setup;
use ignite_core::{FieldKindDef, Row};
use mission_control_core::admin::location_fields::{self, LocationField};
use mission_control_core::content::{
    NewTerm, Taxonomy, Term, get_option, get_term_meta, get_user_meta,
};
use mission_control_core::hooks::names::MC_ACF_UPDATE_VALUE;
use mission_control_core::hooks::payloads::FieldFilterArgs;
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::types::{FieldDef, FieldLocation};
use mission_control_testing::database;
use serde_json::{Value, json};

/// A hooks set whose update filter uppercases the value of the field keyed `field_motto`.
fn uppercase_motto() -> Arc<Hooks> {
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
        Owner::Core,
        MC_ACF_UPDATE_VALUE,
        |value, args| async move {
            if args.key == "field_motto" {
                json!(value.as_str().unwrap_or_default().to_uppercase())
            } else {
                value
            }
        },
        10,
    );
    hooks
}

fn motto() -> Vec<LocationField> {
    vec![LocationField {
        group: "group_motto".into(),
        field: "field_motto".into(),
        def: FieldDef::new("field_motto", "motto", "Motto", FieldKindDef::Text),
    }]
}

fn input(value: &str) -> Row {
    serde_json::from_value(json!({ "field_motto": value })).unwrap()
}

#[tokio::test]
async fn the_update_filter_changes_a_user_value_before_it_is_saved() {
    let test = database().await;
    let db = test.db();
    let user = setup(db).await;
    let hooks = uppercase_motto();

    location_fields::save_values(
        db,
        Some(&hooks),
        &FieldLocation::User(user),
        &motto(),
        &input("go"),
    )
    .await
    .unwrap();

    assert_eq!(
        get_user_meta(db, user, "motto").await.unwrap(),
        Some(json!("GO"))
    );
}

#[tokio::test]
async fn the_update_filter_changes_a_term_value_before_it_is_saved() {
    let test = database().await;
    let db = test.db();
    setup(db).await;
    let hooks = uppercase_motto();
    let genre = Taxonomy {
        name: Cow::Borrowed("genre"),
        hierarchical: false,
        object_types: Cow::Borrowed(&[]),
    };
    let term = Term::create(db, &genre, NewTerm::new("Mysteries"))
        .await
        .unwrap();

    location_fields::save_values(
        db,
        Some(&hooks),
        &FieldLocation::Term(term.term_id),
        &motto(),
        &input("go"),
    )
    .await
    .unwrap();

    assert_eq!(
        get_term_meta(db, term.term_id, "motto").await.unwrap(),
        Some(json!("GO"))
    );
}

#[tokio::test]
async fn the_update_filter_changes_an_options_value_before_it_is_saved() {
    let test = database().await;
    let db = test.db();
    setup(db).await;
    let hooks = uppercase_motto();

    location_fields::save_values(
        db,
        Some(&hooks),
        &FieldLocation::Option,
        &motto(),
        &input("go"),
    )
    .await
    .unwrap();

    assert_eq!(
        get_option(db, "options_motto").await.unwrap(),
        Some(json!("GO"))
    );
}

#[tokio::test]
async fn without_hooks_the_value_is_saved_as_given() {
    let test = database().await;
    let db = test.db();
    let user = setup(db).await;

    location_fields::save_values(db, None, &FieldLocation::User(user), &motto(), &input("go"))
        .await
        .unwrap();

    assert_eq!(
        get_user_meta(db, user, "motto").await.unwrap(),
        Some(json!("go"))
    );
}
