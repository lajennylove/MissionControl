//! MC-T49: the abilities a plugin owns are its own capabilities only. A capability another
//! definition or the core uses (the default `post` ones, `edit_posts`) is never the plugin's, so
//! removing a plugin's abilities from the Roles screen never takes one from another screen.

use mission_control_core::admin::plugin_abilities::{plugin_abilities, post_type_permissions};
use mission_control_core::types::{CapabilityType, Origin, PostTypeDef};

fn post_type(slug: &str, origin: Origin, capability_type: &str) -> PostTypeDef {
    let mut def = PostTypeDef::new(slug, slug, slug);
    def.origin = origin;
    def.capability_type = CapabilityType::new(capability_type);
    def
}

#[test]
fn a_type_on_the_default_post_capabilities_owns_none_of_them() {
    let typed = post_type("lcbook", Origin::Plugin("typer".into()), "post");
    assert!(plugin_abilities(&[typed], &[], "typer").is_empty());
}

#[test]
fn a_type_with_its_own_capability_type_owns_its_permissions() {
    let typed = post_type("lcbook", Origin::Plugin("typer".into()), "lcbook");
    let owned = plugin_abilities(std::slice::from_ref(&typed), &[], "typer");
    for name in ["edit_lcbooks", "publish_lcbooks", "read_private_lcbooks"] {
        assert!(owned.contains(&name.to_owned()), "{name} in {owned:?}");
    }
    // `read` is the core's capability, shared with every type: all the others are the plugin's.
    assert!(!owned.iter().any(|name| name == "read"));
    assert_eq!(owned.len(), post_type_permissions(&typed.caps()).len() - 1);
    assert!(!owned.iter().any(|name| name == "edit_posts"));
    // Another plugin owns none of them.
    assert!(plugin_abilities(&[typed], &[], "other").is_empty());
}

#[test]
fn a_name_another_definition_uses_is_not_the_plugins() {
    let typed = post_type("lcbook", Origin::Plugin("typer".into()), "lcbook");
    let admins = post_type("notebook", Origin::Admin, "lcbook");
    assert!(plugin_abilities(&[typed, admins], &[], "typer").is_empty());
}
