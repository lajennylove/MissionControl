//! Navigation menus, stored as WordPress stores them (`wp-includes/nav-menu.php`) and built for
//! templates as `wp_nav_menu` builds them.
//!
//! # Storage
//!
//! - A menu is a term of the flat `nav_menu` taxonomy ([`Taxonomy::NAV_MENU`]).
//! - Each item is a `posts` row of type [`NAV_MENU_ITEM`], `publish`, related to the menu's term
//!   in `term_relationships`. Its `title` is the label (empty means the linked object's title),
//!   `excerpt` the link's title attribute, `content` its description and `menu_order` its
//!   position in the menu.
//! - The rest is post meta, as WordPress writes it: `_menu_item_type` (`custom`, `post_type` or
//!   `taxonomy`), `_menu_item_object` (`custom`, the post type or the taxonomy),
//!   `_menu_item_object_id` (the post id, the term id, or the item's own id for a custom link),
//!   `_menu_item_url` (a custom link's address), `_menu_item_menu_item_parent` (the parent
//!   item's id, `"0"` at the top), `_menu_item_target`, `_menu_item_classes` (a list) and
//!   `_menu_item_xfn`. Ids are stored as strings, as WordPress stores every meta value.
//! - The theme's locations are assigned in the option `theme_mods_{stylesheet}`, under
//!   `nav_menu_locations`: location => the menu's term id.
//!
//! ```ignore
//! let menu = create_nav_menu(&db, "Main menu").await?;
//! let about = add_menu_item(&db, &menu, author_id, NewMenuItem::post(&about_page)).await?;
//! add_menu_item(&db, &menu, author_id, NewMenuItem {
//!     parent: Some(about.id),
//!     ..NewMenuItem::custom("Docs", "https://rocketboost.rs/docs/")
//! })
//! .await?;
//! set_menu_location(&db, &theme, "primary", Some(&menu)).await?;
//! ```
//!
//! # Rendering
//!
//! [`theme_menus`] gives each of the theme's locations its [`NavMenu`] (or `None`), the template
//! context's `menus.{location}`. Items are a tree, in `menu_order`, with their links resolved
//! (4.4's permalinks for posts and pages, archive links for categories and tags), their titles,
//! WordPress's classes (`menu-item`, `menu-item-type-*`, `current-menu-item`,
//! `current-menu-ancestor`, ...) and the current item marked.
//!
//! An item is left out when its object is gone, is not readable by the visitor (a draft, a
//! private or trashed post), or is of a kind Mission Control cannot link yet (a post type
//! archive, a taxonomy without archives); an item that is not itself published (a pending
//! change) is left out too. A child of a left-out item is shown at the top level, after the
//! rest, as WordPress's walker shows orphans. A custom link that is not `http`, `https`,
//! `mailto`, `tel` or relative (`javascript:`, `data:`, ...) gets an empty `url`, so the template
//! leaves the link out; Propel's URL-safe attribute handling would also turn it into `#`.
//! Every value is text: templates escape titles with `{{ }}` (WordPress outputs menu titles as
//! HTML).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use orbit_orm::{Database, Error, Model, Transaction, Value as Sql, raw};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{PageRequest, Theme};
use crate::content::{
    MetaError, NewPost, NewTerm, Post, PostStatus, Taxonomy, Term, TermChanges, TermError,
    get_option, get_option_in, now, put_option_in, put_post_meta_in, recount_in, set_option,
    set_terms_in, terms_by_term_id,
};
use crate::front::{Archive, NON_PUBLIC_TYPES, Resolved, post_links, term_links, visitor_readable};
use crate::text::html_class;

/// The post type of menu items.
pub const NAV_MENU_ITEM: &str = "nav_menu_item";

/// The theme mod that maps locations to menus.
pub const NAV_MENU_LOCATIONS: &str = "nav_menu_locations";

/// How deep a menu's tree goes, so a long parent chain written by an importer cannot nest the
/// context without bound. Deeper items are shown at the top level, as orphans are. Templates
/// show fewer: a Propel partial cannot include itself, so a theme writes one loop per level it
/// shows, as a WordPress theme passes `depth` to `wp_nav_menu` (the default theme shows three).
pub const MAX_MENU_DEPTH: usize = 16;

/// How many ids one `IN (...)` list binds, below every database's limit on bind parameters.
const IN_CHUNK: usize = 500;

/// The option that holds a theme's mods (`get_theme_mods`): `theme_mods_{stylesheet}`.
pub fn theme_mods_option(stylesheet: &str) -> String {
    format!("theme_mods_{stylesheet}")
}

/// What a menu item links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItemObject {
    /// A custom link (`_menu_item_type` `custom`).
    Custom {
        /// The address.
        url: String,
    },
    /// A post of any type (`post_type`).
    Post {
        /// The post's type, such as `page`.
        post_type: String,
        /// The post's id.
        id: i64,
    },
    /// A term (`taxonomy`).
    Term {
        /// The taxonomy's name, such as `category`.
        taxonomy: String,
        /// The term's `term_id`, as WordPress stores it.
        term_id: i64,
    },
}

/// A menu item to add. Start from [`NewMenuItem::custom`], [`NewMenuItem::post`] or
/// [`NewMenuItem::term`] and set the rest with struct update syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMenuItem {
    /// What the item links to.
    pub object: MenuItemObject,
    /// The label; empty shows the linked object's title.
    pub title: String,
    /// The parent item's id, an item of the same menu; `None` at the top level.
    pub parent: Option<i64>,
    /// The position (`menu_order`); 0 puts the item after the menu's last one.
    pub position: i32,
    /// The link's `target`: empty, or `_blank`.
    pub target: String,
    /// The link's title attribute.
    pub attr_title: String,
    /// The item's description.
    pub description: String,
    /// CSS classes for the item; each entry may hold several, separated by spaces.
    pub classes: Vec<String>,
    /// The link relationship (XFN), such as `me`.
    pub xfn: String,
}

impl NewMenuItem {
    /// A custom link to `url`, labelled `title`.
    pub fn custom(title: &str, url: &str) -> Self {
        Self {
            title: title.to_owned(),
            ..Self::linking(MenuItemObject::Custom {
                url: url.to_owned(),
            })
        }
    }

    /// A link to `post`, labelled with its title.
    pub fn post(post: &Post) -> Self {
        Self::linking(MenuItemObject::Post {
            post_type: post.post_type.clone(),
            id: post.id,
        })
    }

    /// A link to `term`'s archive, labelled with its name.
    pub fn term(term: &Term) -> Self {
        Self::linking(MenuItemObject::Term {
            taxonomy: term.taxonomy.clone(),
            term_id: term.term_id,
        })
    }

    fn linking(object: MenuItemObject) -> Self {
        Self {
            object,
            title: String::new(),
            parent: None,
            position: 0,
            target: String::new(),
            attr_title: String::new(),
            description: String::new(),
            classes: Vec::new(),
            xfn: String::new(),
        }
    }
}

/// Why a menu was not changed.
#[derive(Debug)]
pub enum MenuError {
    /// The term is not a `nav_menu` term, or no longer exists.
    NotAMenu,
    /// The parent is not an item of the same menu.
    InvalidParent,
    /// The theme declares no such menu location.
    UnknownLocation {
        /// The location asked for.
        location: String,
    },
    /// The menu's term was refused, such as a name already taken (`menu_exists`).
    Term(TermError),
    /// The theme mods option could not be written.
    Meta(MetaError),
    /// The database refused a query.
    Database(Error),
}

