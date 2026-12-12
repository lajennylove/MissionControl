//! The Field Groups manager at `/mc-admin/field-groups` (Task 5.7, design 2.3 and 5): ACF 6's
//! Field Groups list and its one-page editor.
//!
//! - **The list**: the title, the key, the location (a summary such as "Post Type is Book or
//!   Page Template is wide"), the number of fields and the origin. Groups defined in code or by a
//!   plugin are listed, locked. The search matches the title and the key.
//! - **The editor**, as ACF's, on one page (the owner's decision):
//!   - the title;
//!   - **Fields**, a repeater of field rows (Ignite's repeater, as Filament's `Repeater`): each
//!     row's label, name, type, key (made on the first save, `field_` and 13 hexadecimal
//!     digits, as ACF's `uniqid`), Required, default value, instructions, the choices of a
//!     select, checkbox or radio (`value : label` per line, as ACF writes them) and the
//!     placeholder. Rows are added, removed and moved; the order is the form's. A **Repeater**
//!     row (Ignite 0.6.8's `Repeater` kind) has its own list of **Sub Fields**, rows of the same
//!     settings for every type. A sub field may be a Repeater (two levels of repeater, as ACF
//!     nests them), but a repeater inside that is refused (`MAX_FIELD_DEPTH`).
//!   - **Settings** tabs: Location Rules ("Show this field group if": rule groups joined by
//!     "or", each a repeater of rules joined by "and", each rule's parameter, operator and a
//!     value whose choices depend on the parameter, Ignite's dependent options), Presentation
//!     (position, order, hide on screen) and Group Settings (description).
//! - **A save** stores the group and its `field_group_locations` rows through the registry, and
//!   registers the post type screens again: the group's fields are on the forms its rules match
//!   on the next page load. A field's other ACF settings (an import's `return_format`,
//!   `wrapper`, ...) are kept by its key. **Delete** removes the group; the values stay in the
//!   meta tables, as ACF leaves them.
//!
//! The field types offered are design 5.3's phase 1. A field row shows the settings every type
//! has, and the choices; each type's own settings (ACF's `return_format`, `min`, `max`, ...)
//! wait on Ignite showing a row's sub-field by the row's `type` (see the [managers](super)).

use std::collections::HashMap;

use ignite_core::{
    ActingUser, BadgeColor, ColumnDef, Component, FieldDef as IgniteFieldDef, FieldKindDef,
    FormContext, FormLayout, ListFilter, ListQuery, Page, RepeaterSettings, Row, RuntimeData,
    RuntimeFuture, RuntimeResource, Section, Tabs, ValidationError, layout::Tab,
};
use orbit_orm::{Database, Error};
use serde_json::{Map, Value, json};

use super::{
    COL_ORIGIN, KEY, LOCKED, LOCKED_NOTICE, MANAGE_OPTIONS, Managers, definition_message,
    is_locked_record, list, locked_notice, locked_record_notice, not_found, number, origin_label,
    page_of, registry_error, strings, text,
};
use crate::admin::navigation;
use crate::types::{
    DefinitionError, DefinitionKind, FieldDef, FieldGroupDef, HideOnScreen, LayoutDef,
    LocationOperator, LocationParam, LocationRule, Origin, Position, RegistryError,
    builtin_post_types,
};
use crate::users::role_choices;

/// The manager's slug.
pub const FIELD_GROUPS: &str = "field-groups";

/// The limits of the field group form (see [`crate::admin::field_checks`]): the Order No. is
/// an `int`, as ACF's `menu_order`.
const FIELD_GROUP_RULES: [crate::admin::field_checks::FieldRule; 1] =
    [crate::admin::field_checks::FieldRule::between(
        MENU_ORDER,
        "Order No.",
        crate::admin::field_checks::INT_RANGE.0,
        crate::admin::field_checks::INT_RANGE.1,
    )];

const TITLE: &str = "title";
const FIELDS: &str = "fields";
const LOCATION: &str = "location";
const RULES: &str = "rules";
const POSITION: &str = "position";
const MENU_ORDER: &str = "menu_order";
const HIDE_ON_SCREEN: &str = "hide_on_screen";
const DESCRIPTION: &str = "description";

// A field row's sub-fields.
const F_LABEL: &str = "label";
const F_NAME: &str = "name";
const F_TYPE: &str = "type";
const F_KEY: &str = "key";
const F_REQUIRED: &str = "required";
const F_DEFAULT: &str = "default_value";
const F_INSTRUCTIONS: &str = "instructions";
const F_CHOICES: &str = "choices";
const F_PLACEHOLDER: &str = "placeholder";
/// The settings key of the ACF type of a field whose kind is the closest one Ignite has.
const F_ACF_TYPE: &str = "acf_type";
/// The ACF types whose kind is the closest one Ignite has, so their name is kept in the settings.
const MAPPED_TYPES: [&str; 11] = [
    "range",
    "button_group",
    "oembed",
    "time_picker",
    "page_link",
    "google_map",
    "icon_picker",
    "tab",
    "accordion",
    "message",
    "separator",
];
/// How the editor shows a type-specific setting.
#[derive(Clone, Copy)]
enum Control {
    /// A text input, stored as written.
    Text,
    /// A checkbox, stored as a boolean.
    Checkbox,
    /// A select of `(value, label)` choices, stored as the value.
    Select(&'static [(&'static str, &'static str)]),
}

/// One type-specific setting of a field row: its editor field name, the ACF settings key it is
/// stored under, its label, its control, and the ACF types that show it.
struct Setting {
    field: &'static str,
    key: &'static str,
    label: &'static str,
    control: Control,
    types: &'static [&'static str],
}

const LAYOUT_CHOICES: &[(&str, &str)] = &[
    ("", "Default"),
    ("vertical", "Vertical"),
    ("horizontal", "Horizontal"),
];
const BLOCK_LAYOUT_CHOICES: &[(&str, &str)] = &[
    ("", "Default"),
    ("table", "Table"),
    ("block", "Block"),
    ("row", "Row"),
];
const LAYOUT_DISPLAY_CHOICES: &[(&str, &str)] =
    &[("block", "Block"), ("table", "Table"), ("row", "Row")];
const LIBRARY_CHOICES: &[(&str, &str)] = &[("all", "All"), ("uploadedTo", "Uploaded to this post")];
const NEW_LINES_CHOICES: &[(&str, &str)] = &[
    ("none", "No formatting"),
    ("br", "Convert line breaks to <br> tags"),
    ("wpautop", "Automatically add paragraphs"),
];
const TOOLBAR_CHOICES: &[(&str, &str)] = &[("full", "Full"), ("basic", "Basic")];
const INSERT_CHOICES: &[(&str, &str)] = &[("append", "Append"), ("prepend", "Prepend")];
const DISPLAY_CHOICES: &[(&str, &str)] = &[
    ("seamless", "Seamless (replace this field)"),
    ("group", "Group (display sub fields in a group)"),
];
const APPEARANCE_CHOICES: &[(&str, &str)] = &[
    ("select", "Select"),
    ("checkbox", "Checkbox"),
    ("multi_select", "Multi Select"),
    ("radio", "Radio Buttons"),
];

/// ACF's type-specific settings the editor shows, each only for the types that have it (ACF's
/// own settings screen). A checkbox is a boolean; a select stores its value; the rest are text.
/// ACF's return formats, one select per group of types: the values each returns (ACF's
/// `return_format` choices). The stored setting is `return_format` for each.
const RETURN_LIST: &[(&str, &str)] = &[
    ("value", "Value"),
    ("label", "Label"),
    ("array", "Both (Array)"),
];
const RETURN_ATTACHMENT: &[(&str, &str)] = &[("array", "Array"), ("url", "URL"), ("id", "ID")];
const RETURN_LINK: &[(&str, &str)] = &[("array", "Link Array"), ("url", "Link URL")];
const RETURN_POST: &[(&str, &str)] = &[("object", "Post Object"), ("id", "Post ID")];
const RETURN_TAXONOMY: &[(&str, &str)] = &[("id", "Term ID"), ("object", "Term Object")];
const RETURN_USER: &[(&str, &str)] = &[("array", "User Array"), ("id", "User ID")];
const RETURN_DATE: &[(&str, &str)] = &[
    ("Ymd", "20260131"),
    ("d/m/Y", "31/01/2026"),
    ("m/d/Y", "01/31/2026"),
    ("F j, Y", "January 31, 2026"),
    ("Y-m-d", "2026-01-31"),
    ("j F Y", "31 January 2026"),
];
const RETURN_DATE_TIME: &[(&str, &str)] = &[
    ("Y-m-d H:i:s", "2026-01-31 14:30:00"),
    ("d/m/Y g:i a", "31/01/2026 2:30 pm"),
    ("m/d/Y g:i a", "01/31/2026 2:30 pm"),
    ("F j, Y g:i a", "January 31, 2026 2:30 pm"),
];
const RETURN_TIME: &[(&str, &str)] = &[
    ("H:i:s", "14:30:00"),
    ("H:i", "14:30"),
    ("g:i a", "2:30 pm"),
];

