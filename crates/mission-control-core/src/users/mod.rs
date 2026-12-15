//! Users' roles and capabilities, after WordPress: the five default roles and their
//! capabilities ([`capabilities`]), and the meta capabilities that map a check on one object to
//! primitive capabilities ([`meta_cap`]). Users sign REST API clients in with application
//! passwords ([`app_password`]); a signed-in user's roles come from a [`UserRoles`] provider
//! ([`user_roles`]), such as [`IgniteUserRoles`], which reads Ignite's role tables
//! ([`ignite_roles`]). A user's own profile, as WordPress's `profile` keeps it, is
//! [`profile`], and their picture, an image of the media library, is [`avatar`].
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use mission_control_core::users::{AUTHOR, UserCaps, can, has_cap};
//!
//! let author = UserCaps::with_default_roles(7, &[AUTHOR], &BTreeMap::new());
//! assert!(has_cap(&author, "publish_posts"));
//! assert!(!can(&author, "edit_others_posts", None));
//! ```

pub mod app_password;
pub mod avatar;
pub mod capabilities;
pub mod ignite_roles;
pub mod meta_cap;
pub mod new_user_notice;
pub mod nicename;
pub mod profile;
pub mod user_roles;

pub use app_password::{
    AppPasswordError, ApplicationPassword, BasicAuthError, ByEmail, ByLogin, PlainPassword,
    RandomError, UserLookup,
};
pub use capabilities::{
    ADMINISTRATOR, AUTHOR, CONTRIBUTOR, DO_NOT_ALLOW, EDITOR, EXIST, Role, SUBSCRIBER, UserCaps,
    WORDPRESS_ROLES, all_capabilities, default_role, default_roles, has_cap, is_capability_name,
};
pub use ignite_roles::{
    IGNITE_SUPER_ADMIN, IgniteUserRoles, ignite_roles_with_cap, mission_control_role,
    new_user_default_role, role_choices, users_with_cap,
};
pub use meta_cap::{
    Object, PostContext, PostTypeCaps, SitePages, TaxonomyCaps, TermContext, can, map_meta_cap,
};
pub use user_roles::{InMemoryUserRoles, NoUserRoles, RoleAssignment, RolesFuture, UserRoles};
