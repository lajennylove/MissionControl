//! Options pages (MC-T09, gap 2): as ACF's `acf_add_options_page`, a page is defined in code, not
//! in the admin. It is registered with its slug and title, is listed by the registry, and the
//! admin cannot store one. Its field groups are the groups whose location is the page.

use mission_control_core::types::{
    Definition, OptionsPageDef, Origin, Registry, RegistryError, ScreenContext,
};

#[test]
fn an_options_page_defined_in_code_is_listed_by_the_registry() {
    let registry = Registry::default();
    registry
        .register(OptionsPageDef {
            origin: Origin::Code,
            ..OptionsPageDef::new("site-settings", "Site Settings")
        })
        .unwrap();

    let pages = registry.options_pages();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].slug, "site-settings");
    assert_eq!(pages[0].title, "Site Settings");
    assert_eq!(pages[0].capability, "manage_options");
    assert!(registry.options_page("site-settings").is_some());
    assert!(registry.options_page("missing").is_none());
}

#[test]
fn an_options_page_cannot_be_made_in_the_admin() {
    let registry = Registry::default();
    let refused = registry.register(OptionsPageDef::new("site-settings", "Site Settings"));
    assert!(
        matches!(refused, Err(RegistryError::AdminOrigin { .. })),
        "{refused:?}"
    );
    assert!(registry.options_pages().is_empty());
}

#[test]
fn a_group_located_on_the_page_matches_the_page_screen() {
    use mission_control_core::types::{
        FieldGroupDef, LocationOperator, LocationParam, LocationRule,
    };
    let registry = Registry::default();
    registry
        .register(OptionsPageDef {
            origin: Origin::Code,
            ..OptionsPageDef::new("site-settings", "Site Settings")
        })
        .unwrap();
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            location: vec![vec![LocationRule {
                param: LocationParam::OptionsPage,
                operator: LocationOperator::Is,
                value: "site-settings".into(),
            }]],
            ..FieldGroupDef::new("group_site", "Site")
        })
        .unwrap();
    let groups = registry.groups_for(&ScreenContext::options_page("site-settings"));
    assert_eq!(groups.len(), 1);
    assert!(
        registry
            .groups_for(&ScreenContext::options_page("other"))
            .is_empty()
    );
    let _ = Definition::from(OptionsPageDef::new("x", "X"));
}