const SETTINGS: &[Setting] = &[
    Setting {
        field: "min",
        key: "min",
        label: "Minimum",
        control: Control::Text,
        types: &["number", "range", "relationship", "gallery"],
    },
    Setting {
        field: "max",
        key: "max",
        label: "Maximum",
        control: Control::Text,
        types: &["number", "range", "relationship", "gallery"],
    },
    Setting {
        field: "step",
        key: "step",
        label: "Step",
        control: Control::Text,
        types: &["number", "range"],
    },
    Setting {
        field: "prepend",
        key: "prepend",
        label: "Prepend",
        control: Control::Text,
        types: &["text", "number", "range", "email", "password"],
    },
    Setting {
        field: "append",
        key: "append",
        label: "Append",
        control: Control::Text,
        types: &["text", "number", "range", "email", "password"],
    },
    Setting {
        field: "maxlength",
        key: "maxlength",
        label: "Character Limit",
        control: Control::Text,
        types: &["text", "textarea"],
    },
    Setting {
        field: "rows",
        key: "rows",
        label: "Rows",
        control: Control::Text,
        types: &["textarea"],
    },
    Setting {
        field: "new_lines",
        key: "new_lines",
        label: "New Lines",
        control: Control::Select(NEW_LINES_CHOICES),
        types: &["textarea"],
    },
    Setting {
        field: "allow_null",
        key: "allow_null",
        label: "Allow Null",
        control: Control::Checkbox,
        types: &[
            "select",
            "radio",
            "button_group",
            "post_object",
            "taxonomy",
            "user",
        ],
    },
    Setting {
        field: "multiple",
        key: "multiple",
        label: "Allow multiple values",
        control: Control::Checkbox,
        types: &["select", "post_object", "taxonomy", "user"],
    },
    Setting {
        field: "ui",
        key: "ui",
        label: "Stylised UI",
        control: Control::Checkbox,
        types: &["select", "true_false"],
    },
    Setting {
        field: "ajax",
        key: "ajax",
        label: "Load values with AJAX",
        control: Control::Checkbox,
        types: &["select", "post_object", "relationship", "taxonomy", "user"],
    },
    Setting {
        field: "allow_custom",
        key: "allow_custom",
        label: "Allow Custom Values",
        control: Control::Checkbox,
        types: &["checkbox"],
    },
    Setting {
        field: "save_custom",
        key: "save_custom",
        label: "Save Custom Values",
        control: Control::Checkbox,
        types: &["checkbox"],
    },
    Setting {
        field: "toggle",
        key: "toggle",
        label: "Toggle",
        control: Control::Checkbox,
        types: &["checkbox"],
    },
    Setting {
        field: "other_choice",
        key: "other_choice",
        label: "Add \u{201c}other\u{201d} choice",
        control: Control::Checkbox,
        types: &["radio"],
    },
    Setting {
        field: "save_other_choice",
        key: "save_other_choice",
        label: "Save \u{201c}other\u{201d} values",
        control: Control::Checkbox,
        types: &["radio"],
    },
    Setting {
        field: "layout",
        key: "layout",
        label: "Layout",
        control: Control::Select(LAYOUT_CHOICES),
        types: &["checkbox", "radio", "button_group"],
    },
    // A row of rows lays its sub-fields out as a table, blocks or rows: stored as ACF's `layout`.
    Setting {
        field: "block_layout",
        key: "layout",
        label: "Layout",
        control: Control::Select(BLOCK_LAYOUT_CHOICES),
        types: &["repeater", "group", "flexible_content"],
    },
    Setting {
        field: "message",
        key: "message",
        label: "Message",
        control: Control::Text,
        types: &["true_false"],
    },
    Setting {
        field: "ui_on_text",
        key: "ui_on_text",
        label: "On Text",
        control: Control::Text,
        types: &["true_false"],
    },
    Setting {
        field: "ui_off_text",
        key: "ui_off_text",
        label: "Off Text",
        control: Control::Text,
        types: &["true_false"],
    },
    Setting {
        field: "display_format",
        key: "display_format",
        label: "Display Format",
        control: Control::Text,
        types: &["date_picker", "date_time_picker", "time_picker"],
    },
    Setting {
        field: "first_day",
        key: "first_day",
        label: "Week Starts On",
        control: Control::Text,
        types: &["date_picker", "date_time_picker"],
    },
    Setting {
        field: "enable_opacity",
        key: "enable_opacity",
        label: "Enable Opacity",
        control: Control::Checkbox,
        types: &["color_picker"],
    },
    Setting {
        field: "return_format_list",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_LIST),
        types: &["select", "checkbox", "radio", "button_group"],
    },
    Setting {
        field: "return_format_attachment",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_ATTACHMENT),
        types: &["image", "file", "gallery"],
    },
    Setting {
        field: "return_format_link",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_LINK),
        types: &["link"],
    },
    Setting {
        field: "return_format_post",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_POST),
        types: &["post_object", "relationship"],
    },
    Setting {
        field: "return_format_taxonomy",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_TAXONOMY),
        types: &["taxonomy"],
    },
    Setting {
        field: "return_format_user",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_USER),
        types: &["user"],
    },
    Setting {
        field: "return_format_date",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_DATE),
        types: &["date_picker"],
    },
    Setting {
        field: "return_format_date_time",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_DATE_TIME),
        types: &["date_time_picker"],
    },
    Setting {
        field: "return_format_time",
        key: "return_format",
        label: "Return Format",
        control: Control::Select(RETURN_TIME),
        types: &["time_picker"],
    },
    Setting {
        field: "width",
        key: "width",
        label: "Width",
        control: Control::Text,
        types: &["oembed"],
    },
    Setting {
        field: "height",
        key: "height",
        label: "Height",
        control: Control::Text,
        types: &["oembed", "google_map"],
    },
    Setting {
        field: "center_lat",
        key: "center_lat",
        label: "Center latitude",
        control: Control::Text,
        types: &["google_map"],
    },
    Setting {
        field: "center_lng",
        key: "center_lng",
        label: "Center longitude",
        control: Control::Text,
        types: &["google_map"],
    },
    Setting {
        field: "zoom",
        key: "zoom",
        label: "Zoom",
        control: Control::Text,
        types: &["google_map"],
    },
    Setting {
        field: "tabs",
        key: "tabs",
        label: "Tabs",
        control: Control::Text,
        types: &["wysiwyg", "icon_picker"],
    },
    Setting {
        field: "toolbar",
        key: "toolbar",
        label: "Toolbar",
        control: Control::Select(TOOLBAR_CHOICES),
        types: &["wysiwyg"],
    },
    Setting {
        field: "media_upload",
        key: "media_upload",
        label: "Show Media Upload Buttons",
        control: Control::Checkbox,
        types: &["wysiwyg"],
    },
    Setting {
        field: "delay",
        key: "delay",
        label: "Delay initialization",
        control: Control::Checkbox,
        types: &["wysiwyg"],
    },
    Setting {
        field: "post_type",
        key: "post_type",
        label: "Post Type",
        control: Control::Text,
        types: &["post_object", "relationship"],
    },
    Setting {
        field: "filters",
        key: "filters",
        label: "Filters",
        control: Control::Text,
        types: &["relationship"],
    },
    Setting {
        field: "taxonomy",
        key: "taxonomy",
        label: "Taxonomy",
        control: Control::Text,
        types: &["taxonomy"],
    },
    Setting {
        field: "field_type",
        key: "field_type",
        label: "Appearance",
        control: Control::Select(APPEARANCE_CHOICES),
        types: &["taxonomy"],
    },
    Setting {
        field: "add_term",
        key: "add_term",
        label: "Create Terms",
        control: Control::Checkbox,
        types: &["taxonomy"],
    },
    Setting {
        field: "load_terms",
        key: "load_terms",
        label: "Load Terms",
        control: Control::Checkbox,
        types: &["taxonomy"],
    },
    Setting {
        field: "role",
        key: "role",
        label: "User Role",
        control: Control::Text,
        types: &["user"],
    },
    Setting {
        field: "library",
        key: "library",
        label: "Library",
        control: Control::Select(LIBRARY_CHOICES),
        types: &["image", "file", "gallery"],
    },
    Setting {
        field: "preview_size",
        key: "preview_size",
        label: "Preview Size",
        control: Control::Text,
        types: &["image", "gallery"],
    },
    Setting {
        field: "min_width",
        key: "min_width",
        label: "Minimum Width",
        control: Control::Text,
        types: &["image"],
    },
    Setting {
        field: "min_height",
        key: "min_height",
        label: "Minimum Height",
        control: Control::Text,
        types: &["image"],
    },
    Setting {
        field: "min_size",
        key: "min_size",
        label: "Minimum Size",
        control: Control::Text,
        types: &["file"],
    },
    Setting {
        field: "max_size",
        key: "max_size",
        label: "Maximum Size",
        control: Control::Text,
        types: &["image", "file", "gallery"],
    },
    Setting {
        field: "mime_types",
        key: "mime_types",
        label: "Allowed File Types",
        control: Control::Text,
        types: &["image", "file", "gallery"],
    },
    Setting {
        field: "insert",
        key: "insert",
        label: "Insert",
        control: Control::Select(INSERT_CHOICES),
        types: &["gallery"],
    },
    Setting {
        field: "button_label",
        key: "button_label",
        label: "Button Label",
        control: Control::Text,
        types: &["repeater", "flexible_content"],
    },
    Setting {
        field: "collapsed",
        key: "collapsed",
        label: "Collapsed",
        control: Control::Text,
        types: &["repeater"],
    },
    Setting {
        field: "display",
        key: "display",
        label: "Display",
        control: Control::Select(DISPLAY_CHOICES),
        types: &["clone"],
    },
    Setting {
        field: "prefix_label",
        key: "prefix_label",
        label: "Prefix Field Labels",
        control: Control::Checkbox,
        types: &["clone"],
    },
    Setting {
        field: "prefix_name",
        key: "prefix_name",
        label: "Prefix Field Names",
        control: Control::Checkbox,
        types: &["clone"],
    },
];

/// The sub-fields of a Repeater, Group or layout row: rows of the same settings, nested.
const F_SUB_FIELDS: &str = "sub_fields";
/// The layouts of a Flexible Content row, and the keys a Clone row reuses.
const F_LAYOUTS: &str = "layouts";
const F_CLONE: &str = "clone";
/// A layout row's label, name and display.
const L_LABEL: &str = "label";
const L_NAME: &str = "name";
const L_DISPLAY: &str = "display";
/// The ACF type of a group and of a flexible content field.
const GROUP: &str = "group";
const FLEXIBLE: &str = "flexible_content";
const CLONE: &str = "clone";

// A location rule's sub-fields.
const R_PARAM: &str = "param";
const R_OPERATOR: &str = "operator";
const R_VALUE: &str = "value";

