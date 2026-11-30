//! `mc_acf_update_value` on the admin's post save (MC-T09, gap 3): as ACF's `acf/update_value`
//! runs on each field the post screens save, the filter changes the value before it is stored.

mod admin_support;

use std::sync::Arc;

use admin_support::{new_post, run_with, sign_in, user};
use ignite_panel::ignite_core::FieldKindDef;
use mission_control::AppOptions;
use mission_control_core::content::get_post_meta;
use mission_control_core::hooks::names::MC_ACF_UPDATE_VALUE;
use mission_control_core::hooks::payloads::FieldFilterArgs;
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::types::{
    Definition, FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin,
};
use serde_json::{Value, json};

fn options() -> AppOptions {
    AppOptions {
        definitions: vec![Definition::from(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![FieldDef::new(
                "field_subtitle",
                "subtitle",
                "Subtitle",
                FieldKindDef::Text,
            )],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: "post".into(),
            }]],
            ..FieldGroupDef::new("group_subtitle", "Subtitle")
        })],
        ..AppOptions::default()
    }
}

#[test]
fn the_admin_post_save_runs_the_update_filter_on_each_field() {
    run_with("acf_update_value", options(), |client, db| async move {
        let hooks = client
            .rocket()
            .state::<Arc<Hooks>>()
            .expect("the hooks are managed")
            .clone();
        hooks.mc_add_filter_as::<Value, FieldFilterArgs, _, _>(
            Owner::Core,
            MC_ACF_UPDATE_VALUE,
            |value, args| async move {
                if args.name == "subtitle" {
                    json!(value.as_str().unwrap_or_default().to_uppercase())
                } else {
                    value
                }
            },
            10,
        );

        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let id = new_post(
            &client,
            "post",
            &[("title", "Hello"), ("field_subtitle", "shout")],
        )
        .await;
        assert_eq!(
            get_post_meta(&db, id, "subtitle").await.unwrap(),
            Some(json!("SHOUT"))
        );
    });
}