impl fmt::Display for MenuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAMenu => f.write_str("the term is not a navigation menu"),
            Self::InvalidParent => f.write_str("the parent is not an item of this menu"),
            Self::UnknownLocation { location } => {
                write!(f, "the theme has no menu location `{location}`")
            }
            Self::Term(e) => e.fmt(f),
            Self::Meta(e) => e.fmt(f),
            Self::Database(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MenuError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Term(e) => Some(e),
            Self::Meta(e) => Some(e),
            Self::Database(e) => Some(e),
            _ => None,
        }
    }
}

impl From<Error> for MenuError {
    fn from(e: Error) -> Self {
        Self::Database(e)
    }
}

impl From<MetaError> for MenuError {
    fn from(e: MetaError) -> Self {
        match e {
            MetaError::Database(e) => Self::Database(e),
            e @ MetaError::InvalidJson(_) => Self::Meta(e),
        }
    }
}

/// Creates a menu named `name`, as `wp_create_nav_menu`: a `nav_menu` term.
///
/// # Errors
///
/// Fails with [`MenuError::Term`] when the name is empty or another menu has it, or with the
/// database's error.
pub async fn create_nav_menu(db: &Database, name: &str) -> Result<Term, MenuError> {
    Term::create(db, &Taxonomy::NAV_MENU, NewTerm::new(name))
        .await
        .map_err(MenuError::Term)
}

/// Adds an item to `menu`, as `wp_update_nav_menu_item` with no item id: a published
/// `nav_menu_item` post by `author_id`, its `_menu_item_*` meta and its relationship to the
/// menu, in one transaction. Classes and XFN are cleaned with `sanitize_html_class`, the target
/// with `sanitize_key`, and a custom link that is not a safe address is stored empty, as
/// `esc_url_raw` stores it.
///
/// # Errors
///
/// Fails with [`MenuError::NotAMenu`] when `menu` is not a menu (any more),
/// [`MenuError::InvalidParent`] when the parent is not an item of `menu`, or with the
/// database's error.
pub async fn add_menu_item(
    db: &Database,
    menu: &Term,
    author_id: i64,
    item: NewMenuItem,
) -> Result<Post, MenuError> {
    if menu.taxonomy != Taxonomy::NAV_MENU.name {
        return Err(MenuError::NotAMenu);
    }
    let menu_tt = menu.term_taxonomy_id;
    db.transaction(async |tx| {
        let is_menu: i64 = raw::fetch_scalar(
            &mut *tx,
            "SELECT COUNT(*) FROM term_taxonomy WHERE id = ? AND taxonomy = ?",
            &[menu_tt.into(), (&*Taxonomy::NAV_MENU.name).into()],
        )
        .await?;
        if is_menu == 0 {
            return Err(MenuError::NotAMenu);
        }
        if let Some(parent) = item.parent {
            let found: i64 = raw::fetch_scalar(
                &mut *tx,
                "SELECT COUNT(*) FROM term_relationships r INNER JOIN posts p ON p.id = r.object_id \
                 WHERE r.term_taxonomy_id = ? AND r.object_id = ? AND p.post_type = ?",
                &[menu_tt.into(), parent.into(), NAV_MENU_ITEM.into()],
            )
            .await?;
            if found == 0 {
                return Err(MenuError::InvalidParent);
            }
        }
        let position = if item.position > 0 {
            item.position
        } else {
            let last: Option<i32> = raw::fetch_scalar(
                &mut *tx,
                "SELECT MAX(p.menu_order) FROM term_relationships r \
                 INNER JOIN posts p ON p.id = r.object_id \
                 WHERE r.term_taxonomy_id = ? AND p.post_type = ?",
                &[menu_tt.into(), NAV_MENU_ITEM.into()],
            )
            .await?;
            last.unwrap_or(0).saturating_add(1)
        };
        let post = Post::create_in(
            tx,
            NewPost {
                status: PostStatus::Publish,
                title: item.title.clone(),
                excerpt: item.attr_title.clone(),
                content: item.description.clone(),
                menu_order: position,
                published_at: Some(now()),
                ..NewPost::new(author_id, NAV_MENU_ITEM)
            },
        )
        .await?;
        let (item_type, object, object_id, url) = match &item.object {
            MenuItemObject::Custom { url } => ("custom", "custom", post.id, safe_url(url)),
            MenuItemObject::Post { post_type, id } => {
                ("post_type", post_type.as_str(), *id, String::new())
            }
            MenuItemObject::Term { taxonomy, term_id } => {
                ("taxonomy", taxonomy.as_str(), *term_id, String::new())
            }
        };
        let meta = [
            ("_menu_item_type", json!(item_type)),
            (
                "_menu_item_menu_item_parent",
                json!(item.parent.unwrap_or(0).to_string()),
            ),
            ("_menu_item_object_id", json!(object_id.to_string())),
            ("_menu_item_object", json!(object)),
            ("_menu_item_target", json!(sanitize_key(&item.target))),
            ("_menu_item_classes", json!(clean_classes(&item.classes))),
            ("_menu_item_xfn", json!(clean_classes(std::slice::from_ref(&item.xfn)).join(" "))),
            ("_menu_item_url", json!(url)),
        ];
        for (key, value) in &meta {
            put_post_meta_in(tx, post.id, key, value).await?;
        }
        set_terms_in(tx, post.id, &Taxonomy::NAV_MENU, &[menu_tt], true).await?;
        Ok(post)
    })
    .await
}

/// Assigns `menu` to the theme's `location`, or clears the location with `None`, in the option
/// `theme_mods_{stylesheet}` under `nav_menu_locations`, as `set_theme_mod` does. The theme's
/// other mods are kept.
///
/// # Errors
///
/// Fails with [`MenuError::UnknownLocation`] when the theme (or its parent) declares no such
/// location, [`MenuError::NotAMenu`] when `menu` is not a menu, or with the database's error.
pub async fn set_menu_location(
    db: &Database,
    theme: &Theme,
    location: &str,
    menu: Option<&Term>,
) -> Result<(), MenuError> {
    if !theme
        .menu_locations()
        .iter()
        .any(|l| l.location == location)
    {
        return Err(MenuError::UnknownLocation {
            location: location.to_owned(),
        });
    }
    if menu.is_some_and(|m| m.taxonomy != Taxonomy::NAV_MENU.name) {
        return Err(MenuError::NotAMenu);
    }
    let name = theme_mods_option(theme.slug());
    let mut mods = match readable_option(db, &name).await? {
        Some(Value::Object(mods)) => mods,
        _ => Map::new(),
    };
    let mut locations = match mods.remove(NAV_MENU_LOCATIONS) {
        Some(Value::Object(locations)) => locations,
        _ => Map::new(),
    };
    match menu {
        Some(menu) => {
            locations.insert(location.to_owned(), json!(menu.term_id));
        }
        None => {
            locations.remove(location);
        }
    }
    mods.insert(NAV_MENU_LOCATIONS.to_owned(), Value::Object(locations));
    set_option(db, &name, &Value::Object(mods)).await?;
    Ok(())
}

/// The menus assigned to the locations of the theme `stylesheet`: location => the menu's term
/// id, as `get_nav_menu_locations`. A value that is not an id is left out.
///
/// # Errors
///
/// Fails with the database's error. A stored option that is not valid JSON counts as unset.
pub async fn menu_locations(
    db: &Database,
    stylesheet: &str,
) -> Result<BTreeMap<String, i64>, Error> {
    let mods = readable_option(db, &theme_mods_option(stylesheet)).await?;
    let Some(Value::Object(locations)) = mods.as_ref().and_then(|m| m.get(NAV_MENU_LOCATIONS))
    else {
        return Ok(BTreeMap::new());
    };
    Ok(locations
        .iter()
        .filter_map(|(location, menu)| Some((location.clone(), id_of(menu)?)))
        .collect())
}