/// The path of a rule's value, for its dependent choices (`options_with`).
const RULE_VALUE_PATH: &str = "location.rules.value";

const COL_TITLE: &str = "col_title";
const COL_KEY: &str = "col_key";
const COL_LOCATION: &str = "col_location";
const COL_FIELDS: &str = "col_fields";

/// The ACF type of a repeater field.
const REPEATER: &str = "repeater";

/// The field types the editor offers, with ACF's labels: design 5.3's phase 1.
pub const PHASE_ONE_TYPES: [(&str, &str); 37] = [
    ("text", "Text"),
    ("textarea", "Text Area"),
    ("number", "Number"),
    ("email", "Email"),
    ("url", "URL"),
    ("password", "Password"),
    ("select", "Select"),
    ("checkbox", "Checkbox"),
    ("radio", "Radio Button"),
    ("true_false", "True / False"),
    ("date_picker", "Date Picker"),
    ("date_time_picker", "Date Time Picker"),
    ("color_picker", "Color Picker"),
    ("image", "Image"),
    ("file", "File"),
    ("link", "Link"),
    ("wysiwyg", "WYSIWYG Editor"),
    ("post_object", "Post Object"),
    ("relationship", "Relationship"),
    ("taxonomy", "Taxonomy"),
    ("user", "User"),
    ("gallery", "Gallery"),
    // ACF's types that map onto a kind Ignite has, with their own settings (see `SETTINGS`):
    // the kind is the closest one; the ACF type name is kept in the field's settings.
    ("range", "Range"),
    ("button_group", "Button Group"),
    ("oembed", "oEmbed"),
    ("time_picker", "Time Picker"),
    ("page_link", "Page Link"),
    ("google_map", "Google Map"),
    ("icon_picker", "Icon Picker"),
    // ACF's layout-only types: a place in the group that stores nothing.
    ("tab", "Tab"),
    ("accordion", "Accordion"),
    ("message", "Message"),
    ("separator", "Separator"),
    // A group: its sub-fields are rows of the same settings (one level, as a Repeater's).
    ("group", "Group"),
    ("flexible_content", "Flexible Content"),
    ("clone", "Clone"),
    // Ignite 0.6.8's `Repeater` kind: rows of sub-fields, stored as a JSON list of rows.
    ("repeater", "Repeater"),
];

/// The deepest level of rows the editor nests: the top rows are level 0, their sub-fields level
/// 1, and so on. A row at this level has no sub-fields, layouts or clone (Ignite's panel nests
/// rows as deep as its schema, and the editor's schema is built to this depth).
const MAX_FIELD_DEPTH: usize = 2;

/// The types whose rows hold other rows (sub-fields, layouts or a clone).
const CONTAINER_TYPES: [&str; 4] = ["repeater", "group", "flexible_content", "clone"];

/// The field types a row of `depth` offers: the containers only above the deepest level.
fn types_at(depth: usize) -> Vec<(&'static str, &'static str)> {
    PHASE_ONE_TYPES
        .iter()
        .copied()
        .filter(|(value, _)| depth < MAX_FIELD_DEPTH || !CONTAINER_TYPES.contains(value))
        .collect()
}

/// The setting that holds a return format for `acf_type`, if its type has one (ACF's
/// `return_format`, offered as a select of the formats the type returns).
#[cfg(test)]
fn return_format_setting(acf_type: &str) -> Option<&'static Setting> {
    SETTINGS
        .iter()
        .find(|s| s.key == "return_format" && s.types.contains(&acf_type))
}

/// The settings a field of ACF type `acf_type` shows, by the editor's field name (the tests read
/// it; the editor shows each setting by its types).
#[cfg(test)]
fn settings_for(acf_type: &str) -> Vec<&'static str> {
    SETTINGS
        .iter()
        .filter(|s| s.types.contains(&acf_type))
        .map(|s| s.field)
        .collect()
}

/// The location parameters the editor offers, with ACF's labels: those the matcher evaluates
/// for the screens of phase 1 (design 2.3). The options page is phase 2: no options page
/// exists yet to choose.
const PARAMS: [(LocationParam, &str); 7] = [
    (LocationParam::PostType, "Post Type"),
    (LocationParam::PageTemplate, "Page Template"),
    (LocationParam::PostTemplate, "Post Template"),
    (LocationParam::PostStatus, "Post Status"),
    (LocationParam::Taxonomy, "Taxonomy"),
    (LocationParam::UserRole, "User Role"),
    (LocationParam::CurrentUserRole, "Current User Role"),
];

/// ACF's operators: "is equal to" and "is not equal to".
const OPERATORS: [(LocationOperator, &str); 2] = [
    (LocationOperator::Is, "is equal to"),
    (LocationOperator::IsNot, "is not equal to"),
];

/// ACF's positions.
const POSITIONS: [(Position, &str); 3] = [
    (Position::AfterTitle, "High (after title)"),
    (Position::Normal, "Normal (after content)"),
    (Position::Side, "Side"),
];

/// ACF's Hide on Screen items, with its labels.
const HIDE_ITEMS: [(HideOnScreen, &str); 14] = [
    (HideOnScreen::Permalink, "Permalink"),
    (HideOnScreen::Content, "Content Editor"),
    (HideOnScreen::Excerpt, "Excerpt"),
    (HideOnScreen::Discussion, "Discussion"),
    (HideOnScreen::Comments, "Comments"),
    (HideOnScreen::Revisions, "Revisions"),
    (HideOnScreen::Slug, "Slug"),
    (HideOnScreen::Author, "Author"),
    (HideOnScreen::Format, "Format"),
    (HideOnScreen::PageAttributes, "Page Attributes"),
    (HideOnScreen::FeaturedImage, "Featured Image"),
    (HideOnScreen::Categories, "Categories"),
    (HideOnScreen::Tags, "Tags"),
    (HideOnScreen::SendTrackbacks, "Send Trackbacks"),
];

/// The repeaters, live fields and conditions of the nested field rows, by their paths without
/// row numbers. See [`row_schema`].
#[derive(Default)]
struct RowPaths {
    repeaters: Vec<(String, RepeaterSettings)>,
    live: Vec<String>,
    conditions: Vec<(String, &'static [&'static str])>,
}

/// The rule that shows a setting for the row types `types`: the row's own `type` (a sibling).
fn type_rule(
    types: &'static [&'static str],
) -> impl Fn(&FormContext<'_>) -> bool + Send + Sync + 'static {
    move |form| form.get(F_TYPE).is_some_and(|t| types.contains(&t))
}

/// The fields of a row of `depth` under the path `prefix` (without row numbers): the settings
/// every row has, the type-specific settings (each shown for its types), the sub-fields, the
/// layouts of a flexible content and the clone selector. Nested rows are built one level down,
/// up to [`MAX_FIELD_DEPTH`].
fn row_schema(depth: usize, prefix: &str, paths: &mut RowPaths) -> Vec<IgniteFieldDef> {
    let field = |name: &str, label: &str, kind: FieldKindDef, required: bool| IgniteFieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required,
    };
    let pairs = |items: &[(&str, &str)]| {
        items
            .iter()
            .map(|(v, l)| ((*v).to_owned(), (*l).to_owned()))
            .collect::<Vec<_>>()
    };
    let types: Vec<(&str, &str)> = types_at(depth);
    let mut fields = vec![
        field(F_LABEL, "Field Label", FieldKindDef::Text, true),
        field(F_NAME, "Field Name", FieldKindDef::Text, true),
        field(
            F_TYPE,
            "Field Type",
            FieldKindDef::Select(pairs(&types)),
            true,
        ),
        field(F_KEY, "Field Key", FieldKindDef::Text, false),
        field(F_REQUIRED, "Required", FieldKindDef::Checkbox, false),
        field(F_DEFAULT, "Default Value", FieldKindDef::Text, false),
        field(
            F_INSTRUCTIONS,
            "Instructions",
            FieldKindDef::Textarea,
            false,
        ),
        field(F_CHOICES, "Choices", FieldKindDef::Textarea, false),
        field(F_PLACEHOLDER, "Placeholder Text", FieldKindDef::Text, false),
    ];
    paths.live.push(format!("{prefix}.{F_TYPE}"));
    for setting in SETTINGS {
        let kind = match setting.control {
            Control::Text => FieldKindDef::Text,
            Control::Checkbox => FieldKindDef::Checkbox,
            Control::Select(choices) => FieldKindDef::Select(pairs(choices)),
        };
        fields.push(field(setting.field, setting.label, kind, false));
        paths
            .conditions
            .push((format!("{prefix}.{}", setting.field), setting.types));
    }
    if depth < MAX_FIELD_DEPTH {
        let sub = format!("{prefix}.{F_SUB_FIELDS}");
        let rows = row_schema(depth + 1, &sub, paths);
        paths.repeaters.push((
            sub.clone(),
            RepeaterSettings::new()
                .item_label(F_LABEL)
                .add_action_label("Add Sub Field"),
        ));
        paths
            .conditions
            .push((sub, &["repeater", "group"] as &'static [&'static str]));
        fields.push(field(
            F_SUB_FIELDS,
            "Sub Fields (for a Repeater or a Group)",
            FieldKindDef::Repeater(rows),
            false,
        ));

        let layouts = format!("{prefix}.{F_LAYOUTS}");
        let layout_sub = format!("{layouts}.{F_SUB_FIELDS}");
        let layout_rows = vec![
            field(L_LABEL, "Layout Label", FieldKindDef::Text, true),
            field(L_NAME, "Layout Name", FieldKindDef::Text, true),
            field(
                L_DISPLAY,
                "Display",
                FieldKindDef::Select(pairs(LAYOUT_DISPLAY_CHOICES)),
                false,
            ),
            field(
                F_SUB_FIELDS,
                "Sub Fields",
                FieldKindDef::Repeater(row_schema(depth + 1, &layout_sub, paths)),
                false,
            ),
        ];
        paths.repeaters.push((
            layouts.clone(),
            RepeaterSettings::new()
                .item_label(L_LABEL)
                .add_action_label("Add Layout"),
        ));
        paths.repeaters.push((
            layout_sub,
            RepeaterSettings::new()
                .item_label(F_LABEL)
                .add_action_label("Add Sub Field"),
        ));
        paths
            .conditions
            .push((layouts.clone(), &[FLEXIBLE] as &'static [&'static str]));
        fields.push(field(
            F_LAYOUTS,
            "Layouts",
            FieldKindDef::Repeater(layout_rows),
            false,
        ));

        // A clone reuses the fields and groups of any group: the options load for the form.
        fields.push(field(
            F_CLONE,
            "Cloned Fields and Groups",
            FieldKindDef::Relationship,
            false,
        ));
        paths.conditions.push((
            format!("{prefix}.{F_CLONE}"),
            &[CLONE] as &'static [&'static str],
        ));
    }
    fields
}

