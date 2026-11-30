//! ACF's JSON for field groups (MC-T09, gap 10): a group exports as ACF writes it in its JSON sync
//! (`acf-json/group_….json`) and its export, with the key, title, fields (each with its ACF type and
//! settings), location rules, position and order. An import reads that JSON, as ACF's sync does,
//! and gives the group back.

use ignite_core::FieldKindDef;
use mission_control_core::admin::managers::field_groups::{export_group_json, import_group_json};
use mission_control_core::types::{
    FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin,
};
use serde_json::{Value, json};

fn book_group() -> FieldGroupDef {
    FieldGroupDef {
        origin: Origin::Code,
        fields: vec![FieldDef::new(
            "field_publisher",
            "publisher",
            "Publisher",
            FieldKindDef::Text,
        )],
        location: vec![vec![LocationRule {
            param: LocationParam::PostType,
            operator: LocationOperator::Is,
            value: "book".into(),
        }]],
        ..FieldGroupDef::new("group_book", "Book details")
    }
}

#[test]
fn a_group_exports_as_acf_writes_its_json() {
    let json = export_group_json(&book_group());
    assert_eq!(json["key"], "group_book");
    assert_eq!(json["title"], "Book details");
    assert_eq!(
        json["location"],
        json!([[{"param": "post_type", "operator": "==", "value": "book"}]])
    );
    assert_eq!(json["fields"][0]["key"], "field_publisher");
    assert_eq!(json["fields"][0]["name"], "publisher");
    assert_eq!(json["fields"][0]["type"], "text");
    assert_eq!(json["position"], "normal");
    assert_eq!(json["active"], true);
}

#[test]
fn a_group_exported_and_imported_is_the_same_group() {
    let group = book_group();
    let back = import_group_json(&export_group_json(&group)).expect("the export reads back");
    assert_eq!(back.key, group.key);
    assert_eq!(back.title, group.title);
    assert_eq!(back.location, group.location);
    assert_eq!(back.fields.len(), 1);
    assert_eq!(back.fields[0].key, "field_publisher");
    assert_eq!(back.fields[0].kind, FieldKindDef::Text);
}

#[test]
fn an_import_reads_the_json_of_an_acf_export() {
    let acf: Value = serde_json::from_str(
        r#"{
            "key": "group_5f1a",
            "title": "Event",
            "fields": [
                {"key": "field_5f1b", "label": "Starts", "name": "starts", "type": "date_picker",
                 "return_format": "Y-m-d", "display_format": "d/m/Y", "required": 0}
            ],
            "location": [[{"param": "post_type", "operator": "==", "value": "post"}]],
            "menu_order": 0,
            "position": "side",
            "active": true,
            "description": ""
        }"#,
    )
    .unwrap();
    let group = import_group_json(&acf).expect("an ACF export imports");
    assert_eq!(group.key, "group_5f1a");
    assert_eq!(group.title, "Event");
    assert_eq!(group.fields[0].name, "starts");
    assert_eq!(group.fields[0].settings["return_format"], "Y-m-d");
    assert_eq!(group.position.as_str(), "side");
}

#[test]
fn an_import_refuses_json_that_is_not_a_group() {
    assert!(import_group_json(&json!({"title": "No key"})).is_err());
}