/// The most items one menu holds, read or saved through [`menu_items`] and [`save_menu_items`],
/// so a menu cannot grow without bound. WordPress has no limit; PHP's `max_input_vars` (1000)
/// caps a menu at about 80 items in its admin.
pub const MAX_MENU_ITEMS: usize = 500;

/// The menu with `term_id`, the id WordPress gives a menu, if it is a menu.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn get_nav_menu(db: &Database, term_id: i64) -> Result<Option<Term>, Error> {
    Ok(terms_by_term_id(db, &Taxonomy::NAV_MENU, &[term_id])
        .await?
        .into_iter()
        .next())
}

/// The menu named `name`, compared without case as MySQL compares it (WordPress's
/// `get_term_by( 'name' )`, which `wp_update_nav_menu_object` checks names with).
async fn menu_named(db: &Database, name: &str) -> Result<Option<i64>, Error> {
    let rows: Vec<(i64, String)> = raw::fetch_all(
        db,
        "SELECT t.id, t.name FROM terms t INNER JOIN term_taxonomy tt ON tt.term_id = t.id \
         WHERE tt.taxonomy = ? AND LOWER(t.name) = LOWER(?)",
        &[(&*Taxonomy::NAV_MENU.name).into(), name.trim().into()],
    )
    .await?;
    let wanted = name.trim().to_lowercase();
    Ok(rows
        .into_iter()
        .find(|(_, stored)| stored.to_lowercase() == wanted)
        .map(|(id, _)| id))
}

/// Renames `menu` to `name`, as `wp_update_nav_menu_object` does: the name must not be another
/// menu's. The slug is kept.
///
/// # Errors
///
/// [`MenuError::Term`] with [`TermError::Exists`] when another menu has the name (WordPress's
/// "The menu name … conflicts with another menu name."), or [`TermError::EmptyName`] and the
/// other refusals of [`Term::update`]; [`MenuError::NotAMenu`] when `menu` is not a menu.
pub async fn rename_nav_menu(db: &Database, menu: &Term, name: &str) -> Result<Term, MenuError> {
    if menu.taxonomy != Taxonomy::NAV_MENU.name {
        return Err(MenuError::NotAMenu);
    }
    if let Some(other) = menu_named(db, name).await?
        && other != menu.term_id
    {
        return Err(MenuError::Term(TermError::Exists {
            term_taxonomy_id: other,
        }));
    }
    menu.update(
        db,
        &Taxonomy::NAV_MENU,
        TermChanges {
            name: Some(name.to_owned()),
            ..TermChanges::default()
        },
    )
    .await
    .map_err(MenuError::Term)
}

/// Deletes `menu` as `wp_delete_nav_menu` does, in one transaction: its items (their meta and
/// relationships with them), the term (its `terms` row too when no other taxonomy shares it),
/// and the menu in the locations of the theme `stylesheet`. Returns `false` when it was already
/// gone.
///
/// # Errors
///
/// Fails with [`MenuError::NotAMenu`] when `menu` is not a menu, or with the database's error.
pub async fn delete_nav_menu(
    db: &Database,
    stylesheet: &str,
    menu: &Term,
) -> Result<bool, MenuError> {
    if menu.taxonomy != Taxonomy::NAV_MENU.name {
        return Err(MenuError::NotAMenu);
    }
    let menu_tt = menu.term_taxonomy_id;
    let term_id = menu.term_id;
    let mods_name = theme_mods_option(stylesheet);
    db.transaction(async |tx| {
        let found: i64 = raw::fetch_scalar(
            &mut *tx,
            "SELECT COUNT(*) FROM term_taxonomy WHERE id = ? AND taxonomy = ?",
            &[menu_tt.into(), (&*Taxonomy::NAV_MENU.name).into()],
        )
        .await?;
        if found == 0 {
            return Ok(false);
        }
        let items: Vec<(i64,)> = raw::fetch_all(
            &mut *tx,
            "SELECT p.id FROM term_relationships r INNER JOIN posts p ON p.id = r.object_id \
             WHERE r.term_taxonomy_id = ? AND p.post_type = ?",
            &[menu_tt.into(), NAV_MENU_ITEM.into()],
        )
        .await?;
        for (id,) in items {
            // The foreign keys remove the item's meta and relationships.
            raw::execute(&mut *tx, "DELETE FROM posts WHERE id = ?", &[id.into()]).await?;
        }
        // The foreign key removes the term's other relationships.
        raw::execute(
            &mut *tx,
            "DELETE FROM term_taxonomy WHERE id = ?",
            &[menu_tt.into()],
        )
        .await?;
        let shared: i64 = raw::fetch_scalar(
            &mut *tx,
            "SELECT COUNT(*) FROM term_taxonomy WHERE term_id = ?",
            &[term_id.into()],
        )
        .await?;
        if shared == 0 {
            raw::execute(
                &mut *tx,
                "DELETE FROM terms WHERE id = ?",
                &[term_id.into()],
            )
            .await?;
        }
        let mods = match get_option_in(tx, &mods_name).await {
            Ok(mods) => mods,
            Err(MetaError::InvalidJson(_)) => None,
            Err(MetaError::Database(e)) => return Err(MenuError::Database(e)),
        };
        if let Some(Value::Object(mut mods)) = mods
            && let Some(Value::Object(locations)) = mods.get_mut(NAV_MENU_LOCATIONS)
        {
            let before = locations.len();
            locations.retain(|_, assigned| id_of(assigned) != Some(term_id));
            if locations.len() != before {
                put_option_in(tx, &mods_name, &Value::Object(mods)).await?;
            }
        }
        Ok(true)
    })
    .await
}

/// A menu item as it is stored, for the admin's menu screen: its post and `_menu_item_*` meta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMenuItem {
    /// The item's post id (`menu-item-db-id`).
    pub id: i64,
    /// What the item links to. An item of a kind Mission Control does not know (`post_type`
    /// with no object id, for one) reads as a custom link to its stored URL.
    pub object: MenuItemObject,
    /// The item's own label; empty shows the linked object's title.
    pub title: String,
    /// The parent item's id, or `None` at the top level.
    pub parent: Option<i64>,
    /// The position (`menu_order`).
    pub position: i32,
    /// The link's `target`: empty, or `_blank`.
    pub target: String,
    /// The CSS classes.
    pub classes: Vec<String>,
    /// The link's title attribute (the item's `post_excerpt`).
    pub attr_title: String,
    /// The item's description (the item's `post_content`).
    pub description: String,
    /// The link relationship (XFN), `_menu_item_xfn`.
    pub xfn: String,
}