/// The Field Groups manager as an Ignite runtime resource. See the [module](self).
pub fn field_groups_resource(managers: Managers) -> RuntimeResource {
    let field = |name: &str, label: &str, kind: FieldKindDef, required: bool| IgniteFieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required,
    };
    let column = |key: &str, label: &str, sortable: bool, searchable: bool| ColumnDef {
        key: key.to_owned(),
        label: label.to_owned(),
        sortable,
        searchable,
    };
    // The field rows, nested to MAX_FIELD_DEPTH: each row's settings, its sub-fields, its layouts
    // and its clone. Ignite keys a nested row's repeater, live field and condition by its path
    // without row numbers (`fields.sub_fields.min`), which `row_schema` records in `paths`.
    let mut paths = RowPaths::default();
    let field_row = row_schema(0, FIELDS, &mut paths);
    let rule = vec![
        field(
            R_PARAM,
            "Rule",
            FieldKindDef::Select(
                PARAMS
                    .iter()
                    .map(|(p, l)| (p.as_str().to_owned(), (*l).to_owned()))
                    .collect(),
            ),
            true,
        ),
        field(
            R_OPERATOR,
            "Operator",
            FieldKindDef::Select(
                OPERATORS
                    .iter()
                    .map(|(o, l)| (o.as_str().to_owned(), (*l).to_owned()))
                    .collect(),
            ),
            true,
        ),
        // Its choices depend on the rule's parameter (`options_with`).
        field(R_VALUE, "Value", FieldKindDef::Lookup, true),
    ];
    let or_group = vec![field(
        RULES,
        "Show this field group if",
        FieldKindDef::Repeater(rule),
        false,
    )];
    crate::admin::field_checks::register_rules(FIELD_GROUPS, &FIELD_GROUP_RULES);
    let mut resource = super::super::stay_on_edit(RuntimeResource::new(
        FIELD_GROUPS,
        "Field Groups",
        "Field Group",
        FieldGroupsData { managers },
    ));
    resource.fields = vec![
        field(TITLE, "Field Group Title", FieldKindDef::Text, true),
        field(FIELDS, "Fields", FieldKindDef::Repeater(field_row), false),
        field(
            LOCATION,
            "Location Rules",
            FieldKindDef::Repeater(or_group),
            false,
        ),
        field(
            POSITION,
            "Position",
            FieldKindDef::Select(
                POSITIONS
                    .iter()
                    .map(|(p, l)| (p.as_str().to_owned(), (*l).to_owned()))
                    .collect(),
            ),
            false,
        ),
        field(MENU_ORDER, "Order No.", FieldKindDef::Number, false),
        field(
            HIDE_ON_SCREEN,
            "Hide on Screen",
            FieldKindDef::CheckboxList(
                HIDE_ITEMS
                    .iter()
                    .map(|(h, l)| (h.as_str().to_owned(), (*l).to_owned()))
                    .collect(),
            ),
            false,
        ),
        field(DESCRIPTION, "Description", FieldKindDef::Textarea, false),
    ];
    resource.columns = vec![
        column(COL_TITLE, "Title", true, true),
        column(COL_KEY, "Key", true, true),
        column(COL_LOCATION, "Location", false, false),
        column(COL_FIELDS, "Fields", true, false),
        column(COL_ORIGIN, "Origin", false, false),
    ];
    resource.form_layout = FormLayout::new().schema([
        Component::from(Section::make("").schema([TITLE])),
        Component::from(Section::make("Fields").schema([FIELDS])),
        Tabs::make("Settings")
            .tabs([
                Tab::make("Location Rules").schema([LOCATION]),
                Tab::make("Presentation").schema([POSITION, MENU_ORDER, HIDE_ON_SCREEN]),
                Tab::make("Group Settings").schema([DESCRIPTION]),
            ])
            .into(),
    ]);
    navigation::place(
        &mut resource,
        navigation::FIELD_GROUPS_MANAGER,
        navigation::FIELD_GROUPS_ICON,
    );
    let mut resource = resource
        .record_route_key_name(KEY)
        .repeater(
            FIELDS,
            RepeaterSettings::new()
                .item_label(F_LABEL)
                .add_action_label("Add Field"),
        )
        .repeater(
            LOCATION,
            RepeaterSettings::new().add_action_label("Add rule group"),
        )
        .repeater(
            "location.rules",
            RepeaterSettings::new().min_items(1).add_action_label("and"),
        )
        .live("location.rules.param")
        .read_only_when(is_locked_record)
        .read_only_notice(locked_record_notice)
        .hide_default_delete_when(ListFilter::new().where_eq(LOCKED, true))
        .badge_color(COL_ORIGIN, |_| BadgeColor::Gray);
    for (path, settings) in paths.repeaters {
        resource = resource.repeater(path, settings);
    }
    for path in paths.live {
        resource = resource.live(path);
    }
    for (path, types) in paths.conditions {
        resource = resource.visible(path, type_rule(types));
    }
    crate::admin::ScreenCaps::all(MANAGE_OPTIONS).apply(resource)
}

/// The rows of the Field Groups manager: the field groups in use. See the [module](self).
#[derive(Clone)]
pub struct FieldGroupsData {
    managers: Managers,
}

