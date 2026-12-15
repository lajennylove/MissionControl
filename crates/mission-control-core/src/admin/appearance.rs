//! The admin's Appearance screens besides Menus (see [`super::menus`]): Themes and Widgets, as
//! Ignite runtime resources listed under one Appearance entry in WordPress's submenu order
//! (Themes, Widgets, Menus; `wp-admin/menu`). Nothing here needs Rocket: the `mission-control`
//! crate registers them ([`register_appearance_resources`]) and declares the Appearance entry
//! ([`navigation::APPEARANCE_PARENT`]).
//!
//! # Themes ([`THEMES`], WordPress's `themes`)
//!
//! - The list is the themes folder: each folder with a valid `theme.toml` (and `index` view),
//!   with the theme's name, version, author and description from its manifest, sorted by name.
//!   A folder that is not a theme (no manifest, a manifest that does not parse, a child theme
//!   whose parent is missing) is left out and logged, where WordPress lists it under "Broken
//!   Themes". The active theme has an "Active" badge in the Status column.
//! - **Activate** (a row action, on every theme but the active one) is `switch_theme`: it sets
//!   the site's front theme with the `stylesheet` and `template` options, as WordPress does, moves
//!   the widgets of areas the new theme lacks to the inactive area, and nothing else. The admin theme (Ignite or WordPress) is a setting of each user and is not
//!   touched. The front end loads its theme at start, so the new theme shows on the front at the
//!   next start (see `mission_control::rocket_with_options`); the Themes and Widgets screens
//!   follow the option at once.
//! - A theme's row opens a read-only details page (its name, version, author and description),
//!   as WordPress's theme details overlay. There is no New and no Delete: installing and
//!   deleting themes are not part of this screen yet.
//! - The sidebar entry reads "Themes 2" with the number of installed themes that have an update
//!   available, and plain "Themes" with none, as WordPress's `Themes %s`. An update is an entry
//!   for the theme in the `update_themes` option with a `new_version` other than the installed
//!   version ([`UPDATE_THEMES`], [`themes_with_updates`]); nothing in Mission Control writes it
//!   yet. The label is computed on each admin request ([`refresh_themes_label`]).
//!
//! # Widgets ([`WIDGETS`], WordPress's `widgets`, classic widgets)
//!
//! - The list is the widget areas the **active** theme declares in `[sidebars]` (and its
//!   parent's), each with its number of widgets. The active theme is read at each request, so
//!   activating a theme changes the areas at once.
//! - An area's form has a repeater of widgets, in the area's order: its type ([`WIDGET_TYPES`]),
//!   its title and the settings of the types (the text, the number of posts, the flags).
//!   Adding a row adds a widget, moving a row reorders, editing a row edits the widget and
//!   removing a row deletes it (WordPress's Delete link). Settings that do not belong to the
//!   row's type are ignored. A row with a "Widget ID" keeps that widget (and the settings of
//!   its type this form does not show); a row without one is a new widget, numbered after the
//!   type's highest, as [`save_widget`] does.
//! - Widgets are stored as the front end reads them ([`crate::theme`]): the instances in
//!   `widget_{id_base}` and the order in `sidebars_widgets`. A widget of a type Mission Control
//!   does not render stays in its area, after the others. The save writes the instances, then
//!   the area, then removes the deleted instances; the options API has no transaction, so a
//!   database failure in the middle can leave an unused instance.
//! - **Inactive widgets** is listed last, as WordPress's Inactive widgets area: when a theme is
//!   activated ([`activate_theme`]), the widgets of areas the new theme does not declare move
//!   there, as WordPress's `switch_theme` does (`mc_inactive_widgets`), kept and not shown on the
//!   site; the areas with the same id keep their widgets, and nothing is deleted. Its form lists
//!   the widgets in the same repeater as the other areas, each with its own Delete, and they can
//!   be edited there. It has no Add a widget and no move controls, so a widget is not moved
//!   between areas on this screen; dragging an inactive widget back to a sidebar is not part of
//!   it either. A widget lives in one area, and removing it deletes it.
//!
//! Both screens need `edit_theme_options` to open (as `themes` and `widgets` do);
//! Activate needs `switch_themes`. Delete needs `delete_themes`, which WordPress grants to the
//! administrator only; an inactive theme is deleted from its row, and the active and the
//! default theme have no Delete. There is no New (`do_not_allow`, as the Your Profile entry).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ignite_core::{
    ActingUser, ActionAbility, ColumnDef, FieldDef, FieldKindDef, ListFilter, ListQuery, Operation,
    Page, RepeaterSettings, Row, RowAction, RuntimeData, RuntimeError, RuntimeFuture,
    RuntimeResource, ValidationError,
};
use orbit_orm::{Database, Error};
use serde_json::{Map, Value, json};