/// The items of `menu`, in `menu_order`, at most [`MAX_MENU_ITEMS`]: every `nav_menu_item` of
/// the menu but those in the trash, as the menu screen lists them.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn menu_items(db: &Database, menu: &Term) -> Result<Vec<StoredMenuItem>, Error> {
    let rows: Vec<(i64,)> = raw::fetch_all(
        db,
        &format!(
            "SELECT p.id FROM term_relationships r INNER JOIN posts p ON p.id = r.object_id \
             WHERE r.term_taxonomy_id = ? AND p.post_type = ? AND p.status <> ? \
             ORDER BY p.menu_order, p.id LIMIT {MAX_MENU_ITEMS}"
        ),
        &[
            menu.term_taxonomy_id.into(),
            NAV_MENU_ITEM.into(),
            PostStatus::Trash.as_str().into(),
        ],
    )
    .await?;
    let ids: Vec<i64> = rows.into_iter().map(|(id,)| id).collect();
    let mut posts = posts_by_id(db, &ids).await?;
    posts.retain(|p| p.post_type == NAV_MENU_ITEM);
    posts.sort_by_key(|p| (p.menu_order, p.id));
    let mut meta = item_meta(db, &ids).await?;
    Ok(posts
        .into_iter()
        .map(|post| {
            let mut meta = meta.remove(&post.id).unwrap_or_default();
            let mut text = |key: &str| meta.remove(key).as_ref().map(text_of).unwrap_or_default();
            let item_type = text("_menu_item_type");
            let object = text("_menu_item_object");
            let url = text("_menu_item_url");
            let target = text("_menu_item_target");
            let xfn = text("_menu_item_xfn");
            let object_id = meta.get("_menu_item_object_id").and_then(id_of);
            let object = match (item_type.as_str(), object_id) {
                ("post_type", Some(id)) => MenuItemObject::Post {
                    post_type: object,
                    id,
                },
                ("taxonomy", Some(term_id)) => MenuItemObject::Term {
                    taxonomy: object,
                    term_id,
                },
                _ => MenuItemObject::Custom { url },
            };
            StoredMenuItem {
                id: post.id,
                object,
                title: post.title.clone(),
                parent: meta
                    .get("_menu_item_menu_item_parent")
                    .and_then(id_of)
                    .filter(|&parent| parent != post.id),
                position: post.menu_order,
                target: sanitize_key(&target),
                classes: match meta.get("_menu_item_classes") {
                    Some(Value::Array(list)) => {
                        clean_classes(&list.iter().map(text_of).collect::<Vec<_>>())
                    }
                    Some(other) => clean_classes(&[text_of(other)]),
                    None => Vec::new(),
                },
                attr_title: post.excerpt.clone(),
                description: post.content.clone(),
                xfn,
            }
        })
        .collect())
}

/// One item of a menu saved with [`save_menu_items`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemInput {
    /// The item's post id, to update an item of the menu; `None` (or an id that is not an item
    /// of this menu) adds a new one.
    pub id: Option<i64>,
    /// What the item links to.
    pub object: MenuItemObject,
    /// The label; empty shows the linked object's title.
    pub title: String,
    /// The parent: the index of another item in the same list, or `None` at the top level.
    pub parent: Option<usize>,
    /// The link's `target`: empty, or `_blank`.
    pub target: String,
    /// CSS classes; each entry may hold several, separated by spaces.
    pub classes: Vec<String>,
    /// The link's title attribute; `None` keeps an updated item's (empty for a new one).
    pub attr_title: Option<String>,
    /// The description; `None` keeps an updated item's (empty for a new one).
    pub description: Option<String>,
    /// The link relationship (XFN); `None` keeps an updated item's (empty for a new one).
    pub xfn: Option<String>,
}

/// Saves the items of `menu` as WordPress's menu screen does (`wp_nav_menu_update_menu_items`
/// and `wp_update_nav_menu_item` for each item), in one transaction:
///
/// - the items are given positions 1, 2, … in the order of `items`;
/// - an item whose `id` is an item of the menu is updated in place (its link title attribute,
///   description and XFN are kept when the input leaves them `None`); any other is added, by
///   `author_id`, published;
/// - a parent is the item at that index; one that is the item itself, or that would make a loop,
///   puts the item at the top level;
/// - the menu's items that are not in `items` are deleted.
///
/// Values are cleaned as [`add_menu_item`] cleans them. At most [`MAX_MENU_ITEMS`] items are
/// saved; the rest are left out. Returns the saved items' ids, in order.
///
/// # Errors
///
/// [`MenuError::NotAMenu`] when `menu` is not a menu (any more), or the database's error.
pub async fn save_menu_items(
    db: &Database,
    menu: &Term,
    author_id: i64,
    items: &[MenuItemInput],
) -> Result<Vec<i64>, MenuError> {
    save_nav_menu(db, menu, author_id, Some(items), None).await
}

/// The option of the menus' settings, as WordPress's `nav_menu_options`: `{"auto_add": [menu
/// term ids]}`, the menus that add new top-level pages.
pub const NAV_MENU_OPTIONS: &str = "nav_menu_options";

/// The key of [`NAV_MENU_OPTIONS`] that lists the menus that add new top-level pages.
const AUTO_ADD: &str = "auto_add";

/// The menu term ids of an `auto_add` list.
fn auto_add_ids(value: Option<&Value>) -> Vec<i64> {
    match value {
        Some(Value::Array(ids)) => ids.iter().filter_map(id_of).collect(),
        _ => Vec::new(),
    }
}

/// The menus that automatically add new top-level pages (`nav_menu_options`' `auto_add`), by
/// term id.
///
/// # Errors
///
/// Fails with the database's error; an option that is not valid JSON reads as none.
pub async fn auto_add_menus(db: &Database) -> Result<Vec<i64>, Error> {
    let options = readable_option(db, NAV_MENU_OPTIONS).await?;
    Ok(auto_add_ids(options.as_ref().and_then(|o| o.get(AUTO_ADD))))
}

/// Adds `page` to the menus that automatically add new top-level pages, as WordPress's
/// `_wp_auto_add_pages_to_menu` does on `transition_post_status`: only when a `page` with no
/// parent becomes `publish` (from `old`, any other status, or `None` for a new post), and only
/// to a menu that has no item for the page yet. The item is a `post_type` item of the page,
/// appended after the menu's last item, with no label of its own (it shows the page's title),
/// by the page's author. Called in the transaction that writes the status.
///
/// # Errors
///
/// Fails with the database's error; an option that is not valid JSON adds nothing.
pub(crate) async fn auto_add_page_in(
    tx: &mut Transaction,
    page: &Post,
    old: Option<PostStatus>,
) -> Result<(), Error> {
    if page.post_type != "page"
        || page.status != PostStatus::Publish
        || old == Some(PostStatus::Publish)
        || page.parent_id.is_some_and(|parent| parent != 0)
    {
        return Ok(());
    }
    let menus = match get_option_in(tx, NAV_MENU_OPTIONS).await {
        Ok(options) => auto_add_ids(options.as_ref().and_then(|o| o.get(AUTO_ADD))),
        Err(MetaError::Database(e)) => return Err(e),
        Err(MetaError::InvalidJson(_)) => return Ok(()),
    };
    for term_id in menus {
        let menu: Vec<(i64,)> = raw::fetch_all(
            &mut *tx,
            "SELECT id FROM term_taxonomy WHERE term_id = ? AND taxonomy = ?",
            &[term_id.into(), (&*Taxonomy::NAV_MENU.name).into()],
        )
        .await?;
        let Some((menu_tt,)) = menu.into_iter().next() else {
            continue;
        };
        // The menu's items of type `post_type` and object `page`, and the page each links to.
        let linked: Vec<(i64, String, String)> = raw::fetch_all(
            &mut *tx,
            "SELECT m.post_id, m.meta_key, m.meta_value FROM post_meta m              INNER JOIN term_relationships r ON r.object_id = m.post_id              INNER JOIN posts p ON p.id = m.post_id              WHERE r.term_taxonomy_id = ? AND p.post_type = ? AND m.meta_key IN              ('_menu_item_type', '_menu_item_object', '_menu_item_object_id')",
            &[menu_tt.into(), NAV_MENU_ITEM.into()],
        )
        .await?;
        let mut items: HashMap<i64, HashMap<String, Value>> = HashMap::new();
        for (item, key, value) in linked {
            if let Ok(value) = serde_json::from_str(&value) {
                items.entry(item).or_default().insert(key, value);
            }
        }
        let present = items.values().any(|meta| {
            meta.get("_menu_item_type").map(text_of).as_deref() == Some("post_type")
                && meta.get("_menu_item_object").map(text_of).as_deref() == Some("page")
                && meta.get("_menu_item_object_id").and_then(id_of) == Some(page.id)
        });
        if present {
            continue;
        }
        let last: Option<i32> = raw::fetch_scalar(
            &mut *tx,
            "SELECT MAX(p.menu_order) FROM term_relationships r              INNER JOIN posts p ON p.id = r.object_id              WHERE r.term_taxonomy_id = ? AND p.post_type = ?",
            &[menu_tt.into(), NAV_MENU_ITEM.into()],
        )
        .await?;
        let item = Post::create_in(
            tx,
            NewPost {
                status: PostStatus::Publish,
                menu_order: last.unwrap_or(0).saturating_add(1),
                published_at: Some(now()),
                ..NewPost::new(page.author_id, NAV_MENU_ITEM)
            },
        )
        .await?;
        let meta = [
            ("_menu_item_type", json!("post_type")),
            ("_menu_item_menu_item_parent", json!("0")),
            ("_menu_item_object_id", json!(page.id.to_string())),
            ("_menu_item_object", json!("page")),
            ("_menu_item_target", json!("")),
            ("_menu_item_classes", json!(Vec::<String>::new())),
            ("_menu_item_xfn", json!("")),
            ("_menu_item_url", json!("")),
        ];
        for (key, value) in &meta {
            put_post_meta_in(tx, item.id, key, value).await?;
        }
        set_terms_in(tx, item.id, &Taxonomy::NAV_MENU, &[menu_tt], true).await?;
    }
    Ok(())
}