/// The choices of a select, checkbox or radio as ACF's Choices box writes them: `value : label`
/// per line, or the value alone when the label is the same.
fn choices_text(choices: &[(String, String)]) -> String {
    choices
        .iter()
        .map(|(value, label)| {
            if value == label {
                value.clone()
            } else {
                format!("{value} : {label}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The choices of ACF's Choices box: one per line, `value : label` or a value that is its own
/// label; blank lines left out.
fn parse_choices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once(':') {
            Some((value, label)) if !value.trim().is_empty() => {
                (value.trim().to_owned(), label.trim().to_owned())
            }
            _ => (line.to_owned(), line.to_owned()),
        })
        .collect()
}

/// The choices of a field's kind, if it has some.
fn kind_choices(kind: &FieldKindDef) -> Option<&[(String, String)]> {
    match kind {
        FieldKindDef::Select(c) | FieldKindDef::Radio(c) | FieldKindDef::CheckboxList(c) => Some(c),
        _ => None,
    }
}

/// The kind of the ACF field type `field_type`, with `choices`; `None` for a type the editor
/// does not offer.
fn kind_of(field_type: &str, choices: Vec<(String, String)>) -> Option<FieldKindDef> {
    Some(match field_type {
        "text" => FieldKindDef::Text,
        "textarea" => FieldKindDef::Textarea,
        "number" => FieldKindDef::Number,
        "email" => FieldKindDef::Email,
        "url" => FieldKindDef::Url,
        "password" => FieldKindDef::Password,
        "select" => FieldKindDef::Select(choices),
        "checkbox" => FieldKindDef::CheckboxList(choices),
        "radio" => FieldKindDef::Radio(choices),
        "true_false" => FieldKindDef::Checkbox,
        "date_picker" => FieldKindDef::Date,
        "date_time_picker" => FieldKindDef::DateTime,
        "color_picker" => FieldKindDef::Color,
        "image" => FieldKindDef::Image,
        "file" => FieldKindDef::File,
        "link" => FieldKindDef::Link,
        "wysiwyg" => FieldKindDef::Wysiwyg,
        "post_object" => FieldKindDef::PostObject,
        "relationship" => FieldKindDef::Relationship,
        "taxonomy" => FieldKindDef::Taxonomy,
        "user" => FieldKindDef::User,
        "gallery" => FieldKindDef::Gallery,
        // Its sub-fields are set by `FieldDef::with_sub_fields`, as a Repeater's are.
        "group" => FieldKindDef::Group(Vec::new()),
        // Its layouts are set by `FieldDef::with_layouts`.
        FLEXIBLE => FieldKindDef::FlexibleContent(Vec::new()),
        // Its keys are set on the field (`FieldDef::clone`), and its fields are resolved from them.
        CLONE => FieldKindDef::Clone(Vec::new()),
        "range" => FieldKindDef::Number,
        "button_group" => FieldKindDef::Radio(choices),
        "oembed" => FieldKindDef::Url,
        "time_picker" | "google_map" | "icon_picker" | "tab" | "accordion" | "message"
        | "separator" => FieldKindDef::Text,
        "page_link" => FieldKindDef::PostObject,
        // Its sub-fields are set by `FieldDef::with_sub_fields`.
        REPEATER => FieldKindDef::Repeater(Vec::new()),
        _ => return None,
    })
}

/// The ACF type of `field`, as its JSON writes it.
fn acf_type(field: &FieldDef) -> String {
    if let Some(Value::String(name)) = field.settings.get(F_ACF_TYPE) {
        return name.clone();
    }
    serde_json::to_value(field)
        .ok()
        .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

/// A summary of `group`'s location, as ACF's list shows it: "Post Type is Book or Page
/// Template is wide".
fn location_summary(group: &FieldGroupDef) -> String {
    let param = |p: LocationParam| {
        PARAMS
            .iter()
            .find(|(q, _)| *q == p)
            .map_or_else(|| p.as_str().to_owned(), |(_, l)| (*l).to_owned())
    };
    group
        .location
        .iter()
        .filter(|rules| !rules.is_empty())
        .map(|rules| {
            rules
                .iter()
                .map(|r| {
                    let op = match r.operator {
                        LocationOperator::Is => "is",
                        LocationOperator::IsNot => "is not",
                    };
                    format!("{} {op} {}", param(r.param), r.value)
                })
                .collect::<Vec<_>>()
                .join(" and ")
        })
        .collect::<Vec<_>>()
        .join(" or ")
}

/// The row of a layout of a flexible content field: its label, name, display and sub-fields.
fn layout_row_of(layout: &LayoutDef) -> Value {
    json!({
        L_LABEL: layout.label,
        L_NAME: layout.name,
        L_DISPLAY: layout.settings.get(L_DISPLAY).cloned().unwrap_or(Value::Null),
        F_SUB_FIELDS: layout.sub_fields.iter().map(field_row_of).collect::<Vec<_>>(),
    })
}

/// The row of a field in the editor: its settings, and its sub-fields, layouts and clone as rows.
fn field_row_of(f: &FieldDef) -> Value {
    let default = match &f.default_value {
        Value::Null => Value::Null,
        Value::String(s) => Value::String(s.clone()),
        other => Value::String(other.to_string()),
    };
    let placeholder = f
        .settings
        .get(F_PLACEHOLDER)
        .cloned()
        .unwrap_or(Value::Null);
    let sub_fields: Vec<Value> = f.sub_fields.iter().map(field_row_of).collect();
    let layouts: Vec<Value> = f.layouts.iter().map(layout_row_of).collect();
    let mut row = json!({
        F_LABEL: f.label,
        F_NAME: f.name,
        F_TYPE: acf_type(f),
        F_KEY: f.key,
        F_REQUIRED: f.required,
        F_DEFAULT: default,
        F_INSTRUCTIONS: f.instructions,
        F_CHOICES: kind_choices(&f.kind).map(choices_text),
        F_PLACEHOLDER: placeholder,
        F_SUB_FIELDS: sub_fields,
        F_LAYOUTS: layouts,
        F_CLONE: f.clone,
    });
    if let Value::Object(map) = &mut row {
        for setting in SETTINGS {
            let value = f.settings.get(setting.key).cloned().unwrap_or(Value::Null);
            map.insert(setting.field.to_owned(), value);
        }
    }
    row
}

/// Whether `path` is a clone's selector at any depth (`fields.clone`, `fields.sub_fields.clone`).
fn is_clone_path(path: &str) -> bool {
    path == F_CLONE || path.ends_with(&format!(".{F_CLONE}"))
}

/// A field group as ACF writes its JSON (the JSON sync's `acf-json/group_….json` and the export):
/// its key, title, fields (each with its ACF type and settings), location rules, position, order,
/// hide-on-screen items, active flag and description. The editor's own keys (its origin and
/// lock notices, and its list columns) are left out.
pub fn export_group_json(group: &FieldGroupDef) -> Value {
    let mut row = FieldGroupsData::row_of(group);
    for key in [
        LOCKED,
        LOCKED_NOTICE,
        COL_TITLE,
        COL_KEY,
        COL_LOCATION,
        COL_FIELDS,
        COL_ORIGIN,
    ] {
        row.remove(key);
    }
    // ACF's location is a list of rule lists (or), each a list of rules (and), as the editor's
    // rows nest them under `rules`.
    let location: Vec<Vec<Value>> = group
        .location
        .iter()
        .map(|rules| {
            rules
                .iter()
                .map(|r| json!({"param": r.param.as_str(), "operator": r.operator.as_str(), "value": r.value}))
                .collect()
        })
        .collect();
    row.insert(LOCATION.into(), json!(location));
    row.insert("active".into(), json!(group.active));
    Value::Object(row)
}

/// The field group ACF's JSON describes, read as the editor reads its form: the key is required,
/// the rest keeps ACF's rules (a field's type and settings, a location rule's values). An import
/// of a group that the admin already holds is the editor's save, so it replaces that group.
///
/// # Errors
///
/// A message when the JSON is not a field group, or a field or rule in it is not valid.
pub fn import_group_json(json: &Value) -> Result<FieldGroupDef, String> {
    let Value::Object(map) = json else {
        return Err("a field group is a JSON object".to_owned());
    };
    let key = map
        .get(KEY)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| "the field group has no key".to_owned())?;
    let title = map.get(TITLE).and_then(Value::as_str).unwrap_or_default();
    let base = FieldGroupDef::new(key, title);
    // The editor reads each `or` as `{rules: [...]}`; ACF writes the rule lists directly.
    let mut map = map.clone();
    if let Some(Value::Array(groups)) = map.get(LOCATION).cloned()
        && groups.iter().all(Value::is_array)
    {
        let editor: Vec<Value> = groups
            .into_iter()
            .map(|rules| json!({RULES: rules}))
            .collect();
        map.insert(LOCATION.into(), Value::Array(editor));
    }
    let mut group = FieldGroupsData::apply(base, &map).map_err(|e| format!("{e:?}"))?;
    if let Some(active) = map.get("active").and_then(Value::as_bool) {
        group.active = active;
    }
    Ok(group)
}

impl FieldGroupsData {
    /// The keys a clone can reuse: every field group in use, and each of its fields, labelled
    /// as ACF's select labels them.
    fn clone_options(&self) -> Vec<(String, String)> {
        let mut options = Vec::new();
        for group in self.managers.registry.all_field_groups() {
            let title = if group.title.is_empty() {
                group.key.clone()
            } else {
                group.title.clone()
            };
            options.push((group.key.clone(), format!("{title} (group)")));
            for f in &group.fields {
                let label = if f.label.is_empty() {
                    f.name.clone()
                } else {
                    f.label.clone()
                };
                options.push((f.key.clone(), format!("{title}: {label}")));
            }
        }
        options
    }

    /// The row of `group`.
    fn row_of(group: &FieldGroupDef) -> Row {
        let fields: Vec<Value> = group.fields.iter().map(field_row_of).collect();
        let location: Vec<Value> = group
            .location
            .iter()
            .map(|rules| {
                json!({
                    RULES: rules
                        .iter()
                        .map(|r| json!({
                            R_PARAM: r.param.as_str(),
                            R_OPERATOR: r.operator.as_str(),
                            R_VALUE: r.value,
                        }))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        let hide: Vec<&str> = group.hide_on_screen.iter().map(|h| h.as_str()).collect();
        let mut row = Row::new();
        row.insert(KEY.into(), json!(group.key));
        row.insert(LOCKED.into(), json!(group.is_locked()));
        row.insert(
            LOCKED_NOTICE.into(),
            json!(locked_notice("field group", &group.origin)),
        );
        row.insert(TITLE.into(), json!(group.title));
        row.insert(FIELDS.into(), Value::Array(fields));
        row.insert(LOCATION.into(), Value::Array(location));
        row.insert(POSITION.into(), json!(group.position.as_str()));
        row.insert(MENU_ORDER.into(), json!(group.menu_order));
        row.insert(HIDE_ON_SCREEN.into(), json!(hide));
        row.insert(DESCRIPTION.into(), json!(group.description));
        row.insert(COL_TITLE.into(), json!(group.title));
        row.insert(COL_KEY.into(), json!(group.key));
        row.insert(COL_LOCATION.into(), json!(location_summary(group)));
        row.insert(COL_FIELDS.into(), json!(group.fields.len()));
        row.insert(COL_ORIGIN.into(), json!(origin_label(&group.origin)));
        row
    }

    /// The field group with `key` as the manager shows it: the stored group's own rules, not
    /// the ones a post type's `field_groups` adds in the registry's view.
    fn group(&self, key: &str) -> Option<FieldGroupDef> {
        let mut group = self.managers.registry.field_group(key)?;
        if !group.is_locked()
            && let Some(own) = self.managers.registry.admin_field_group(key)
        {
            group.location = own.location;
        }
        Some(group)
    }

    fn rows(&self) -> Vec<Row> {
        self.managers
            .registry
            .all_field_groups()
            .iter()
            .filter_map(|g| self.group(&g.key))
            .map(|g| Self::row_of(&g))
            .collect()
    }

    /// `base` with the form's values in `input` (a value the form did not send is kept), or
    /// the form's refusal.
    fn apply(base: FieldGroupDef, input: &Row) -> Result<FieldGroupDef, ValidationError> {
        let mut group = base;
        if let Some(title) = text(input, TITLE) {
            group.title = title;
        }
        if let Some(rows) = list(input, FIELDS) {
            let mut previous: HashMap<String, FieldDef> = HashMap::new();
            fn index(fields: &[FieldDef], into: &mut HashMap<String, FieldDef>) {
                for f in fields {
                    into.insert(f.key.clone(), f.clone());
                    index(&f.sub_fields, into);
                    for layout in &f.layouts {
                        index(&layout.sub_fields, into);
                    }
                }
            }
            index(&group.fields, &mut previous);
            let mut fields = Vec::with_capacity(rows.len());
            for (index, row) in rows.iter().enumerate() {
                let empty = Map::new();
                let row = row.as_object().unwrap_or(&empty);
                fields.push(field_of(row, &previous).map_err(|message| {
                    ValidationError::with_messages([(
                        FIELDS,
                        format!("Field {}: {message}", index + 1),
                    )])
                })?);
            }
            group.fields = fields;
        }
        if let Some(groups) = list(input, LOCATION) {
            group.location = groups
                .iter()
                .filter_map(|g| g.get(RULES))
                .map(|rules| {
                    let rules = match rules {
                        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
                        other => other.clone(),
                    };
                    rules
                        .as_array()
                        .map(|rules| rules.iter().filter_map(rule_of).collect::<Vec<_>>())
                        .unwrap_or_default()
                })
                .filter(|rules| !rules.is_empty())
                .collect();
        }
        if let Some(position) = text(input, POSITION) {
            group.position = position.parse().unwrap_or_default();
        }
        if input.contains_key(MENU_ORDER) {
            group.menu_order = number(input, MENU_ORDER)
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(0);
        }
        if let Some(items) = list(input, HIDE_ON_SCREEN) {
            group.hide_on_screen = strings(&items)
                .iter()
                .filter_map(|h| h.parse().ok())
                .collect();
        }
        if let Some(description) = text(input, DESCRIPTION) {
            group.description = description;
        }
        Ok(group)
    }

    /// Stores `group` and serves it: the post type screens again, whose forms show its fields.
    async fn save(
        &self,
        db: &Database,
        group: FieldGroupDef,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let key = group.key.clone();
        match self
            .managers
            .registry
            .save_admin_definition(db, group)
            .await
        {
            Ok(()) => {}
            Err(RegistryError::Definition(e)) => return Ok(Err(refusal(&e))),
            Err(e) => return Err(registry_error(e)),
        }
        self.managers.sync();
        self.group(&key)
            .map(|g| Self::row_of(&g))
            .ok_or_else(not_found)
            .map(Ok)
    }

    async fn create_checked(
        &self,
        db: &Database,
        input: Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let mut base = FieldGroupDef::new(&format!("group_{}", super::unique_id()), "");
        base.origin = Origin::Admin;
        match Self::apply(base, &input) {
            Ok(group) => self.save(db, group).await,
            Err(refused) => Ok(Err(refused)),
        }
    }

    /// The choices of a rule's value for the parameter `param`.
    async fn values_for(&self, db: &Database, param: &str) -> Result<Vec<(String, String)>, Error> {
        let label = |name: &str, slug: &str| {
            if name.is_empty() {
                slug.to_owned()
            } else {
                name.to_owned()
            }
        };
        Ok(match param.parse::<LocationParam>() {
            Ok(LocationParam::PostType) => builtin_post_types()
                .into_iter()
                .chain(self.managers.registry.all_post_types())
                .map(|d| (d.slug.clone(), label(&d.labels.singular_name, &d.slug)))
                .collect(),
            Ok(LocationParam::PageTemplate | LocationParam::PostTemplate) => {
                std::iter::once(("default".to_owned(), "Default Template".to_owned()))
                    .chain(
                        self.managers
                            .resources
                            .page_templates()
                            .iter()
                            .map(|t| (t.name.clone(), t.title.clone())),
                    )
                    .collect()
            }
            Ok(LocationParam::Taxonomy) => {
                let mut values = vec![
                    ("all".to_owned(), "All".to_owned()),
                    ("category".to_owned(), "Categories".to_owned()),
                    ("post_tag".to_owned(), "Tags".to_owned()),
                ];
                values.extend(
                    self.managers
                        .registry
                        .all_taxonomies()
                        .into_iter()
                        .map(|d| (d.slug.clone(), label(&d.labels.name, &d.slug))),
                );
                values
            }
            // ACF's `ACF_Location_Post_Status::get_values`: WordPress's statuses, with their
            // labels (`register_post_status` in `create_initial_post_types`).
            Ok(LocationParam::PostStatus) => [
                ("publish", "Published"),
                ("future", "Scheduled"),
                ("draft", "Draft"),
                ("pending", "Pending"),
                ("private", "Private"),
                ("trash", "Trash"),
            ]
            .iter()
            .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
            .collect(),
            Ok(LocationParam::UserRole | LocationParam::CurrentUserRole) => {
                role_choices(db).await?
            }
            _ => Vec::new(),
        })
    }
}

/// The field of a field row, keeping the settings of the field with the same key in
/// `previous` (an import's `return_format`, ...), or why it is refused.
fn field_of(
    row: &Map<String, Value>,
    previous: &HashMap<String, FieldDef>,
) -> Result<FieldDef, String> {
    field_at(row, previous, 0)
}

/// The rows of `key` in `row`: a list, or the JSON text of one.
fn rows_of(row: &Map<String, Value>, key: &str) -> Vec<Value> {
    match row.get(key) {
        Some(Value::Array(rows)) => rows.clone(),
        // The nested rows may arrive as the JSON text of the list.
        Some(Value::String(text)) if !text.trim().is_empty() => {
            serde_json::from_str::<Vec<Value>>(text).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// The sub-fields `rows` make, one level below a field at `depth` (`depth` is the sub-fields'
/// level). A field at the deepest level has none.
fn sub_fields_of(
    rows: &[Value],
    previous: &HashMap<String, FieldDef>,
    depth: usize,
) -> Result<Vec<FieldDef>, String> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    if depth > MAX_FIELD_DEPTH {
        return Err(format!(
            "a field nested this deep cannot have sub fields: rows nest at most {MAX_FIELD_DEPTH} levels below the top."
        ));
    }
    let mut subs = Vec::with_capacity(rows.len());
    for (index, sub) in rows.iter().enumerate() {
        let empty = Map::new();
        let sub = sub.as_object().unwrap_or(&empty);
        subs.push(
            field_at(sub, previous, depth)
                .map_err(|message| format!("sub field {}: {message}", index + 1))?,
        );
    }
    Ok(subs)
}

/// The field of a field row at `depth` (0 for the group's own fields), see [`field_of`].
fn field_at(
    row: &Map<String, Value>,
    previous: &HashMap<String, FieldDef>,
    depth: usize,
) -> Result<FieldDef, String> {
    let get = |key: &str| match row.get(key) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let field_type = get(F_TYPE);
    if depth >= MAX_FIELD_DEPTH && CONTAINER_TYPES.contains(&field_type.as_str()) {
        return Err(format!(
            "a field nested this deep cannot be a {field_type}: rows nest at most {MAX_FIELD_DEPTH} levels below the top."
        ));
    }
    let kind = kind_of(&field_type, parse_choices(&get(F_CHOICES)))
        .ok_or_else(|| format!("the field type \u{201c}{field_type}\u{201d} is not offered."))?;
    let mut key = get(F_KEY);
    if key.is_empty() {
        key = format!("field_{}", super::unique_id());
    }
    let mut field = FieldDef::new(&key, &get(F_NAME), &get(F_LABEL), kind);
    let sub_rows = rows_of(row, F_SUB_FIELDS);
    if field_type == REPEATER || field_type == GROUP {
        field = field.with_sub_fields(sub_fields_of(&sub_rows, previous, depth + 1)?);
    } else if !sub_rows.is_empty() {
        return Err("sub fields are only for a Repeater or a Group field.".to_owned());
    }
    if field_type == FLEXIBLE {
        let old_layouts = previous
            .get(&key)
            .map(|old| old.layouts.clone())
            .unwrap_or_default();
        let mut layouts = Vec::new();
        for (index, layout) in rows_of(row, F_LAYOUTS).iter().enumerate() {
            let empty = Map::new();
            let layout = layout.as_object().unwrap_or(&empty);
            let text = |name: &str| match layout.get(name) {
                Some(Value::String(s)) => s.trim().to_owned(),
                _ => String::new(),
            };
            let name = text(L_NAME);
            let label = text(L_LABEL);
            if name.is_empty() {
                return Err(format!("layout {}: a layout needs a name.", index + 1));
            }
            // A layout keeps its key when its name is kept, as a field keeps its key.
            let layout_key = old_layouts
                .iter()
                .find(|old| old.name == name)
                .map(|old| old.key.clone())
                .unwrap_or_else(|| format!("layout_{}", super::unique_id()));
            let subs = sub_fields_of(&rows_of(layout, F_SUB_FIELDS), previous, depth + 1)
                .map_err(|message| format!("layout {}: {message}", index + 1))?;
            let mut settings = Map::new();
            let display = text(L_DISPLAY);
            if !display.is_empty() {
                settings.insert(L_DISPLAY.to_owned(), Value::String(display));
            }
            layouts.push(LayoutDef {
                key: layout_key,
                name,
                label,
                sub_fields: subs,
                settings,
            });
        }
        field = field.with_layouts(layouts);
    }
    if field_type == CLONE {
        field.clone = match row.get(F_CLONE) {
            Some(Value::Array(keys)) => strings(keys),
            Some(Value::String(text)) if !text.trim().is_empty() => {
                serde_json::from_str::<Vec<String>>(text).unwrap_or_default()
            }
            _ => Vec::new(),
        };
    }
    field.required = matches!(row.get(F_REQUIRED), Some(Value::Bool(true)));
    field.instructions = get(F_INSTRUCTIONS);
    let default = get(F_DEFAULT);
    field.default_value = if default.is_empty() {
        Value::Null
    } else {
        Value::String(default)
    };
    if let Some(old) = previous.get(&key) {
        field.settings = old.settings.clone();
    }
    match get(F_PLACEHOLDER) {
        placeholder if placeholder.is_empty() => {
            field.settings.remove(F_PLACEHOLDER);
        }
        placeholder => {
            field
                .settings
                .insert(F_PLACEHOLDER.to_owned(), Value::String(placeholder));
        }
    }
    for setting in SETTINGS {
        // The row names a setting by its editor field, or by its ACF key for an import (ACF's
        // `return_format` is one of several editor fields). A setting the row does not send (its
        // type does not show it) keeps its stored value.
        let Some(source) = [setting.field, setting.key]
            .into_iter()
            .find(|name| row.contains_key(*name))
        else {
            continue;
        };
        match setting.control {
            Control::Checkbox => {
                if matches!(row.get(source), Some(Value::Bool(true))) {
                    field
                        .settings
                        .insert(setting.key.to_owned(), Value::Bool(true));
                } else {
                    field.settings.remove(setting.key);
                }
            }
            Control::Text | Control::Select(_) => match get(source) {
                text if text.is_empty() => {
                    field.settings.remove(setting.key);
                }
                text => {
                    field
                        .settings
                        .insert(setting.key.to_owned(), Value::String(text));
                }
            },
        }
    }
    if MAPPED_TYPES.contains(&field_type.as_str()) {
        field
            .settings
            .insert(F_ACF_TYPE.to_owned(), Value::String(field_type));
    } else {
        field.settings.remove(F_ACF_TYPE);
    }
    Ok(field)
}

/// The location rule of a rule row, or `None` when it is incomplete.
fn rule_of(row: &Value) -> Option<LocationRule> {
    let get = |key: &str| row.get(key).and_then(Value::as_str).map(str::trim);
    Some(LocationRule {
        param: get(R_PARAM)?.parse().ok()?,
        operator: get(R_OPERATOR)
            .and_then(|o| o.parse().ok())
            .unwrap_or(LocationOperator::Is),
        value: get(R_VALUE).filter(|v| !v.is_empty())?.to_owned(),
    })
}

/// The form's message for a refused group, under the field it is about.
fn refusal(e: &DefinitionError) -> ValidationError {
    let field = match e {
        DefinitionError::MissingTitle(_) => TITLE,
        DefinitionError::TooLarge { what, .. } if what.contains("title") => TITLE,
        DefinitionError::TooLarge { what, .. } if what.contains("description") => DESCRIPTION,
        DefinitionError::TooLarge { what, .. } if what.contains("location") => LOCATION,
        _ => FIELDS,
    };
    ValidationError::with_messages([(field, definition_message(e))])
}

impl RuntimeData for FieldGroupsData {
    fn list<'a>(&'a self, _db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            Ok(page_of(
                self.rows(),
                query,
                &[COL_TITLE, COL_KEY],
                COL_TITLE,
            ))
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        // The records are addressed by their key, never by a number.
        let _ = (db, id);
        Box::pin(async { Ok(None) })
    }

    fn find_by_key_for<'a>(
        &'a self,
        _db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move { Ok(self.group(key).map(|g| Self::row_of(&g))) })
    }

    fn create<'a>(&'a self, db: &'a Database, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            match self.create_checked(db, input).await? {
                Ok(row) => Ok(row),
                Err(e) => Err(super::super::settings::refused_save(&format!("{e:?}"))),
            }
        })
    }

    fn try_create_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(self.create_checked(db, input))
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, input: Row) -> RuntimeFuture<'a, Row> {
        let _ = (db, id, input);
        Box::pin(async { Err(not_found()) })
    }

    fn try_update_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(async move {
            let Some(group) = self.group(key) else {
                return Err(not_found());
            };
            if group.is_locked() {
                return Ok(Err(refusal(&DefinitionError::Locked(group.origin.clone()))));
            }
            match Self::apply(group, &input) {
                Ok(group) => self.save(db, group).await,
                Err(refused) => Ok(Err(refused)),
            }
        })
    }

    fn delete<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, u64> {
        let _ = (db, id);
        Box::pin(async { Ok(0) })
    }

    fn delete_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, u64> {
        Box::pin(async move {
            let deleted = self
                .managers
                .registry
                .delete_admin_definition(db, DefinitionKind::FieldGroup, key)
                .await
                .map_err(registry_error)?;
            self.managers.sync();
            Ok(u64::from(deleted))
        })
    }

    fn options_with<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        field: &'a str,
        state: &'a Row,
    ) -> RuntimeFuture<'a, Vec<(String, String)>> {
        Box::pin(async move {
            if is_clone_path(field) {
                return Ok(self.clone_options());
            }
            if field != RULE_VALUE_PATH {
                return Ok(Vec::new());
            }
            let param = state.get(R_PARAM).and_then(Value::as_str).unwrap_or("");
            self.values_for(db, param).await
        })
    }

    /// The limits of [`FIELD_GROUP_RULES`], before the save: a value past them shows its message on
    /// its field, with 422, where it was dropped before.
    fn validate_form(
        &self,
        form: &ignite_core::FormInput,
        _operation: ignite_core::Operation,
    ) -> ignite_core::FieldErrors {
        crate::admin::field_checks::refusals(&FIELD_GROUP_RULES, form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_read_and_write_as_acfs_choices_box() {
        let choices = parse_choices("red : Red\n\n green \nblue:Blue sky");
        assert_eq!(
            choices,
            vec![
                ("red".to_owned(), "Red".to_owned()),
                ("green".to_owned(), "green".to_owned()),
                ("blue".to_owned(), "Blue sky".to_owned()),
            ]
        );
        assert_eq!(choices_text(&choices), "red : Red\ngreen\nblue : Blue sky");
    }

    #[test]
    fn a_field_row_makes_a_field_and_keeps_its_other_settings() {
        let mut old = FieldDef::new("field_abc", "colour", "Colour", FieldKindDef::Text);
        old.settings
            .insert("return_format".to_owned(), Value::from("value"));
        let previous = HashMap::from([("field_abc".to_owned(), old)]);
        let row = json!({
            "label": "Colour", "name": "colour", "type": "select", "key": "field_abc",
            "required": true, "choices": "red : Red\nblue : Blue", "placeholder": "Pick",
        });
        let field = field_of(row.as_object().unwrap(), &previous).unwrap();
        assert_eq!(
            field.kind,
            FieldKindDef::Select(vec![
                ("red".to_owned(), "Red".to_owned()),
                ("blue".to_owned(), "Blue".to_owned()),
            ])
        );
        assert!(field.required);
        assert_eq!(field.settings["return_format"], "value");
        assert_eq!(field.settings["placeholder"], "Pick");

        let new = json!({"label": "Venue", "name": "venue", "type": "text"});
        let field = field_of(new.as_object().unwrap(), &HashMap::new()).unwrap();
        assert!(
            field.key.starts_with("field_") && field.key.len() == 19,
            "{}",
            field.key
        );
        let bad = json!({"label": "X", "name": "x", "type": "not_an_acf_type"});
        assert!(field_of(bad.as_object().unwrap(), &HashMap::new()).is_err());
    }

    #[test]
    fn a_repeater_row_makes_a_repeater_with_its_sub_fields() {
        let row = json!({
            "label": "Tracks", "name": "tracks", "type": "repeater", "key": "field_tracks",
            "sub_fields": [
                {"label": "Title", "name": "title", "type": "text", "required": true},
                {"label": "Length", "name": "length", "type": "number"},
            ],
        });
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(acf_type(&field), "repeater");
        assert_eq!(field.sub_fields.len(), 2);
        assert!(field.sub_fields[0].required);
        let FieldKindDef::Repeater(inner) = &field.kind else {
            panic!("a repeater: {:?}", field.kind);
        };
        assert_eq!(
            inner.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["title", "length"]
        );
        // The editor shows the saved field as the row it was made from.
        let again = field_row_of(&field);
        assert_eq!(again["type"], "repeater");
        assert_eq!(again["sub_fields"][1]["name"], "length");
        assert_eq!(again["sub_fields"][1]["type"], "number");
        // A group with it is a valid definition.
        let mut group = FieldGroupDef::new("group_a", "A");
        group.fields = vec![field];
        group
            .validate()
            .expect("a repeater field is a valid definition");
    }

    #[test]
    fn a_repeater_in_a_repeater_is_kept_and_stray_sub_fields_are_refused() {
        let nested = json!({
            "label": "A", "name": "a", "type": "repeater",
            "sub_fields": [{"label": "B", "name": "b", "type": "repeater"}],
        });
        let field = field_of(nested.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.sub_fields[0].sub_fields.len(), 0);
        assert_eq!(acf_type(&field.sub_fields[0]), "repeater");
        let stray = json!({
            "label": "A", "name": "a", "type": "text",
            "sub_fields": [{"label": "B", "name": "b", "type": "text"}],
        });
        let refused = field_of(stray.as_object().unwrap(), &HashMap::new()).unwrap_err();
        assert!(refused.contains("only for a Repeater"), "{refused}");
    }

    #[test]
    fn the_editor_offers_the_acf_types_the_kinds_can_store() {
        for expected in [
            ("range", "Range"),
            ("button_group", "Button Group"),
            ("oembed", "oEmbed"),
            ("time_picker", "Time Picker"),
            ("page_link", "Page Link"),
            ("google_map", "Google Map"),
            ("icon_picker", "Icon Picker"),
            ("gallery", "Gallery"),
        ] {
            assert!(PHASE_ONE_TYPES.contains(&expected), "{expected:?}");
        }
    }

    #[test]
    fn a_range_row_is_a_number_that_keeps_its_min_max_and_step() {
        let row = json!({"label": "Stars", "name": "stars", "type": "range",
            "min": "0", "max": "5", "step": "1"});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Number);
        assert_eq!(field.settings["min"], "0");
        assert_eq!(field.settings["max"], "5");
        assert_eq!(field.settings["step"], "1");
        assert_eq!(acf_type(&field), "range", "the type reads back as ACF's");
        let shown = field_row_of(&field);
        assert_eq!(shown["type"], "range");
        assert_eq!(shown["min"], "0");
        assert_eq!(shown["step"], "1");
    }

    #[test]
    fn a_page_link_row_is_a_post_object_with_its_post_type_and_multiple() {
        let row = json!({"label": "Related", "name": "related", "type": "page_link",
            "post_type": "book", "multiple": true});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::PostObject);
        assert_eq!(field.settings["post_type"], "book");
        assert_eq!(field.settings["multiple"], true);
        assert_eq!(acf_type(&field), "page_link");
        let off = json!({"label": "Related", "name": "related", "type": "page_link"});
        let field = field_of(off.as_object().unwrap(), &HashMap::new()).unwrap();
        assert!(
            !field.settings.contains_key("multiple"),
            "an unchecked box is not kept"
        );
    }

    #[test]
    fn a_button_group_row_is_a_radio_with_its_choices() {
        let row = json!({"label": "Size", "name": "size", "type": "button_group",
            "choices": "s : Small\nl : Large"});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(
            field.kind,
            FieldKindDef::Radio(vec![
                ("s".to_owned(), "Small".to_owned()),
                ("l".to_owned(), "Large".to_owned()),
            ])
        );
        assert_eq!(acf_type(&field), "button_group");
        assert_eq!(field_row_of(&field)["choices"], "s : Small\nl : Large");
    }

    #[test]
    fn the_text_and_url_mapped_types_keep_their_own_settings() {
        let time = json!({"label": "Start", "name": "start", "type": "time_picker",
            "display_format": "H:i", "return_format": "H:i:s"});
        let field = field_of(time.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Text);
        assert_eq!(field.settings["display_format"], "H:i");
        assert_eq!(acf_type(&field), "time_picker");

        let embed = json!({"label": "Video", "name": "video", "type": "oembed",
            "width": "640", "height": "360"});
        let field = field_of(embed.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Url);
        assert_eq!(field.settings["width"], "640");
        assert_eq!(acf_type(&field), "oembed");

        let map = json!({"label": "Place", "name": "place", "type": "google_map",
            "center_lat": "51.5", "center_lng": "-0.1", "zoom": "8", "height": "400"});
        let field = field_of(map.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Text);
        assert_eq!(field.settings["zoom"], "8");
        assert_eq!(acf_type(&field), "google_map");

        let icon = json!({"label": "Icon", "name": "icon", "type": "icon_picker",
            "tabs": "dashicons", "return_format": "string"});
        let field = field_of(icon.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Text);
        assert_eq!(field.settings["tabs"], "dashicons");
        assert_eq!(acf_type(&field), "icon_picker");
    }

    #[test]
    fn a_gallery_row_is_a_gallery_with_its_return_format() {
        let row = json!({"label": "Photos", "name": "photos", "type": "gallery",
            "return_format": "url", "min": "1", "max": "9"});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.kind, FieldKindDef::Gallery);
        assert_eq!(field.settings["return_format"], "url");
        assert_eq!(field.settings["max"], "9");
        let unknown = json!({"label": "X", "name": "x", "type": "not_an_acf_type"});
        assert!(field_of(unknown.as_object().unwrap(), &HashMap::new()).is_err());
    }

    #[test]
    fn the_return_format_is_a_select_of_the_options_acf_offers_for_each_type() {
        // ACF's return formats: a select of the values its type returns, not free text (gap 7).
        let cases: [(&str, &[&str]); 9] = [
            ("select", &["value", "label", "array"]),
            ("image", &["array", "url", "id"]),
            ("file", &["array", "url", "id"]),
            ("gallery", &["array", "url", "id"]),
            ("link", &["array", "url"]),
            ("post_object", &["object", "id"]),
            ("relationship", &["object", "id"]),
            ("taxonomy", &["id", "object"]),
            ("user", &["array", "id"]),
        ];
        for (acf_type, values) in cases {
            let setting = return_format_setting(acf_type)
                .unwrap_or_else(|| panic!("{acf_type} has a return format"));
            assert_eq!(setting.key, "return_format", "{acf_type}");
            let Control::Select(choices) = setting.control else {
                panic!("{acf_type}'s return format is not a select");
            };
            let got: Vec<&str> = choices.iter().map(|(value, _)| *value).collect();
            assert_eq!(got, values, "{acf_type}");
        }
        // A date picker offers ACF's date formats, and a text field has no return format.
        let Control::Select(dates) = return_format_setting("date_picker").unwrap().control else {
            panic!("the date picker's return format is not a select");
        };
        assert!(dates.iter().any(|(value, _)| *value == "Y-m-d"));
        assert!(return_format_setting("text").is_none());
    }

    #[test]
    fn a_layout_only_row_is_a_field_that_stores_nothing_and_reads_back_as_its_type() {
        for name in ["tab", "accordion", "message", "separator"] {
            let row = json!({"label": "Section", "name": "section", "type": name});
            let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
            assert!(field.is_layout_only(), "{name}");
            assert_eq!(acf_type(&field), name);
            assert_eq!(field_row_of(&field)["type"], name);
        }
        let text = json!({"label": "Name", "name": "name", "type": "text"});
        let field = field_of(text.as_object().unwrap(), &HashMap::new()).unwrap();
        assert!(!field.is_layout_only());
        assert!(PHASE_ONE_TYPES.contains(&("tab", "Tab")));
        assert!(PHASE_ONE_TYPES.contains(&("separator", "Separator")));
    }

    #[test]
    fn a_group_row_is_a_group_with_its_sub_fields() {
        let row = json!({"label": "Address", "name": "address", "type": "group",
        "sub_fields": [
            {"label": "City", "name": "city", "type": "text"},
            {"label": "Zip", "name": "zip", "type": "text", "required": true},
        ]});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(field.sub_fields.len(), 2);
        assert_eq!(field.sub_fields[0].name, "city");
        assert!(matches!(field.kind, FieldKindDef::Group(ref fields) if fields.len() == 2));
        assert_eq!(acf_type(&field), "group");
        let shown = field_row_of(&field);
        assert_eq!(shown["type"], "group");
        assert_eq!(shown["sub_fields"][1]["name"], "zip");
        assert!(PHASE_ONE_TYPES.contains(&("group", "Group")));
    }

    #[test]
    fn a_flexible_content_row_makes_its_layouts_with_their_sub_fields() {
        let row = json!({"label": "Content", "name": "content", "type": "flexible_content",
        "key": "field_content", "layouts": [
            {"label": "Text", "name": "text", "key": "layout_text",
             "sub_fields": [{"label": "Body", "name": "body", "type": "textarea"}]},
            {"label": "Photo", "name": "photo", "display": "row",
             "sub_fields": [{"label": "Image", "name": "image", "type": "image"}]},
        ]});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(acf_type(&field), "flexible_content");
        let FieldKindDef::FlexibleContent(blocks) = &field.kind else {
            panic!("a flexible content: {:?}", field.kind);
        };
        assert_eq!(
            blocks.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
            ["text", "photo"]
        );
        assert_eq!(field.layouts.len(), 2);
        assert_eq!(field.layouts[0].sub_fields[0].name, "body");
        assert_eq!(field.layouts[1].settings["display"], "row");
        let again = field_row_of(&field);
        assert_eq!(again["type"], "flexible_content");
        assert_eq!(again["layouts"][0]["name"], "text");
        assert_eq!(again["layouts"][0]["sub_fields"][0]["type"], "textarea");
        assert_eq!(again["layouts"][1]["display"], "row");
        assert!(PHASE_ONE_TYPES.contains(&("flexible_content", "Flexible Content")));
    }

    #[test]
    fn a_clone_row_reuses_the_keys_it_is_given() {
        let row = json!({"label": "Address", "name": "address", "type": "clone",
            "clone": ["group_address", "field_zip"], "display": "group"});
        let field = field_of(row.as_object().unwrap(), &HashMap::new()).unwrap();
        assert_eq!(acf_type(&field), "clone");
        assert!(matches!(field.kind, FieldKindDef::Clone(_)));
        assert_eq!(field.clone, ["group_address", "field_zip"]);
        assert_eq!(field.settings["display"], "group");
        let again = field_row_of(&field);
        assert_eq!(again["type"], "clone");
        assert_eq!(again["clone"], json!(["group_address", "field_zip"]));
        assert_eq!(again["display"], "group");
        assert!(PHASE_ONE_TYPES.contains(&("clone", "Clone")));
    }

    #[test]
    fn rows_nest_two_levels_below_the_top_and_no_deeper() {
        let ok = json!({"label": "A", "name": "a", "type": "repeater", "sub_fields": [
            {"label": "B", "name": "b", "type": "repeater", "sub_fields": [
                {"label": "C", "name": "c", "type": "text"}]}]});
        assert!(field_of(ok.as_object().unwrap(), &HashMap::new()).is_ok());
        let deep = json!({"label": "A", "name": "a", "type": "repeater", "sub_fields": [
            {"label": "B", "name": "b", "type": "repeater", "sub_fields": [
                {"label": "C", "name": "c", "type": "repeater", "sub_fields": [
                    {"label": "D", "name": "d", "type": "text"}]}]}]});
        let refused = field_of(deep.as_object().unwrap(), &HashMap::new()).unwrap_err();
        assert!(refused.contains("nested"), "{refused}");
    }

    #[test]
    fn the_deepest_rows_offer_no_container_types() {
        let offered = |depth| types_at(depth).iter().map(|(v, _)| *v).collect::<Vec<_>>();
        assert!(offered(0).contains(&"repeater"));
        assert!(offered(0).contains(&"flexible_content"));
        assert!(!offered(MAX_FIELD_DEPTH).contains(&"repeater"));
        assert!(!offered(MAX_FIELD_DEPTH).contains(&"clone"));
        assert!(offered(MAX_FIELD_DEPTH).contains(&"text"));
    }

    #[test]
    fn each_type_shows_its_own_settings() {
        let shown = |t| settings_for(t);
        assert!(shown("range").contains(&"step"));
        assert!(shown("range").contains(&"prepend"));
        assert!(!shown("range").contains(&"allow_custom"));
        assert!(shown("checkbox").contains(&"allow_custom"));
        assert!(shown("checkbox").contains(&"layout"));
        assert!(shown("text").contains(&"prepend"));
        assert!(!shown("text").contains(&"min"));
        assert!(shown("flexible_content").contains(&"button_label"));
        assert!(shown("clone").contains(&"display"));
    }

    #[test]
    fn the_types_offered_include_the_repeater() {
        assert!(PHASE_ONE_TYPES.contains(&("repeater", "Repeater")));
    }

    #[test]
    fn the_location_summary_reads_as_acfs() {
        let mut group = FieldGroupDef::new("group_a", "A");
        let rule = |param, value: &str| LocationRule {
            param,
            operator: LocationOperator::Is,
            value: value.to_owned(),
        };
        group.location = vec![
            vec![rule(LocationParam::PostType, "book")],
            vec![rule(LocationParam::PageTemplate, "wide")],
        ];
        assert_eq!(
            location_summary(&group),
            "Post Type is book or Page Template is wide"
        );
    }
}
