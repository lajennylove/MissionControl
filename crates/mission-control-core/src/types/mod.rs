//! Custom post types, taxonomies and field groups.
//!
//! [`definition`] holds the one definition format the admin's manager screens, Rust code and
//! plugins all produce (design 5.3). [`registry`] holds the definitions in use: those made in
//! code and by plugins in memory, the admin's in the database. [`code`] builds definitions in
//! Rust, as Poet and ACF Composer do, and [`get_field`] reads a field's value, typed.
//! [`resource`] makes each post type's admin screens: an Ignite runtime resource.

pub mod clones;
pub mod code;
pub mod conditions;
pub mod definition;
pub(crate) mod field_format;
pub mod field_methods;
pub(crate) mod field_storage;
pub mod field_value;
pub mod location;
pub mod registry;
pub mod resource;
pub mod status_tabs;

pub use clones::resolve_clones;
pub use definition::{
    CapabilityType, DefinitionError, FieldDef, FieldGroupDef, FieldKindDef, HasArchive,
    HideOnScreen, LayoutDef, LocationOperator, LocationParam, LocationRule, MAX_CHOICES,
    MAX_FIELD_DEPTH, MAX_FIELDS, MAX_ICON_LEN, MAX_JSON_BYTES, MAX_KEY_LEN, MAX_LAYOUTS,
    MAX_LIST_ITEMS, MAX_LOCATION_RULES, MAX_TEXT_LEN, OptionsPageDef, Origin, Position,
    PostTypeCapabilities, PostTypeDef, PostTypeLabels, Rewrite, RewriteRules, ShowInMenu, Support,
    TaxonomyCapabilities, TaxonomyDef, TaxonomyLabels,
};
pub use field_methods::{
    FieldObject, FieldRow, FieldRows, add_row, delete_row, get_field_object, get_fields, get_rows,
    update_field, update_row,
};
pub use field_storage::FieldLocation;
pub use field_value::{FieldError, FieldOptions, FieldOwner, get_field, get_field_with};
pub use location::{Rule, ScreenContext, depends_on_post, matches, may_show_on_post_type};
pub use registry::{Definition, DefinitionKind, Registry, RegistryError};
pub use resource::{
    Access, MAX_OPTIONS, MAX_PER_PAGE, PostTypeData, PostTypeResources, RefusedResource,
    builtin_post_types, create_auto_draft, custom_field_name, post_type_resource,
    post_type_resource_with_access, post_type_resource_with_templates,
};