/// The theme locations to show (`true`) or stop showing (`false`) a menu in, for
/// [`save_nav_menu`]: the theme, and (location, show) pairs.
pub type MenuLocationChanges<'a> = (&'a Theme, &'a [(String, bool)]);

/// Saves the items of `menu` ([`save_menu_items`], when `items` is given) and its theme
/// locations, in one transaction, as the menu screen saves a menu. A location set to `true`
/// shows the menu; one set to `false` is cleared when it showed this menu.
///
/// # Errors
///
/// [`MenuError::NotAMenu`] when `menu` is not a menu (any more),
/// [`MenuError::UnknownLocation`] for a location the theme does not declare (nothing is saved),
/// or the database's error.
pub async fn save_nav_menu(
    db: &Database,
    menu: &Term,
    author_id: i64,
    items: Option<&[MenuItemInput]>,
    locations: Option<MenuLocationChanges<'_>>,
) -> Result<Vec<i64>, MenuError> {
    save_nav_menu_with(db, menu, author_id, items, locations, None).await
}

/// [`save_nav_menu`], and, when `auto_add` is given, whether the menu automatically adds new
/// top-level pages (WordPress's "Automatically add new top-level pages to this menu", saved by
/// `wp_nav_menu_update_menu_items` in the option [`NAV_MENU_OPTIONS`]), in the same transaction.
///
/// # Errors
///
/// As [`save_nav_menu`].
pub async fn save_nav_menu_with(
    db: &Database,
    menu: &Term,
    author_id: i64,
    items: Option<&[MenuItemInput]>,
    locations: Option<MenuLocationChanges<'_>>,
    auto_add: Option<bool>,
) -> Result<Vec<i64>, MenuError> {
    if menu.taxonomy != Taxonomy::NAV_MENU.name {
        return Err(MenuError::NotAMenu);
    }
    if let Some((theme, changes)) = locations {
        let declared = theme.menu_locations();
        if let Some((location, _)) = changes
            .iter()
            .find(|(l, _)| !declared.iter().any(|d| d.location == *l))
        {
            return Err(MenuError::UnknownLocation {
                location: location.clone(),
            });
        }
    }
    let items = items.map(|items| &items[..items.len().min(MAX_MENU_ITEMS)]);
    let parents = items.map(loop_free_parents).unwrap_or_default();
    let menu_tt = menu.term_taxonomy_id;
    let term_id = menu.term_id;
    db.transaction(async |tx| {
        let is_menu: i64 = raw::fetch_scalar(
            &mut *tx,
            "SELECT COUNT(*) FROM term_taxonomy WHERE id = ? AND taxonomy = ?",
            &[menu_tt.into(), (&*Taxonomy::NAV_MENU.name).into()],
        )
        .await?;
        if is_menu == 0 {
            return Err(MenuError::NotAMenu);
        }
        if let Some((theme, changes)) = locations {
            let name = theme_mods_option(theme.slug());
            let mut mods = match get_option_in(tx, &name).await {
                Ok(Some(Value::Object(mods))) => mods,
                Ok(_) | Err(MetaError::InvalidJson(_)) => Map::new(),
                Err(MetaError::Database(e)) => return Err(MenuError::Database(e)),
            };
            let mut assigned = match mods.remove(NAV_MENU_LOCATIONS) {
                Some(Value::Object(assigned)) => assigned,
                _ => Map::new(),
            };
            for (location, show) in changes {
                if *show {
                    assigned.insert(location.clone(), json!(term_id));
                } else if assigned.get(location).and_then(id_of) == Some(term_id) {
                    assigned.remove(location);
                }
            }
            mods.insert(NAV_MENU_LOCATIONS.to_owned(), Value::Object(assigned));
            put_option_in(tx, &name, &Value::Object(mods)).await?;
        }
        if let Some(add) = auto_add {
            let mut options = match get_option_in(tx, NAV_MENU_OPTIONS).await {
                Ok(Some(Value::Object(options))) => options,
                Ok(_) | Err(MetaError::InvalidJson(_)) => Map::new(),
                Err(MetaError::Database(e)) => return Err(MenuError::Database(e)),
            };
            let mut ids = auto_add_ids(options.get(AUTO_ADD));
            ids.retain(|id| *id != term_id);
            if add {
                ids.push(term_id);
            }
            options.insert(AUTO_ADD.to_owned(), json!(ids));
            put_option_in(tx, NAV_MENU_OPTIONS, &Value::Object(options)).await?;
        }
        let Some(items) = items else {
            return Ok(Vec::new());
        };
        let existing: Vec<(i64,)> = raw::fetch_all(
            &mut *tx,
            "SELECT p.id FROM term_relationships r INNER JOIN posts p ON p.id = r.object_id \
             WHERE r.term_taxonomy_id = ? AND p.post_type = ?",
            &[menu_tt.into(), NAV_MENU_ITEM.into()],
        )
        .await?;
        let existing: HashSet<i64> = existing.into_iter().map(|(id,)| id).collect();
        let stamp = now();
        let mut ids: Vec<i64> = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let position = i32::try_from(index + 1).unwrap_or(i32::MAX);
            let id = match item
                .id
                .filter(|id| existing.contains(id) && !ids.contains(id))
            {
                Some(id) => {
                    let mut set = String::from("title = ?, menu_order = ?, modified_at = ?");
                    let mut binds: Vec<Sql> =
                        vec![item.title.clone().into(), position.into(), stamp.into()];
                    for (column, value) in [
                        ("excerpt", &item.attr_title),
                        ("content", &item.description),
                    ] {
                        if let Some(value) = value {
                            set.push_str(&format!(", {column} = ?"));
                            binds.push(value.clone().into());
                        }
                    }
                    binds.push(id.into());
                    raw::execute(
                        &mut *tx,
                        &format!("UPDATE posts SET {set} WHERE id = ?"),
                        &binds,
                    )
                    .await?;
                    id
                }
                None => {
                    let post = Post::create_in(
                        tx,
                        NewPost {
                            status: PostStatus::Publish,
                            title: item.title.clone(),
                            excerpt: item.attr_title.clone().unwrap_or_default(),
                            content: item.description.clone().unwrap_or_default(),
                            menu_order: position,
                            published_at: Some(stamp),
                            ..NewPost::new(author_id, NAV_MENU_ITEM)
                        },
                    )
                    .await?;
                    for (key, value) in
                        [("_menu_item_xfn", json!("")), ("_menu_item_url", json!(""))]
                    {
                        put_post_meta_in(tx, post.id, key, &value).await?;
                    }
                    set_terms_in(tx, post.id, &Taxonomy::NAV_MENU, &[menu_tt], true).await?;
                    post.id
                }
            };
            ids.push(id);
        }
        for (index, item) in items.iter().enumerate() {
            let id = ids[index];
            let (item_type, object, object_id, url) = match &item.object {
                MenuItemObject::Custom { url } => ("custom", "custom", id, safe_url(url)),
                MenuItemObject::Post { post_type, id } => {
                    ("post_type", post_type.as_str(), *id, String::new())
                }
                MenuItemObject::Term { taxonomy, term_id } => {
                    ("taxonomy", taxonomy.as_str(), *term_id, String::new())
                }
            };
            let parent = parents[index].map_or(0, |at| ids[at]);
            let meta = [
                ("_menu_item_type", json!(item_type)),
                ("_menu_item_menu_item_parent", json!(parent.to_string())),
                ("_menu_item_object_id", json!(object_id.to_string())),
                ("_menu_item_object", json!(object)),
                ("_menu_item_target", json!(sanitize_key(&item.target))),
                ("_menu_item_classes", json!(clean_classes(&item.classes))),
                ("_menu_item_url", json!(url)),
            ];
            for (key, value) in &meta {
                put_post_meta_in(tx, id, key, value).await?;
            }
            if let Some(xfn) = &item.xfn {
                let xfn = clean_classes(std::slice::from_ref(xfn)).join(" ");
                put_post_meta_in(tx, id, "_menu_item_xfn", &json!(xfn)).await?;
            }
        }
        for gone in existing.iter().filter(|id| !ids.contains(id)) {
            // The foreign keys remove the item's meta and relationships.
            raw::execute(
                &mut *tx,
                "DELETE FROM posts WHERE id = ?",
                &[(*gone).into()],
            )
            .await?;
        }
        recount_in(tx, &Taxonomy::NAV_MENU, &[menu_tt]).await?;
        Ok(ids)
    })
    .await
}