use super::managers::{list, not_found, page_of};
use super::settings::refused_save;
use super::{ScreenCaps, navigation};
use crate::content::{MetaError, get_option, set_option};
use crate::front::{DEFAULT_THEME, is_theme_slug, load_active_theme};
use crate::theme::{
    INACTIVE_AREA, MAX_RECENT_POSTS, Theme, WIDGET_TYPES, WidgetError, delete_widget, load_theme,
    move_orphaned_widgets, save_widget, set_inactive_widgets, set_sidebar_widgets,
    sidebars_widgets, split_widget_id, widget_instance,
};

/// The slug of the Themes screen.
pub const THEMES: &str = "themes";

/// The slug of the Widgets screen.
pub const WIDGETS: &str = "widgets";

/// The most widgets one area saves.
pub const MAX_WIDGETS_PER_AREA: usize = 100;

/// The longest widget title, in characters.
const MAX_TITLE: usize = 255;

/// The longest text of a Text widget, in characters.
const MAX_TEXT: usize = 65_535;

/// The default number of posts of a Recent Posts widget, as WordPress's.
const DEFAULT_POSTS: i64 = 5;

/// What opening a screen needs, as `themes` and `widgets` do.
const EDIT_THEME_OPTIONS: &str = "edit_theme_options";

/// What Activate needs, as `themes?action=activate`.
const SWITCH_THEMES: &str = "switch_themes";
/// The capability Delete theme needs: WordPress grants it to the administrator only
/// (`populate_roles_300`).
pub const DELETE_THEMES: &str = "delete_themes";

/// WordPress's own capability that nobody holds, so a screen has no New and no Delete.
const DO_NOT_ALLOW: &str = "do_not_allow";

// ----- Themes -----

/// The themes in `themes_dir`, sorted by name (without case), each loaded as the front end
/// loads one. A folder that cannot be loaded is logged and left out.
pub fn installed_themes(themes_dir: &Path) -> Vec<Theme> {
    let Ok(entries) = std::fs::read_dir(themes_dir) else {
        return Vec::new();
    };
    let mut themes = Vec::new();
    for entry in entries.flatten() {
        // A link is not followed: a theme is a folder in the themes folder.
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        match load_theme(&entry.path()) {
            Ok(theme) => themes.push(theme),
            Err(e) => log::warn!(
                "The folder `{}` is not listed on the Themes screen: {e}",
                entry.file_name().to_string_lossy()
            ),
        }
    }
    themes.sort_by_cached_key(|theme| {
        (
            theme.manifest().name.to_lowercase(),
            theme.slug().to_owned(),
        )
    });
    themes
}

/// The slug of the site's front theme: the `stylesheet` option, or the default theme when it is
/// unset or empty, as [`load_active_theme`] chooses it.
///
/// # Errors
///
/// Fails with the database's error. A stored value that is not text counts as unset.
pub async fn active_theme_slug(db: &Database) -> Result<String, Error> {
    let stored = match get_option(db, "stylesheet").await {
        Ok(value) => value,
        Err(MetaError::Database(e)) => return Err(e),
        Err(MetaError::InvalidJson(_)) => None,
    };
    Ok(stored
        .as_ref()
        .and_then(Value::as_str)
        .filter(|slug| !slug.is_empty())
        .map_or_else(|| DEFAULT_THEME.to_owned(), str::to_owned))
}

/// The option that holds the themes' available updates, as WordPress's `update_themes` transient
/// does: an object keyed by theme slug, each value an object with the `new_version` on offer,
/// such as `{"default": {"new_version": "1.1.0"}}`. Mission Control has no update feed for
/// themes yet, so nothing writes it but a site's own code.
pub const UPDATE_THEMES: &str = "update_themes";

/// How many installed themes have an update available: those whose entry in [`UPDATE_THEMES`]
/// has a `new_version` that is not the installed version (WordPress counts a newer one). An
/// entry for a theme that is not in the folder does not count.
///
/// # Errors
///
/// Fails with the database's error. A stored value that is not valid JSON counts as no updates.
pub async fn themes_with_updates(db: &Database, themes_dir: &Path) -> Result<usize, Error> {
    let stored = match get_option(db, UPDATE_THEMES).await {
        Ok(value) => value,
        Err(MetaError::Database(e)) => return Err(e),
        Err(MetaError::InvalidJson(_)) => None,
    };
    let Some(Value::Object(updates)) = stored else {
        return Ok(0);
    };
    Ok(installed_themes(themes_dir)
        .iter()
        .filter(|theme| {
            updates
                .get(theme.slug())
                .and_then(|entry| entry.get("new_version"))
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|new| {
                    !new.is_empty() && Some(new) != theme.manifest().version.as_deref()
                })
        })
        .count())
}

/// The Themes entry's label: "Themes", and "Themes 2" with the number of themes that have an
/// update, as WordPress's `Themes %s`; no number when there are none.
pub fn themes_label(updates: usize) -> String {
    if updates == 0 {
        "Themes".to_owned()
    } else {
        format!("Themes {updates}")
    }
}

