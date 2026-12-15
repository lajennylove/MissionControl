//! The capabilities a post type's save grants to Administrator (MC-T49). A plugin's own
//! capabilities come from its manifest (`capabilities`, `[grants]`): the app reads them on each
//! start, see `mission-control`'s plugin screens.

use crate::users::meta_cap::PostTypeCaps;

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