/// Each item's parent index, with a parent that is the item itself, out of range, or on a loop
/// cleared (the item goes to the top level).
fn loop_free_parents(items: &[MenuItemInput]) -> Vec<Option<usize>> {
    let mut parents: Vec<Option<usize>> = items
        .iter()
        .enumerate()
        .map(|(index, item)| item.parent.filter(|&p| p != index && p < items.len()))
        .collect();
    for start in 0..parents.len() {
        let mut seen = HashSet::from([start]);
        let mut at = parents[start];
        while let Some(next) = at {
            if !seen.insert(next) {
                parents[start] = None;
                break;
            }
            at = parents[next];
        }
    }
    parents
}

/// A menu as templates see it: `menus.{location}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NavMenu {
    /// The menu's term id.
    pub id: i64,
    /// The menu's name.
    pub name: String,
    /// The menu's slug, for `id="menu-{slug}"`.
    pub slug: String,
    /// The top-level items, in order.
    pub items: Vec<NavMenuItem>,
}

/// A menu item as templates see it. Every field is text, for `{{ }}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NavMenuItem {
    /// The item's post id, for `id="menu-item-{id}"`.
    pub id: i64,
    /// The label: the item's own, or the linked object's title.
    pub title: String,
    /// The link, absolute for posts and terms; empty when there is no safe link.
    pub url: String,
    /// The link's `target`, such as `_blank`, or empty.
    pub target: String,
    /// The link's `rel`: the XFN, or `noopener` for a `_blank` target without XFN.
    pub rel: String,
    /// The link's title attribute, or empty.
    pub attr_title: String,
    /// The item's description, or empty.
    pub description: String,
    /// The item's classes, as `wp_nav_menu` gives them, separated by spaces.
    pub classes: String,
    /// Whether the item is the current page.
    pub current: bool,
    /// `page` for the current item, for `aria-current`; empty otherwise.
    pub aria_current: String,
    /// The child items, in order.
    pub children: Vec<NavMenuItem>,
}

/// Each menu location of `theme` (and its parent) with the menu assigned to it for this request,
/// or `None` when no menu is assigned or the menu is gone: the template context's `menus`.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn theme_menus(
    db: &Database,
    theme: &Theme,
    request: &PageRequest<'_>,
) -> Result<BTreeMap<String, Option<NavMenu>>, Error> {
    let assigned = menu_locations(db, theme.slug()).await?;
    let mut menus = BTreeMap::new();
    for location in theme.menu_locations() {
        let menu = match assigned.get(&location.location) {
            Some(&menu) => nav_menu(db, menu, request).await?,
            None => None,
        };
        menus.insert(location.location, menu);
    }
    Ok(menus)
}

/// The menu with term id `menu_term_id` as it renders for `request`, or `None` when there is no
/// such menu, as `wp_nav_menu` builds it. See the module documentation.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn nav_menu(
    db: &Database,
    menu_term_id: i64,
    request: &PageRequest<'_>,
) -> Result<Option<NavMenu>, Error> {
    let rows: Vec<(i64, String, String)> = raw::fetch_all(
        db,
        "SELECT tt.id, t.name, t.slug FROM term_taxonomy tt INNER JOIN terms t ON t.id = tt.term_id \
         WHERE tt.term_id = ? AND tt.taxonomy = ?",
        &[menu_term_id.into(), (&*Taxonomy::NAV_MENU.name).into()],
    )
    .await?;
    let Some((menu_tt, name, slug)) = rows.into_iter().next() else {
        return Ok(None);
    };
    let entries = load_entries(db, menu_tt, request).await?;
    Ok(Some(NavMenu {
        id: menu_term_id,
        name,
        slug,
        items: build_tree(entries, request),
    }))
}

/// A menu item read from its row and meta, before its object is resolved.
struct StoredItem {
    post: Post,
    item_type: String,
    object: String,
    object_id: Option<i64>,
    url: String,
    parent: Option<i64>,
    target: String,
    classes: Vec<String>,
    xfn: String,
}

/// A displayable item: its object resolved, before the tree is built.
struct Entry {
    id: i64,
    parent: Option<i64>,
    title: String,
    url: String,
    item_type: String,
    object: String,
    object_id: Option<i64>,
    target: String,
    xfn: String,
    attr_title: String,
    description: String,
    classes: Vec<String>,
}