/// Makes the Themes entry's label the current one: when the number of themes with an update is
/// not the one the registered resource shows, registers the resource again with the new label.
/// Call it before each admin request, so the sidebar is live as WordPress's is.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn refresh_themes_label(db: &Database, themes_dir: &Path) -> Result<(), Error> {
    // So two requests do not both swap the resource.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let label = themes_label(themes_with_updates(db, themes_dir).await?);
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = ignite_core::runtime_resource(THEMES)
        .map(|registered| registered.resource().navigation_label.clone());
    // Only a resource this app registered (it has a label) is replaced.
    if shown.as_ref().is_some_and(|s| s.as_deref() != Some(&label)) {
        let _ = ignite_core::unregister_runtime(THEMES);
        if let Err(e) = ignite_core::register_runtime(themes_resource(themes_dir, &label)) {
            log::error!("The Themes entry could not be updated: {e}");
        }
    }
    Ok(())
}

/// Why a theme was not activated.
#[derive(Debug)]
pub enum ActivateError {
    /// No theme with this slug is in the themes folder (or it cannot be loaded).
    NotInstalled,
    /// The database refused a query.
    Database(Error),
}

impl std::fmt::Display for ActivateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("That theme is not installed."),
            Self::Database(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ActivateError {}

/// Why [`delete_theme`] refused or failed.
#[derive(Debug)]
pub enum DeleteThemeError {
    /// No theme with this slug is in the themes folder.
    NotInstalled,
    /// The active theme: activate another theme first. WordPress refuses it too.
    Active,
    /// The default theme, which is never deleted (WordPress's `WP_DEFAULT_THEME`).
    Default,
    /// The user lacks `delete_themes` (WordPress grants it to the administrator only).
    NotAllowed,
    /// The database refused a query.
    Database(Error),
    /// The deletion could not be recorded, so the theme is kept.
    Record(String),
    /// The folder could not be removed. The theme is recorded as deleted, so it is not restored.
    Io(String),
}

impl std::fmt::Display for DeleteThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("That theme is not installed."),
            Self::Active => {
                f.write_str("The active theme cannot be deleted. Activate another theme first.")
            }
            Self::Default => f.write_str("The default theme cannot be deleted."),
            Self::NotAllowed => f.write_str("You are not allowed to delete themes."),
            Self::Database(e) => e.fmt(f),
            Self::Record(e) => write!(f, "The theme could not be recorded as deleted: {e}"),
            Self::Io(e) => write!(f, "The theme's folder could not be removed: {e}"),
        }
    }
}

impl std::error::Error for DeleteThemeError {}

/// Deletes the inactive theme `slug` of `themes_dir`, as WordPress's Delete theme does: the
/// active theme and the default theme are refused. The deletion is recorded first (see
/// [`crate::bundle`]), so a bundled theme the owner deleted is never restored at start-up, and
/// then the folder is removed. The caller asks the owner to confirm first.
///
/// # Errors
///
/// [`DeleteThemeError`]: not installed, active, default, or a database, record or file-system
/// failure. A theme whose record failed is kept.
pub async fn delete_theme(
    db: &Database,
    themes_dir: &Path,
    slug: &str,
    user: &ActingUser,
) -> Result<(), DeleteThemeError> {
    if !user.can(DELETE_THEMES) {
        return Err(DeleteThemeError::NotAllowed);
    }
    let folder = themes_dir.join(slug);
    let is_folder = folder.symlink_metadata().is_ok_and(|meta| meta.is_dir());
    if !is_theme_slug(slug) || !is_folder {
        return Err(DeleteThemeError::NotInstalled);
    }
    if slug == DEFAULT_THEME {
        return Err(DeleteThemeError::Default);
    }
    if active_theme_slug(db)
        .await
        .map_err(DeleteThemeError::Database)?
        == slug
    {
        return Err(DeleteThemeError::Active);
    }
    crate::bundle::record_deleted(db, "theme", slug)
        .await
        .map_err(|e| DeleteThemeError::Record(e.to_string()))?;
    std::fs::remove_dir_all(&folder).map_err(|e| DeleteThemeError::Io(e.to_string()))?;
    Ok(())
}

