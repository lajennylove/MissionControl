//! The admin's hooks: `mc_admin_init`, `mc_admin_menu` and `mc_add_meta_boxes`.
//!
//! WordPress's `add_menu_page` and `add_meta_box` are function calls inside a hook; here the
//! hook's payload is a collector with the same two operations, and the code that builds the
//! screen asks for the result ([`collect_admin_menu`], [`collect_meta_boxes`]). A meta box lists
//! its fields as data (post meta key, label, kind) so the admin renders them with its own form
//! components, the way a Filament resource declares a form schema instead of printing HTML.
//! This is what the SEO fields of the post, page and custom post type editors use.

use std::sync::{Arc, Mutex};

use super::Hooks;
use super::names::{MC_ADD_META_BOXES, MC_ADMIN_MENU};

/// `admin_init`'s argument: the admin request that is starting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminInit {
    /// The request's path under the admin (`/mc-admin/post/12`).
    pub path: String,
}

/// One admin menu entry (`add_menu_page` and `add_submenu_page`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuPage {
    /// The page's slug, unique in the menu (`menu_slug`).
    pub slug: String,
    /// The page's heading (`page_title`).
    pub page_title: String,
    /// The label in the menu (`menu_title`).
    pub menu_title: String,
    /// The capability a user needs to see it (`edit_posts`, `manage_options`).
    pub capability: String,
    /// The slug of the page it is nested under; `None` for a top-level entry.
    pub parent: Option<String>,
}

/// `admin_menu`'s argument: where callbacks add menu pages.
#[derive(Clone, Debug, Default)]
pub struct AdminMenu(Arc<Mutex<Vec<MenuPage>>>);

impl AdminMenu {
    /// `add_menu_page( $page_title, $menu_title, $capability, $menu_slug )`
    /// (`wp-admin/includes/plugin.php:1398`): a top-level entry. The callback, icon and position
    /// of WordPress are left out: the admin renders the page itself.
    pub fn add_menu_page(
        &self,
        page_title: &str,
        menu_title: &str,
        capability: &str,
        menu_slug: &str,
    ) {
        self.add_page(MenuPage {
            slug: menu_slug.to_owned(),
            page_title: page_title.to_owned(),
            menu_title: menu_title.to_owned(),
            capability: capability.to_owned(),
            parent: None,
        });
    }

    /// `add_submenu_page( $parent_slug, $page_title, $menu_title, $capability, $menu_slug )`
    /// (`wp-admin/includes/plugin.php:1493`).
    pub fn add_submenu_page(
        &self,
        parent_slug: &str,
        page_title: &str,
        menu_title: &str,
        capability: &str,
        menu_slug: &str,
    ) {
        self.add_page(MenuPage {
            slug: menu_slug.to_owned(),
            page_title: page_title.to_owned(),
            menu_title: menu_title.to_owned(),
            capability: capability.to_owned(),
            parent: Some(parent_slug.to_owned()),
        });
    }

    /// Adds a page. A page whose slug is already there is ignored, as WordPress keeps the first.
    pub fn add_page(&self, page: MenuPage) {
        let mut pages = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !pages.iter().any(|p| p.slug == page.slug) {
            pages.push(page);
        }
    }

    fn pages(&self) -> Vec<MenuPage> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Fires `mc_admin_menu` and returns the pages the callbacks added.
pub async fn collect_admin_menu(hooks: &Hooks) -> Vec<MenuPage> {
    let menu = AdminMenu::default();
    hooks.mc_do_action(MC_ADMIN_MENU, menu.clone()).await;
    menu.pages()
}

/// Which column of the editor a box sits in (`$context` of `add_meta_box`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxContext {
    /// The main column, under the content.
    Normal,
    /// The sidebar.
    Side,
    /// Under the main column, after `Normal` (`advanced`).
    Advanced,
}

/// How a field is edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// One line of text.
    Text,
    /// Several lines of text.
    Textarea,
    /// A checkbox that stores `1` when on.
    Checkbox,
    /// A select with these `(value, label)` options.
    Select(Vec<(String, String)>),
}

/// One field of a meta box, stored as post meta under `key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaField {
    /// The post meta key (`_seo_title`).
    pub key: String,
    /// The label.
    pub label: String,
    /// How it is edited.
    pub kind: FieldKind,
    /// Help text under the field; may be empty.
    pub help: String,
}

/// One box in an editor (`add_meta_box`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaBox {
    /// The box's id, unique per editor.
    pub id: String,
    /// Its heading.
    pub title: String,
    /// Where it sits.
    pub context: BoxContext,
    /// Lower comes first within a context; the default is 10 (`$priority`'s `default`).
    pub priority: i32,
    /// Its fields.
    pub fields: Vec<MetaField>,
}

/// `add_meta_boxes`'s argument: which editor opens, and where callbacks add boxes.
#[derive(Clone, Debug)]
pub struct MetaBoxes {
    /// The post type being edited (the `add_meta_boxes_{post_type}` of WordPress, as a field).
    pub post_type: String,
    /// The post's id; `None` on the New screen.
    pub post_id: Option<i64>,
    boxes: Arc<Mutex<Vec<MetaBox>>>,
}

impl MetaBoxes {
    /// `add_meta_box( $id, $title, $callback, $screen, $context, $priority )`
    /// (`wp-admin/includes/template.php:1082`), with the box's fields in place of the callback
    /// that prints them, and the screen being this editor's post type. `priority` is
    /// WordPress's `high` (5), `default` (10) or `low` (15) as a number.
    pub fn add_meta_box(
        &self,
        id: &str,
        title: &str,
        fields: Vec<MetaField>,
        context: BoxContext,
        priority: i32,
    ) {
        self.add(MetaBox {
            id: id.to_owned(),
            title: title.to_owned(),
            context,
            priority,
            fields,
        });
    }

    /// Adds a box. One with an id already there replaces it, as `add_meta_box` does.
    pub fn add(&self, new: MetaBox) {
        let mut boxes = self.boxes.lock().unwrap_or_else(|e| e.into_inner());
        match boxes.iter_mut().find(|b| b.id == new.id) {
            Some(existing) => *existing = new,
            None => boxes.push(new),
        }
    }
}

/// Fires `mc_add_meta_boxes` for an editor and returns the boxes the callbacks added, ordered
/// by priority (equal priorities keep the order they were added in).
pub async fn collect_meta_boxes(
    hooks: &Hooks,
    post_type: &str,
    post_id: Option<i64>,
) -> Vec<MetaBox> {
    let boxes = MetaBoxes {
        post_type: post_type.to_owned(),
        post_id,
        boxes: Arc::default(),
    };
    hooks.mc_do_action(MC_ADD_META_BOXES, boxes.clone()).await;
    let mut collected = boxes
        .boxes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    collected.sort_by_key(|b| b.priority);
    collected
}