/// The menu's published items whose objects the visitor can see, in `menu_order`, with their
/// links and titles.
async fn load_entries(
    db: &Database,
    menu_tt: i64,
    request: &PageRequest<'_>,
) -> Result<Vec<Entry>, Error> {
    let ids: Vec<(i64,)> = raw::fetch_all(
        db,
        "SELECT object_id FROM term_relationships WHERE term_taxonomy_id = ?",
        &[menu_tt.into()],
    )
    .await?;
    let ids: Vec<i64> = ids.into_iter().map(|(id,)| id).collect();
    let mut posts = posts_by_id(db, &ids).await?;
    // Exact comparisons: MySQL compares text without case.
    posts.retain(|p| p.post_type == NAV_MENU_ITEM && p.status == PostStatus::Publish);
    posts.sort_by_key(|p| (p.menu_order, p.id));
    let mut meta = item_meta(db, &posts.iter().map(|p| p.id).collect::<Vec<_>>()).await?;
    let stored: Vec<StoredItem> = posts
        .into_iter()
        .map(|post| {
            let mut meta = meta.remove(&post.id).unwrap_or_default();
            let mut text = |key: &str| meta.remove(key).as_ref().map(text_of).unwrap_or_default();
            let item_type = text("_menu_item_type");
            let object = text("_menu_item_object");
            let url = text("_menu_item_url");
            let target = text("_menu_item_target");
            let xfn = text("_menu_item_xfn");
            StoredItem {
                item_type,
                object,
                object_id: meta.get("_menu_item_object_id").and_then(id_of),
                url,
                parent: meta.get("_menu_item_menu_item_parent").and_then(id_of),
                target,
                classes: match meta.get("_menu_item_classes") {
                    Some(Value::Array(list)) => list.iter().map(text_of).collect(),
                    Some(other) => vec![text_of(other)],
                    None => Vec::new(),
                },
                xfn,
                post,
            }
        })
        .collect();

    let linked_posts = linked_posts(db, request, &stored).await?;
    let linked_terms = linked_terms(db, request, &stored).await?;
    let mut entries = Vec::with_capacity(stored.len());
    for item in stored {
        let resolved = match item.item_type.as_str() {
            "custom" => Some((String::new(), safe_url(&item.url))),
            "post_type" => item
                .object_id
                .and_then(|id| linked_posts.get(&id))
                .filter(|(post_type, _, _)| *post_type == item.object)
                .map(|(_, title, url)| (title.clone(), url.clone())),
            "taxonomy" => item
                .object_id
                .and_then(|id| linked_terms.get(&(item.object.clone(), id)))
                .cloned(),
            _ => None,
        };
        let Some((object_title, url)) = resolved else {
            continue;
        };
        let title = if item.post.title.is_empty() {
            object_title
        } else {
            item.post.title.clone()
        };
        entries.push(Entry {
            id: item.post.id,
            parent: item.parent.filter(|&parent| parent != item.post.id),
            title,
            url,
            item_type: item.item_type,
            object: item.object,
            object_id: item.object_id,
            target: sanitize_key(&item.target),
            xfn: clean_classes(&[item.xfn]).join(" "),
            attr_title: item.post.excerpt.clone(),
            description: item.post.content.clone(),
            classes: clean_classes(&item.classes),
        });
    }
    Ok(entries)
}

/// The posts that `post_type` items link to and the visitor can read: id => (type, title,
/// absolute link).
async fn linked_posts(
    db: &Database,
    request: &PageRequest<'_>,
    items: &[StoredItem],
) -> Result<HashMap<i64, (String, String, String)>, Error> {
    let ids: Vec<i64> = items
        .iter()
        .filter(|i| i.item_type == "post_type")
        .filter_map(|i| i.object_id)
        .collect();
    let candidates: Vec<Post> = posts_by_id(db, &ids)
        .await?
        .into_iter()
        .filter(|post| !NON_PUBLIC_TYPES.contains(&post.post_type.as_str()))
        .collect();
    let readable = visitor_readable(db, candidates).await?;
    let links = post_links(db, request.structure, &readable).await?;
    Ok(readable
        .into_iter()
        .zip(links)
        .map(|(post, link)| {
            (
                post.id,
                (
                    post.post_type,
                    post.title,
                    format!("{}{link}", request.home),
                ),
            )
        })
        .collect())
}

/// The terms that `taxonomy` items link to, of a taxonomy with archives: (taxonomy, term id) =>
/// (name, absolute link).
async fn linked_terms(
    db: &Database,
    request: &PageRequest<'_>,
    items: &[StoredItem],
) -> Result<HashMap<(String, i64), (String, String)>, Error> {
    let mut terms = Vec::new();
    for taxonomy in [Taxonomy::CATEGORY, Taxonomy::POST_TAG] {
        let mut ids: Vec<i64> = items
            .iter()
            .filter(|i| i.item_type == "taxonomy" && i.object == taxonomy.name)
            .filter_map(|i| i.object_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if !ids.is_empty() {
            terms.extend(terms_by_term_id(db, &taxonomy, &ids).await?);
        }
    }
    let links = term_links(db, request.structure, &terms).await?;
    Ok(terms
        .into_iter()
        .zip(links)
        .filter_map(|(term, link)| {
            Some((
                (term.taxonomy, term.term_id),
                (term.name, format!("{}{}", request.home, link?)),
            ))
        })
        .collect())
}

/// The posts with these ids, in no order.
async fn posts_by_id(db: &Database, ids: &[i64]) -> Result<Vec<Post>, Error> {
    let mut posts = Vec::new();
    for chunk in ids.chunks(IN_CHUNK) {
        posts.extend(
            Post::query()
                .where_in(Post::PRIMARY_KEY, chunk.to_vec())
                .get(db)
                .await?,
        );
    }
    Ok(posts)
}

/// The `_menu_item_*` meta of the posts `ids`: post id => key => value. A value that is not
/// valid JSON is left out; a repeated key keeps its first value.
async fn item_meta(
    db: &Database,
    ids: &[i64],
) -> Result<HashMap<i64, HashMap<String, Value>>, Error> {
    let mut meta: HashMap<i64, HashMap<String, Value>> = HashMap::new();
    for chunk in ids.chunks(IN_CHUNK) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let binds: Vec<Sql> = chunk.iter().map(|&id| Sql::from(id)).collect();
        let rows: Vec<(i64, String, String)> = raw::fetch_all(
            db,
            &format!(
                "SELECT post_id, meta_key, meta_value FROM post_meta \
                 WHERE post_id IN ({marks}) ORDER BY id"
            ),
            &binds,
        )
        .await?;
        for (post_id, key, value) in rows {
            if !key.starts_with("_menu_item_") {
                continue;
            }
            if let Ok(value) = serde_json::from_str(&value) {
                meta.entry(post_id).or_default().entry(key).or_insert(value);
            }
        }
    }
    Ok(meta)
}

/// What the request shows, to mark the current item: a post's id, or a term.
enum Queried<'a> {
    Post(i64),
    Term(&'a Term),
    Nothing,
}

fn queried(resolved: &Resolved) -> Queried<'_> {
    match resolved {
        Resolved::Single(post) | Resolved::Page(post) | Resolved::Attachment(post) => {
            Queried::Post(post.id)
        }
        Resolved::FrontPage {
            page: Some(page), ..
        }
        | Resolved::Home { page, .. } => Queried::Post(page.id),
        Resolved::Archive {
            archive: Archive::Category(term) | Archive::Tag(term) | Archive::Taxonomy { term, .. },
            ..
        } => Queried::Term(term),
        _ => Queried::Nothing,
    }
}

/// `url` without a fragment (unless it is only a fragment) and without trailing slashes, as
/// `_wp_menu_item_classes_by_context` compares addresses.
fn comparable(url: &str) -> &str {
    let url = match url.find('#') {
        Some(at) if at > 0 => &url[..at],
        _ => url,
    };
    url.trim_end_matches('/')
}