/// Makes the theme `slug` of `themes_dir` the site's front theme, as WordPress's `switch_theme`
/// does: the `stylesheet` option is the theme's slug and the `template` option its parent's (its
/// own slug for a theme without a parent). No other option and no user setting changes, so the
/// admin themes are left as they are.
///
/// # Errors
///
/// [`ActivateError::NotInstalled`] when the folder holds no loadable theme of this slug, or the
/// database's error.
pub async fn activate_theme(
    db: &Database,
    themes_dir: &Path,
    slug: &str,
) -> Result<Theme, ActivateError> {
    let theme = installed_themes(themes_dir)
        .into_iter()
        .find(|theme| theme.slug() == slug)
        .ok_or(ActivateError::NotInstalled)?;
    let template = theme
        .parent()
        .map_or_else(|| theme.slug().to_owned(), |p| p.slug().to_owned());
    let database = |e: MetaError| match e {
        MetaError::Database(e) => ActivateError::Database(e),
        MetaError::InvalidJson(e) => ActivateError::Database(refused_save(&e.to_string())),
    };
    set_option(db, "template", &json!(template))
        .await
        .map_err(database)?;
    set_option(db, "stylesheet", &json!(theme.slug()))
        .await
        .map_err(database)?;
    // The widgets of areas the new theme does not declare go to the inactive area, kept.
    let declared: Vec<String> = theme.sidebars().into_iter().map(|s| s.id).collect();
    let declared: Vec<&str> = declared.iter().map(String::as_str).collect();
    move_orphaned_widgets(db, &declared)
        .await
        .map_err(|e| match e {
            WidgetError::Database(e) => ActivateError::Database(e),
            other => ActivateError::Database(refused_save(&other.to_string())),
        })?;
    Ok(theme)
}

const T_SLUG: &str = "slug";
const T_NAME: &str = "name";
const T_VERSION: &str = "version";
const T_AUTHOR: &str = "author";
const T_DESCRIPTION: &str = "description";
const T_ACTIVE: &str = "active";
/// Whether the theme can be deleted: inactive, and not the default (the built-in Delete hides
/// on the rows where this is false).
const T_DELETABLE: &str = "deletable";
const COL_T_NAME: &str = "col_name";
const COL_T_VERSION: &str = "col_version";
const COL_T_AUTHOR: &str = "col_author";
const COL_T_DESCRIPTION: &str = "col_description";
const COL_T_STATUS: &str = "col_status";

/// The text of the Status column of the active theme.
const ACTIVE_LABEL: &str = "Active";

fn field(name: &str, label: &str, kind: FieldKindDef, required: bool) -> FieldDef {
    FieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required,
    }
}

fn column(key: &str, label: &str, sortable: bool, searchable: bool) -> ColumnDef {
    ColumnDef {
        key: key.to_owned(),
        label: label.to_owned(),
        sortable,
        searchable,
    }
}

/// The Themes screen as an Ignite runtime resource over the themes in `themes_dir`, with
/// `label` in the sidebar (see [`themes_label`], kept current by [`refresh_themes_label`]).
pub fn themes_resource(themes_dir: &Path, label: &str) -> RuntimeResource {
    let activate_dir = Arc::new(themes_dir.to_path_buf());
    let delete_dir = Arc::clone(&activate_dir);
    let mut resource = RuntimeResource::new(THEMES, "Themes", "Theme", ThemesData::new(themes_dir))
        .record_route_key_name(T_SLUG)
        // A theme's page shows its details and has no Save.
        .read_only_when(|_| true)
        // WordPress's Delete theme: an inactive theme that is not the default. The built-in
        // Delete does the deletion (see `ThemesData::delete_by_key_for`), and it is hidden, and
        // refused, on the other rows.
        .hide_default_delete_when(ListFilter::new().where_eq(T_DELETABLE, false))
        .row_action(
            RowAction::make("activate")
                .label("Activate")
                .hidden(|row| row.get(T_ACTIVE) == Some(&Value::Bool(true)))
                .action(move |db, _user, _id, record| {
                    let themes_dir = Arc::clone(&activate_dir);
                    Box::pin(async move {
                        let slug = record
                            .get(T_SLUG)
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        match activate_theme(db, &themes_dir, slug).await {
                            Ok(_) => Ok(Ok(())),
                            Err(ActivateError::NotInstalled) => {
                                Ok(Err(ActivateError::NotInstalled.to_string()))
                            }
                            Err(ActivateError::Database(e)) => Err(e),
                        }
                    })
                })
                .success_notification_title("New theme activated."),
        )
        // WordPress's Delete theme, from the theme's details: `delete_themes` (the
        // administrator), an inactive theme that is not the default, and confirmed first.
        .row_action(
            RowAction::make("delete")
                .label("Delete")
                .authorize(ActionAbility::Delete)
                .requires_confirmation()
                .modal_description(
                    "Delete this theme's files? The theme will not come back at start-up. This \
                     cannot be undone.",
                )
                .hidden(|row| row.get(T_DELETABLE) == Some(&Value::Bool(false)))
                .action(move |db, user, _id, record| {
                    let themes_dir = Arc::clone(&delete_dir);
                    Box::pin(async move {
                        let slug = record
                            .get(T_SLUG)
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        match delete_theme(db, &themes_dir, slug, user).await {
                            Ok(()) => Ok(Ok(())),
                            Err(DeleteThemeError::Database(e)) => Err(e),
                            Err(other) => Ok(Err(other.to_string())),
                        }
                    })
                })
                .success_notification_title("Theme deleted."),
        )
        .badge(COL_T_STATUS);
    resource.fields = vec![
        field(T_NAME, "Name", FieldKindDef::Text, false),
        field(T_VERSION, "Version", FieldKindDef::Text, false),
        field(T_AUTHOR, "Author", FieldKindDef::Text, false),
        field(T_DESCRIPTION, "Description", FieldKindDef::Textarea, false),
    ];
    resource.columns = vec![
        column(COL_T_NAME, "Name", true, true),
        column(COL_T_VERSION, "Version", true, false),
        column(COL_T_AUTHOR, "Author", true, true),
        column(COL_T_DESCRIPTION, "Description", false, true),
        column(COL_T_STATUS, "Status", false, false),
    ];
    place_under_appearance(&mut resource, navigation::THEMES_POSITION);
    resource.navigation_label = Some(label.to_owned());
    ScreenCaps {
        view: EDIT_THEME_OPTIONS,
        create: DO_NOT_ALLOW,
        update: SWITCH_THEMES,
        delete: DELETE_THEMES,
    }
    .apply(resource)
}

