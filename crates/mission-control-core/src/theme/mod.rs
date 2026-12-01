//! Themes: which template renders a request, and the theme that has it; the theme's navigation
//! menus and widget areas, stored as WordPress stores them.
//!
//! ```ignore
//! use mission_control_core::theme::{load_theme, templates_for};
//!
//! let theme = load_theme(Path::new("themes/orbit-one"))?;
//! // `single-post-hello-world`, `single-post`, `single`, `singular`, `index`
//! let candidates = templates_for(&resolved, None);
//! let found = theme.locate_template(&candidates).expect("every theme has an index");
//! let html = propel_runtime::render(&theme.loader(), &found.view, &context)?;
//! ```

mod contract;
mod global_styles;
mod hierarchy;
mod loader;
mod manifest;
mod menus;
mod request;
mod widgets;

pub use contract::{ContractViolation, check_contract};
pub use global_styles::{
    MAX_THEME_JSON_BYTES, THEME_JSON, font_faces, global_stylesheet, theme_json,
};
pub(crate) use hierarchy::page_template_name;
pub use hierarchy::templates_for;
pub use loader::{
    LocatedTemplate, Theme, ThemeError, ThemeLoader, load_theme, page_template_header,
};
pub(crate) use manifest::describe as describe_toml_error;
pub use manifest::{
    MANIFEST_FILE, MAX_AREA_ID, MAX_MANIFEST_BYTES, MAX_TEMPLATE_NAME, Manifest, MenuLocation,
    PageTemplate, Sidebar, Support, ThemeImageSize,
};
pub use menus::{
    MAX_MENU_DEPTH, MAX_MENU_ITEMS, MenuError, MenuItemInput, MenuItemObject, MenuLocationChanges,
    NAV_MENU_ITEM, NAV_MENU_LOCATIONS, NAV_MENU_OPTIONS, NavMenu, NavMenuItem, NewMenuItem,
    StoredMenuItem, add_menu_item, auto_add_menus, create_nav_menu, delete_nav_menu, get_nav_menu,
    menu_items, menu_locations, nav_menu, rename_nav_menu, save_menu_items, save_nav_menu,
    save_nav_menu_with, set_menu_location, theme_menus, theme_mods_option,
};
pub(crate) use menus::{auto_add_page_in, safe_url};
pub use request::PageRequest;
pub(crate) use widgets::set_inactive_widgets;
pub use widgets::{
    INACTIVE_AREA, MAX_RECENT_POSTS, RESERVED_AREAS, SIDEBARS_WIDGETS, SidebarView, WIDGET_TYPES,
    WidgetError, WidgetView, delete_widget, move_orphaned_widgets, save_widget,
    set_sidebar_widgets, sidebars_widgets, split_widget_id, theme_sidebars, widget_instance,
};
