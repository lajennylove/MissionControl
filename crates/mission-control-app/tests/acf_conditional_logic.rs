//! Conditional logic on the admin's post save (MC-T09, gap 8): as ACF, a field whose logic does not
//! hold is not saved, so its stored value stays as it was. The field group's fields come from the
//! code's definitions, with the logic in each field's settings as ACF stores it.

mod admin_support;

use admin_support::{get, new_post, post, run_with, sign_in, token, user};
use ignite_panel::ignite_core::FieldKindDef;
use mission_control::AppOptions;
use mission_control_core::content::get_post_meta;
use mission_control_core::types::{
    Definition, FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin,
};
use rocket::http::Status;
use serde_json::json;

fn options() -> AppOptions {
    let mut code = FieldDef::new("field_code", "code", "Code", FieldKindDef::Text);
    code.settings.insert(
        "conditional_logic".into(),
        json!([[{"field": "field_tier", "operator": "==", "value": "gold"}]]),
    );
    AppOptions {
        definitions: vec![Definition::from(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![
                FieldDef::new("field_tier", "tier", "Tier", FieldKindDef::Text),
                code,
            ],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: "post".into(),
            }]],
            ..FieldGroupDef::new("group_tier", "Tier")
        })],
        ..AppOptions::default()
    }
}

#[test]
fn a_field_whose_logic_does_not_hold_is_not_saved() {
    run_with(
        "acf_conditional_logic",
        options(),
        |client, db| async move {
            let (_, admin) = user(&db, "ada", "administrator").await;
            sign_in(&client, &admin).await;

            // Shown and saved when the tier is gold.
            let gold = new_post(
                &client,
                "post",
                &[
                    ("title", "Gold"),
                    ("field_tier", "gold"),
                    ("field_code", "X1"),
                ],
            )
            .await;
            assert_eq!(
                get_post_meta(&db, gold, "code").await.unwrap(),
                Some(json!("X1"))
            );

            // Hidden for a silver tier: the value sent is not saved.
            let silver = new_post(
                &client,
                "post",
                &[
                    ("title", "Silver"),
                    ("field_tier", "silver"),
                    ("field_code", "X2"),
                ],
            )
            .await;
            assert_eq!(get_post_meta(&db, silver, "code").await.unwrap(), None);

            // An update that hides the field keeps the value it had.
            let csrf = token(&client).await;
            let response = post(
                &client,
                &format!("/mc-admin/post/{gold}"),
                &[
                    ("_token", csrf.as_str()),
                    ("title", "Gold"),
                    ("status", "draft"),
                    ("field_tier", "silver"),
                    ("field_code", "CHANGED"),
                ],
            )
            .await;
            drop(response);
            assert_eq!(
                get_post_meta(&db, gold, "code").await.unwrap(),
                Some(json!("X1"))
            );
            let (status, _) = get(&client, &format!("/mc-admin/post/{gold}/edit")).await;
            assert_eq!(status, Status::Ok);
        },
    );
}