/// Lists `resource` in the Appearance entry at `position`, without a New link.
pub(crate) fn place_under_appearance(resource: &mut RuntimeResource, position: i32) {
    navigation::place(resource, position, navigation::APPEARANCE_ICON);
    resource.navigation_parent_item = Some(navigation::APPEARANCE_PARENT.to_owned());
    resource.navigation_create_item = false;
}

/// Where the Themes screen's records live: the themes folder. See the [module](self).
#[derive(Debug, Clone)]
pub struct ThemesData {
    themes_dir: Arc<PathBuf>,
}

impl ThemesData {
    /// The data of the Themes screen over the themes in `themes_dir`.
    pub fn new(themes_dir: &Path) -> Self {
        Self {
            themes_dir: Arc::new(themes_dir.to_path_buf()),
        }
    }

    fn row_of(theme: &Theme, active: &str) -> Row {
        let manifest = theme.manifest();
        let text = |value: &Option<String>| json!(value.clone().unwrap_or_default());
        let is_active = theme.slug() == active;
        let mut row = Row::new();
        row.insert(T_SLUG.into(), json!(theme.slug()));
        row.insert(T_ACTIVE.into(), json!(is_active));
        row.insert(
            T_DELETABLE.into(),
            json!(!is_active && theme.slug() != DEFAULT_THEME),
        );
        row.insert(T_NAME.into(), json!(manifest.name));
        row.insert(T_VERSION.into(), text(&manifest.version));
        row.insert(T_AUTHOR.into(), text(&manifest.author));
        row.insert(T_DESCRIPTION.into(), text(&manifest.description));
        row.insert(COL_T_NAME.into(), json!(manifest.name));
        row.insert(COL_T_VERSION.into(), text(&manifest.version));
        row.insert(COL_T_AUTHOR.into(), text(&manifest.author));
        row.insert(COL_T_DESCRIPTION.into(), text(&manifest.description));
        row.insert(
            COL_T_STATUS.into(),
            json!(if is_active { ACTIVE_LABEL } else { "" }),
        );
        row
    }

    async fn rows(&self, db: &Database) -> Result<Vec<Row>, Error> {
        let active = active_theme_slug(db).await?;
        Ok(installed_themes(&self.themes_dir)
            .iter()
            .map(|theme| Self::row_of(theme, &active))
            .collect())
    }
}

impl RuntimeData for ThemesData {
    fn list<'a>(&'a self, db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            Ok(page_of(
                self.rows(db).await?,
                query,
                &[COL_T_NAME, COL_T_AUTHOR, COL_T_DESCRIPTION],
                COL_T_NAME,
            ))
        })
    }

    fn find<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, Option<Row>> {
        // The themes are addressed by their slug, never by a number.
        Box::pin(async { Ok(None) })
    }

    fn find_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            Ok(self
                .rows(db)
                .await?
                .into_iter()
                .find(|row| row.get(T_SLUG).and_then(Value::as_str) == Some(key)))
        })
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(not_found()) })
    }

    fn update<'a>(&'a self, _db: &'a Database, _id: i64, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(not_found()) })
    }

    fn delete<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    /// Deletes the theme `key` (its slug), as WordPress's Delete theme: one row when it is
    /// deleted. A refusal (not allowed, active, default, not installed) deletes nothing and
    /// returns 0; the caller has already checked the ability and the row's visibility.
    fn delete_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, u64> {
        Box::pin(async move {
            match delete_theme(db, &self.themes_dir, key, user).await {
                Ok(()) => Ok(1),
                Err(DeleteThemeError::Database(e)) => Err(e),
                Err(_) => Ok(0),
            }
        })
    }
}

// ----- Widgets -----

const W_AREA: &str = "area";
const W_NAME: &str = "name";
const W_WIDGETS: &str = "widgets";
const COL_W_NAME: &str = "col_name";
const COL_W_ID: &str = "col_id";
const COL_W_WIDGETS: &str = "col_widgets";

