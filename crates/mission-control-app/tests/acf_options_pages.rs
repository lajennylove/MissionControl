//! Options pages on the admin (MC-T09, gap 2): a page defined in code gets its own screen at
//! `/mc-admin/<slug>`, showing the fields of the groups whose location is the page. A save stores
//! each value as ACF's `update_field( $name, $value, 'option' )` does: an option named
//! `options_{name}`.

mod admin_support;

use admin_support::{get, post, run_with, sign_in, token, user};
use ignite_panel::ignite_core::FieldKindDef;
use mission_control::AppOptions;
use mission_control_core::content::get_option;
use mission_control_core::types::{
    Definition, FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule,
    OptionsPageDef, Origin,
};
use rocket::http::Status;
use serde_json::json;

fn options(key: &str) -> AppOptions {
    AppOptions {
        definitions: vec![
            Definition::from(OptionsPageDef {
                origin: Origin::Code,
                ..OptionsPageDef::new("site-settings", "Site Settings")
            }),
            Definition::from(FieldGroupDef {
                origin: Origin::Code,
                fields: vec![FieldDef::new(key, "phone", "Phone", FieldKindDef::Text)],
                location: vec![vec![LocationRule {
                    param: LocationParam::OptionsPage,
                    operator: LocationOperator::Is,
                    value: "site-settings".into(),
                }]],
                ..FieldGroupDef::new("group_site", "Site")
            }),
        ],
        ..AppOptions::default()
    }
}

#[test]
fn an_options_page_shows_and_saves_its_fields_as_options() {
    run_with(
        "acf_options_pages",
        options("field_phone"),
        |client, db| async move {
            let (_, admin) = user(&db, "ada", "administrator").await;
            sign_in(&client, &admin).await;

            let (status, html) = get(&client, "/mc-admin/site-settings").await;
            assert_eq!(status, Status::Ok, "{html}");
            assert!(html.contains("Site Settings"), "{html}");

            // The page's form is its one record's edit screen, with the group's field.
            let (status, html) = get(&client, "/mc-admin/site-settings/1/edit").await;
            assert_eq!(status, Status::Ok, "{html}");
            assert!(html.contains("Phone"), "{html}");

            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/site-settings/1",
                &[("_token", csrf.as_str()), ("field_phone", "555-0100")],
            )
            .await;
            assert_eq!(response.status(), Status::SeeOther);
            drop(response);

            assert_eq!(
                get_option(&db, "options_phone").await.unwrap(),
                Some(json!("555-0100"))
            );
        },
    );
}
