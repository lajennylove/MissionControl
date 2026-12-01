//! The abilities a plugin adds to the Roles screen (MC-T49). WordPress lists a plugin's
//! capabilities only while the plugin is active: an inactive plugin's post types and taxonomies
//! have no screens, and their capabilities are not offered to a role.
//!
//! [`plugin_abilities`] names what a plugin owns: the capabilities of its post types and
//! taxonomies, and the abilities of their screens. A name another definition or screen also uses
//! (`edit_posts`, `manage_options`) is not the plugin's, and is never returned: removing it would
//! take it from the other screens too.

use std::collections::BTreeSet;

use ignite_core::runtime_resources;

use crate::types::{Origin, PostTypeDef, TaxonomyDef};
use crate::users::capabilities::all_capabilities;
use crate::users::meta_cap::{PostTypeCaps, TaxonomyCaps};

/// Ignite's "no one holds it" ability, which the screens name for an action nobody may take. It
/// is not a permission of any plugin.
const DO_NOT_ALLOW: &str = "do_not_allow";

/// The capabilities of a post type that its save grants to Administrator: the ones that are
/// permissions (its meta capabilities are checked per object and are not stored).
#[must_use]
pub fn post_type_permissions(caps: &PostTypeCaps) -> Vec<String> {
    [
        &caps.read,
        &caps.edit_posts,
        &caps.edit_others_posts,
        &caps.edit_published_posts,
        &caps.edit_private_posts,
        &caps.delete_posts,
        &caps.delete_others_posts,
        &caps.delete_published_posts,
        &caps.delete_private_posts,
        &caps.publish_posts,
        &caps.read_private_posts,
    ]
    .into_iter()
    .cloned()
    .collect()
}

/// The capabilities of a taxonomy that are permissions.
#[must_use]
pub fn taxonomy_permissions(caps: &TaxonomyCaps) -> Vec<String> {
    [
        &caps.manage_terms,
        &caps.edit_terms,
        &caps.delete_terms,
        &caps.assign_terms,
    ]
    .into_iter()
    .cloned()
    .collect()
}

/// The abilities the plugin `plugin` owns, sorted: its post types' and taxonomies' capabilities,
/// and the abilities of their screens that are registered now. A name that another definition
/// or screen uses (or that the core offers) is left out, as is Ignite's `do_not_allow`.
///
/// `post_types` and `taxonomies` are every definition the admin knows, of any origin (the
/// registry's and the built-in ones); the plugin's are those whose origin is the plugin.
#[must_use]
pub fn plugin_abilities(
    post_types: &[PostTypeDef],
    taxonomies: &[TaxonomyDef],
    plugin: &str,
) -> Vec<String> {
    let owned = |origin: &Origin| matches!(origin, Origin::Plugin(name) if name == plugin);
    let mut own: BTreeSet<String> = BTreeSet::new();
    let mut own_slugs: Vec<String> = Vec::new();
    let mut shared: BTreeSet<String> = all_capabilities().into_iter().map(str::to_owned).collect();
    for def in post_types {
        let names = post_type_permissions(&def.caps());
        if owned(&def.origin) {
            own_slugs.push(def.slug.clone());
            own.extend(names);
        } else {
            shared.extend(names);
        }
    }
    for def in taxonomies {
        let names = taxonomy_permissions(&def.caps());
        if owned(&def.origin) {
            own_slugs.push(def.slug.clone());
            own.extend(names);
        } else {
            shared.extend(names);
        }
    }
    for resource in runtime_resources() {
        let names = resource.ability_names();
        if own_slugs.iter().any(|slug| slug == resource.slug()) {
            own.extend(names);
        } else {
            shared.extend(names);
        }
    }
    own.into_iter()
        .filter(|name| name != DO_NOT_ALLOW && !shared.contains(name))
        .collect()
}