/// The tree of `entries`, with WordPress's classes and the current item marked.
fn build_tree(entries: Vec<Entry>, request: &PageRequest<'_>) -> Vec<NavMenuItem> {
    let by_id: HashMap<i64, usize> = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    // The current item, as `_wp_menu_item_classes_by_context` finds it.
    let queried = queried(request.resolved);
    let mut request_url = request.path.to_owned();
    if !request.query.is_empty() {
        request_url.push('?');
        request_url.push_str(request.query);
    }
    let absolute = format!("{}{request_url}", request.home);
    let here = [comparable(&absolute), comparable(&request_url)];
    let home = comparable(request.home);
    let is_current = |entry: &Entry| match entry.item_type.as_str() {
        "post_type" => matches!(queried, Queried::Post(id) if entry.object_id == Some(id)),
        "taxonomy" => matches!(queried, Queried::Term(term)
            if term.taxonomy == entry.object && entry.object_id == Some(term.term_id)),
        _ => !entry.url.is_empty() && here.contains(&comparable(&entry.url)),
    };
    let current: Vec<bool> = entries.iter().map(is_current).collect();
    // Every ancestor of a current item, and its parent.
    let mut ancestors: HashSet<usize> = HashSet::new();
    let mut parents: HashSet<usize> = HashSet::new();
    for (index, _) in current.iter().enumerate().filter(|(_, c)| **c) {
        let mut seen = HashSet::from([index]);
        let mut next = entries[index].parent.and_then(|p| by_id.get(&p).copied());
        if let Some(parent) = next {
            parents.insert(parent);
        }
        while let Some(at) = next.filter(|at| seen.insert(*at)) {
            ancestors.insert(at);
            next = entries[at].parent.and_then(|p| by_id.get(&p).copied());
        }
    }
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        match entry.parent {
            None => roots.push(index),
            Some(parent) => {
                if let Some(&at) = by_id.get(&parent) {
                    children.entry(at).or_default().push(index);
                }
            }
        }
    }

    let view = |index: usize, kids: Vec<NavMenuItem>| -> NavMenuItem {
        let entry = &entries[index];
        let page = entry.item_type == "post_type" && entry.object == "page";
        let mut classes = entry.classes.clone();
        classes.push("menu-item".to_owned());
        classes.push(format!("menu-item-type-{}", html_class(&entry.item_type)));
        classes.push(format!("menu-item-object-{}", html_class(&entry.object)));
        if entry.item_type == "custom" && !entry.url.is_empty() && comparable(&entry.url) == home {
            classes.push("menu-item-home".to_owned());
        }
        if current[index] {
            classes.push("current-menu-item".to_owned());
            if page {
                classes.push("page_item".to_owned());
                classes.push(format!("page-item-{}", entry.object_id.unwrap_or(0)));
                classes.push("current_page_item".to_owned());
            }
        }
        if parents.contains(&index) {
            classes.push("current-menu-parent".to_owned());
            if page {
                classes.push("current_page_parent".to_owned());
            }
        }
        if ancestors.contains(&index) {
            classes.push("current-menu-ancestor".to_owned());
            if page {
                classes.push("current_page_ancestor".to_owned());
            }
        }
        if !kids.is_empty() {
            classes.push("menu-item-has-children".to_owned());
        }
        classes.push(format!("menu-item-{}", entry.id));
        let rel = if entry.target == "_blank" && entry.xfn.is_empty() {
            "noopener".to_owned()
        } else {
            entry.xfn.clone()
        };
        NavMenuItem {
            id: entry.id,
            title: entry.title.clone(),
            url: entry.url.clone(),
            target: entry.target.clone(),
            rel,
            attr_title: entry.attr_title.clone(),
            description: entry.description.clone(),
            classes: classes.join(" "),
            current: current[index],
            aria_current: if current[index] { "page" } else { "" }.to_owned(),
            children: kids,
        }
    };

    /// Builds `index` and its children, depth first, marking what it shows.
    fn walk(
        index: usize,
        depth: usize,
        children: &HashMap<usize, Vec<usize>>,
        shown: &mut HashSet<usize>,
        view: &dyn Fn(usize, Vec<NavMenuItem>) -> NavMenuItem,
    ) -> NavMenuItem {
        shown.insert(index);
        let mut kids = Vec::new();
        if depth + 1 < MAX_MENU_DEPTH {
            for &child in children.get(&index).map(Vec::as_slice).unwrap_or(&[]) {
                if !shown.contains(&child) {
                    kids.push(walk(child, depth + 1, children, shown, view));
                }
            }
        }
        view(index, kids)
    }

    let mut shown = HashSet::new();
    let mut items: Vec<NavMenuItem> = roots
        .iter()
        .map(|&root| walk(root, 0, &children, &mut shown, &view))
        .collect();
    // Orphans (a parent left out, a cycle, too deep), at the top level in order, without their
    // children, as Walker::walk shows them.
    for index in 0..entries.len() {
        if !shown.contains(&index) {
            shown.insert(index);
            items.push(view(index, Vec::new()));
        }
    }
    items
}

/// `url` when it is safe in a link: relative, or `http`, `https`, `mailto` or `tel`; empty
/// otherwise, as `esc_url` empties a link with another protocol. Whitespace and control
/// characters are ignored when the scheme is read, as browsers ignore them (`java\tscript:`).
pub(crate) fn safe_url(url: &str) -> String {
    let url = url.trim();
    let cleaned: String = url
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let safe = match cleaned.find(':') {
        Some(colon) if !cleaned[..colon].contains(['/', '?', '#']) => {
            matches!(&cleaned[..colon], "http" | "https" | "mailto" | "tel")
        }
        _ => true,
    };
    if safe { url.to_owned() } else { String::new() }
}

/// Each class of `classes` (an entry may hold several, separated by whitespace) cleaned with
/// `sanitize_html_class`; empty ones dropped.
fn clean_classes(classes: &[String]) -> Vec<String> {
    classes
        .iter()
        .flat_map(|entry| entry.split_whitespace())
        .map(html_class)
        .filter(|class| !class.is_empty())
        .collect()
}

/// `sanitize_key`: lowercase ASCII letters, digits, `_` and `-`.
fn sanitize_key(key: &str) -> String {
    key.chars()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// A meta or option value as text: a string, or a number written out.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// A post or term id from a meta or option value: a positive whole number, or a string of one.
/// 0 (WordPress's "none") is `None`.
fn id_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|id| *id > 0)
}

/// Option `name`, with a value that is not valid JSON counted as unset.
async fn readable_option(db: &Database, name: &str) -> Result<Option<Value>, Error> {
    match get_option(db, name).await {
        Ok(value) => Ok(value),
        Err(MetaError::InvalidJson(_)) => Ok(None),
        Err(MetaError::Database(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_schemes_are_emptied() {
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "java\tscript:alert(1)",
            " javascript:alert(1)",
            "data:text/html,x",
            "vbscript:x",
            "file:///etc/passwd",
        ] {
            assert_eq!(safe_url(url), "", "{url:?}");
        }
        for url in [
            "https://example.com/a?b=c#d",
            "http://example.com",
            "mailto:a@example.com",
            "tel:+1555",
            "/about/",
            "about",
            "#top",
            "?s=x",
            "//cdn.example.com/x",
            "/a:b",
        ] {
            assert_eq!(safe_url(url), url, "{url:?}");
        }
    }

    #[test]
    fn addresses_compare_without_fragments_and_trailing_slashes() {
        assert_eq!(
            comparable("https://example.com/about/#team"),
            "https://example.com/about"
        );
        assert_eq!(comparable("#top"), "#top");
        assert_eq!(comparable("/"), "");
    }

    #[test]
    fn classes_and_keys_are_cleaned() {
        assert_eq!(
            clean_classes(&["a b!".to_owned(), "  ".to_owned(), "c%41d".to_owned()]),
            ["a", "b", "cd"]
        );
        assert_eq!(sanitize_key("_Blank\"><x"), "_blankx");
        assert_eq!(id_of(&json!("12")), Some(12));
        assert_eq!(id_of(&json!(0)), None);
        assert_eq!(id_of(&json!("x")), None);
    }
}