const R_ID: &str = "widget_id";
const R_TYPE: &str = "type";
const R_TITLE: &str = "title";
const R_TEXT: &str = "text";
const R_NUMBER: &str = "number";
const R_SHOW_DATE: &str = "show_date";
const R_COUNT: &str = "count";
const R_HIERARCHICAL: &str = "hierarchical";

/// The name of the inactive area in the list.
const INACTIVE_NAME: &str = "Inactive widgets";

/// Whether the form is the inactive area's.
fn is_inactive(form: &ignite_core::FormContext<'_>) -> bool {
    form.record()
        .and_then(|row| row.get(W_AREA))
        .and_then(Value::as_str)
        == Some(INACTIVE_AREA)
}

/// The label of a widget type in the type select, as WordPress's core widgets are named.
fn widget_type_label(id_base: &str) -> &'static str {
    match id_base {
        "text" => "Text",
        "recent-posts" => "Recent Posts",
        "categories" => "Categories",
        "search" => "Search",
        _ => "Widget",
    }
}

/// The Widgets screen as an Ignite runtime resource over the widget areas of the active theme
/// of `themes_dir`.
pub fn widgets_resource(themes_dir: &Path) -> RuntimeResource {
    let row = vec![
        field(
            R_ID,
            "Widget ID (leave blank for a new widget)",
            FieldKindDef::Text,
            false,
        ),
        field(
            R_TYPE,
            "Widget type",
            FieldKindDef::Select(
                WIDGET_TYPES
                    .iter()
                    .map(|t| ((*t).to_owned(), widget_type_label(t).to_owned()))
                    .collect(),
            ),
            true,
        ),
        field(R_TITLE, "Title", FieldKindDef::Text, false),
        field(R_TEXT, "Text (Text widget)", FieldKindDef::Textarea, false),
        field(
            R_NUMBER,
            "Number of posts to show (Recent Posts widget)",
            FieldKindDef::Number,
            false,
        ),
        field(
            R_SHOW_DATE,
            "Display post date? (Recent Posts widget)",
            FieldKindDef::Checkbox,
            false,
        ),
        field(
            R_COUNT,
            "Show post counts (Categories widget)",
            FieldKindDef::Checkbox,
            false,
        ),
        field(
            R_HIERARCHICAL,
            "Show hierarchy (Categories widget)",
            FieldKindDef::Checkbox,
            false,
        ),
    ];
    let mut resource = RuntimeResource::new(
        WIDGETS,
        "Widgets",
        "Widget Area",
        WidgetsData::new(themes_dir),
    )
    .record_route_key_name(W_AREA)
    .disabled_on(W_NAME, &[Operation::Edit])
    .repeater(
        W_WIDGETS,
        RepeaterSettings::new()
            .max_items(MAX_WIDGETS_PER_AREA)
            .item_label(R_TITLE)
            .add_action_label("Add a widget")
            // WordPress's Inactive widgets area: each widget can be edited and deleted, but
            // there is no Add a widget and no move controls. Its widgets are kept for the area
            // they belonged to and are never rendered.
            .addable_when(|form| !is_inactive(form))
            .reorderable_when(|form| !is_inactive(form)),
    );
    resource.fields = vec![
        field(W_NAME, "Widget area", FieldKindDef::Text, false),
        field(W_WIDGETS, "Widgets", FieldKindDef::Repeater(row), false),
    ];
    resource.columns = vec![
        column(COL_W_NAME, "Widget area", true, true),
        column(COL_W_ID, "ID", true, true),
        column(COL_W_WIDGETS, "Widgets", true, false),
    ];
    place_under_appearance(&mut resource, navigation::WIDGETS_POSITION);
    ScreenCaps {
        view: EDIT_THEME_OPTIONS,
        create: DO_NOT_ALLOW,
        update: EDIT_THEME_OPTIONS,
        delete: DO_NOT_ALLOW,
    }
    .apply(resource)
}

/// Registers the Themes and Widgets screens with Ignite. Returns the slugs registered and the
/// refusals (a slug another registration holds).
pub fn register_appearance_resources(
    themes_dir: &Path,
    updates: usize,
) -> (Vec<&'static str>, Vec<RuntimeError>) {
    let mut registered = Vec::new();
    let mut refused = Vec::new();
    for (slug, resource) in [
        (THEMES, themes_resource(themes_dir, &themes_label(updates))),
        (WIDGETS, widgets_resource(themes_dir)),
    ] {
        match ignite_core::register_runtime(resource) {
            Ok(()) => registered.push(slug),
            Err(e) => refused.push(e),
        }
    }
    (registered, refused)
}

/// Where the Widgets screen's records live: the active theme's widget areas, and the widget
/// options. See the [module](self).
#[derive(Debug, Clone)]
pub struct WidgetsData {
    themes_dir: Arc<PathBuf>,
}

/// A refusal shown under the widgets.
fn refusal(message: impl Into<String>) -> ValidationError {
    ValidationError::with_messages([(W_WIDGETS, message.into())])
}

