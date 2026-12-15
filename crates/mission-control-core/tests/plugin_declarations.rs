//! MC-T49: a plugin's manifest declares the capabilities its post types and taxonomies add to the
//! Roles screen (`capabilities`), and the grants it makes on activation, by role (`[grants]`). A
//! grant names only declared capabilities.

use mission_control_core::plugins::Manifest;

fn parse(extra: &str) -> Result<Manifest, mission_control_core::plugins::ManifestError> {
    Manifest::parse(&format!(
        "slug = \"typer\"\nname = \"Typer\"\nversion = \"1.0.0\"\nlicense = \"GPL-2.0-or-later\"\n\
         requires = \"0.1\"\n{extra}\n"
    ))
}

#[test]
fn the_declared_capabilities_and_grants_are_read() {
    let m = parse(
        "capabilities = [\"edit_lcbooks\", \"publish_lcbooks\"]\n\
         [grants]\nadministrator = [\"edit_lcbooks\", \"publish_lcbooks\"]\neditor = [\"edit_lcbooks\"]\n",
    )
    .expect("a valid manifest");
    assert_eq!(m.capabilities, ["edit_lcbooks", "publish_lcbooks"]);
    assert_eq!(
        m.grants["administrator"],
        ["edit_lcbooks", "publish_lcbooks"]
    );
    assert_eq!(m.grants["editor"], ["edit_lcbooks"]);
}

#[test]
fn a_manifest_without_them_declares_none() {
    let m = parse("").expect("a valid manifest");
    assert!(m.capabilities.is_empty());
    assert!(m.grants.is_empty());
}

#[test]
fn a_grant_of_an_undeclared_capability_is_refused() {
    assert!(
        parse("capabilities = [\"edit_lcbooks\"]\n[grants]\neditor = [\"delete_lcbooks\"]\n")
            .is_err()
    );
    assert!(parse("[grants]\neditor = [\"edit_lcbooks\"]\n").is_err());
}

#[test]
fn a_capability_name_must_be_a_plain_name() {
    for bad in ["", "Edit Lcbooks", "edit.lcbooks", "edit-lcbooks"] {
        assert!(
            parse(&format!("capabilities = [\"{bad}\"]\n")).is_err(),
            "{bad:?} is refused"
        );
    }
}

#[test]
fn a_capability_is_declared_once() {
    assert!(parse("capabilities = [\"edit_lcbooks\", \"edit_lcbooks\"]\n").is_err());
}