fn widget_error(e: WidgetError) -> Error {
    match e {
        WidgetError::Database(e) => e,
        other => refused_save(&other.to_string()),
    }
}

fn as_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn as_flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(s)) => !matches!(s.trim(), "" | "0" | "false" | "off"),
        _ => false,
    }
}

fn as_number(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl WidgetsData {
    /// The data of the Widgets screen over the widget areas of the active theme of
    /// `themes_dir`.
    pub fn new(themes_dir: &Path) -> Self {
        Self {
            themes_dir: Arc::new(themes_dir.to_path_buf()),
        }
    }

    async fn theme(&self, db: &Database) -> Result<Theme, Error> {
        load_active_theme(db, &self.themes_dir)
            .await
            .map_err(|e| refused_save(&e.to_string()))
    }

    /// The form row of one stored widget of a type the form shows.
    fn widget_row(widget_id: &str, id_base: &str, instance: &Map<String, Value>) -> Value {
        let number = as_number(instance.get("number"))
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_POSTS)
            .min(MAX_RECENT_POSTS);
        json!({
            R_ID: widget_id,
            R_TYPE: id_base,
            R_TITLE: as_text(instance.get("title")),
            R_TEXT: as_text(instance.get("text")),
            R_NUMBER: number,
            R_SHOW_DATE: as_flag(instance.get("show_date")),
            R_COUNT: as_flag(instance.get("count")),
            R_HIERARCHICAL: as_flag(instance.get("hierarchical")),
        })
    }

    /// The row of the area `id` of `theme`, with its widgets in order.
    async fn area_row(
        db: &Database,
        id: &str,
        name: &str,
        assigned: &[String],
    ) -> Result<Row, Error> {
        let mut widgets = Vec::new();
        for widget_id in assigned {
            let Some((id_base, _)) = split_widget_id(widget_id) else {
                continue;
            };
            if !WIDGET_TYPES.contains(&id_base) {
                continue;
            }
            if let Some((id_base, instance)) = widget_instance(db, widget_id).await? {
                widgets.push(Self::widget_row(widget_id, &id_base, &instance));
            }
        }
        let mut row = Row::new();
        row.insert(W_AREA.into(), json!(id));
        row.insert(W_NAME.into(), json!(name));
        row.insert(COL_W_NAME.into(), json!(name));
        row.insert(COL_W_ID.into(), json!(id));
        row.insert(COL_W_WIDGETS.into(), json!(widgets.len()));
        row.insert(W_WIDGETS.into(), Value::Array(widgets));
        Ok(row)
    }

    async fn rows(&self, db: &Database) -> Result<Vec<Row>, Error> {
        let theme = self.theme(db).await?;
        let assigned = sidebars_widgets(db).await?;
        let mut rows = Vec::new();
        for sidebar in theme.sidebars() {
            let ids = assigned.get(&sidebar.id).map_or(&[][..], Vec::as_slice);
            rows.push(Self::area_row(db, &sidebar.id, &sidebar.name, ids).await?);
        }
        // WordPress's "Inactive Widgets", last: where the widgets of areas the theme does not
        // declare were moved.
        let ids = assigned.get(INACTIVE_AREA).map_or(&[][..], Vec::as_slice);
        rows.push(Self::area_row(db, INACTIVE_AREA, INACTIVE_NAME, ids).await?);
        Ok(rows)
    }

    async fn area(&self, db: &Database, key: &str) -> Result<Option<Row>, Error> {
        Ok(self
            .rows(db)
            .await?
            .into_iter()
            .find(|row| row.get(W_AREA).and_then(Value::as_str) == Some(key)))
    }

    /// The instance a form row saves, over the stored one's other settings.
    fn instance_of(
        id_base: &str,
        row: &Map<String, Value>,
        stored: Option<Map<String, Value>>,
    ) -> Result<Value, String> {
        let title = as_text(row.get(R_TITLE)).trim().to_owned();
        if title.chars().count() > MAX_TITLE {
            return Err(format!("A widget title is at most {MAX_TITLE} characters."));
        }
        let mut instance = stored.unwrap_or_default();
        instance.insert("title".into(), json!(title));
        match id_base {
            "text" => {
                let text = as_text(row.get(R_TEXT));
                if text.chars().count() > MAX_TEXT {
                    return Err(format!("A text widget is at most {MAX_TEXT} characters."));
                }
                instance.insert("text".into(), json!(text));
                // WordPress's Text widget keeps `filter` (paragraphs) on by default.
                instance.insert("filter".into(), json!(true));
            }
            "recent-posts" => {
                let number = as_number(row.get(R_NUMBER))
                    .filter(|n| *n > 0)
                    .unwrap_or(DEFAULT_POSTS)
                    .min(MAX_RECENT_POSTS);
                instance.insert("number".into(), json!(number));
                instance.insert("show_date".into(), json!(as_flag(row.get(R_SHOW_DATE))));
            }
            "categories" => {
                instance.insert("count".into(), json!(as_flag(row.get(R_COUNT))));
                instance.insert(
                    "hierarchical".into(),
                    json!(as_flag(row.get(R_HIERARCHICAL))),
                );
            }
            _ => {}
        }
        Ok(Value::Object(instance))
    }

    /// Saves the widgets of the area `key` from the form's repeater rows.
    async fn save_area(
        &self,
        db: &Database,
        key: &str,
        input: &Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let theme = self.theme(db).await?;
        // The inactive area is not a sidebar the theme declares, but its widgets can be deleted.
        if key != INACTIVE_AREA && !theme.sidebars().iter().any(|s| s.id == key) {
            return Err(not_found());
        }
        // A form that sends no widgets (a field the screen did not show) changes nothing.
        let Some(rows) = list(input, W_WIDGETS) else {
            return self.area(db, key).await?.map(Ok).ok_or_else(not_found);
        };
        if rows.len() > MAX_WIDGETS_PER_AREA {
            return Ok(Err(refusal(format!(
                "An area holds at most {MAX_WIDGETS_PER_AREA} widgets."
            ))));
        }
        let assigned = sidebars_widgets(db).await?.remove(key).unwrap_or_default();
        // Everything is checked before anything is written.
        let mut planned = Vec::new();
        let mut used = HashSet::new();
        for (index, item) in rows.iter().enumerate() {
            let n = index + 1;
            let Value::Object(row) = item else {
                return Ok(Err(refusal(format!("Widget {n} is not a widget."))));
            };
            let id_base = as_text(row.get(R_TYPE));
            if !WIDGET_TYPES.contains(&id_base.as_str()) {
                return Ok(Err(refusal(format!(
                    "Widget {n} has no known widget type."
                ))));
            }
            // A row keeps its widget when the id is one of this area's widgets of the same
            // type, not claimed by an earlier row; any other row is a new widget.
            let given = as_text(row.get(R_ID)).trim().to_owned();
            let existing = split_widget_id(&given)
                .filter(|(base, _)| *base == id_base)
                .filter(|_| assigned.contains(&given) && used.insert(given.clone()))
                .map(|(_, number)| number);
            let stored = match existing {
                Some(_) => widget_instance(db, &given).await?.map(|(_, i)| i),
                None => None,
            };
            let instance = match Self::instance_of(&id_base, row, stored) {
                Ok(instance) => instance,
                Err(message) => return Ok(Err(refusal(format!("Widget {n}: {message}")))),
            };
            planned.push((id_base, existing, instance));
        }
        let mut ids = Vec::new();
        for (id_base, number, instance) in &planned {
            ids.push(
                save_widget(db, id_base, *number, instance)
                    .await
                    .map_err(widget_error)?,
            );
        }
        // A widget of a type this screen does not show stays in the area, after the others.
        let kept_unknown: Vec<&String> = assigned
            .iter()
            .filter(|id| split_widget_id(id).is_none_or(|(base, _)| !WIDGET_TYPES.contains(&base)))
            .collect();
        let all: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .chain(kept_unknown.iter().map(|id| id.as_str()))
            .collect();
        if key == INACTIVE_AREA {
            set_inactive_widgets(db, &all).await.map_err(widget_error)?;
        } else {
            set_sidebar_widgets(db, key, &all)
                .await
                .map_err(widget_error)?;
        }
        for gone in assigned
            .iter()
            .filter(|id| !ids.contains(id) && !kept_unknown.contains(id))
        {
            delete_widget(db, gone).await.map_err(widget_error)?;
        }
        self.area(db, key).await?.map(Ok).ok_or_else(not_found)
    }
}

impl RuntimeData for WidgetsData {
    fn list<'a>(&'a self, db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            // The areas stay in the theme's order unless the user sorts the list.
            let mut page = page_of(
                self.rows(db).await?,
                query,
                &[COL_W_NAME, COL_W_ID],
                COL_W_NAME,
            );
            if query.sort.is_none() {
                let order: Vec<String> = self
                    .rows(db)
                    .await?
                    .iter()
                    .filter_map(|row| row.get(W_AREA).and_then(Value::as_str).map(str::to_owned))
                    .collect();
                page.rows.sort_by_key(|row| {
                    let id = row.get(W_AREA).and_then(Value::as_str).unwrap_or_default();
                    order.iter().position(|o| o == id)
                });
            }
            Ok(page)
        })
    }

    fn find<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, Option<Row>> {
        // The areas are addressed by their id, never by a number.
        Box::pin(async { Ok(None) })
    }

    fn find_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(self.area(db, key))
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(not_found()) })
    }

    fn update<'a>(&'a self, _db: &'a Database, _id: i64, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(not_found()) })
    }

    fn try_update_by_key_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(async move { self.save_area(db, key, &input).await })
    }

    fn delete<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}
