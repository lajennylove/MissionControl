//! The Plugins screen, WordPress's `plugins.php`: an Ignite runtime resource over the plugins
//! installed in the plugins folder, in the Site group at WordPress's position (65), in both
//! admin themes. Nothing here duplicates the lifecycle: the screen calls [`Plugins`]
//! (`install`, `activate`, `deactivate`, `delete`), which checks, loads and runs the plugins.
//!
//! - **The list:** each folder with a valid `plugin.toml`, sorted by name: its name, version,
//!   author, description and licence, and a Status column ("Active" or "Inactive"). A folder
//!   that is not a plugin is left out and logged.
//! - **Activate** (inactive plugins) and **Deactivate** (active ones) call the lifecycle with
//!   the signed-in user acting, as WordPress's `activate_plugin()` and `deactivate_plugins()`
//!   do, and need `activate_plugins`. A refusal (the plugin traps, asks for a newer plugin API,
//!   fails its migrations) is shown as the notice, and the plugin stays inactive.
//! - **Delete** (inactive plugins only, as WordPress hides it for an active one) asks first and
//!   needs `delete_plugins`. It removes the plugin's folder and keeps its database tables, as
//!   WordPress's `delete_plugins` keeps its options unless the plugin's own uninstall removes
//!   them.
//! - **Settings** is a link to the plugin's own screen, shown on an active plugin whose
//!   manifest declares `settings_url`.
//! - **Install** takes a zip: the `mission-control` crate adds the upload form to the screen and
//!   its route, which call [`Plugins::install`]; it needs `install_plugins`. The plugin is
//!   installed inactive.
//!
//! Opening the screen needs `activate_plugins`; there is no New and no edit form (a plugin's page
//! shows its details and has no Save).

use std::sync::Arc;

use ignite_core::{
    ActingUser, ActionAbility, ActionResult, BadgeColor, ColumnDef, FieldDef, FieldKindDef,
    ListFilter, ListQuery, Page, Row, RowAction, RuntimeData, RuntimeError, RuntimeFuture,
    RuntimeResource,
};
use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::managers::{not_found, page_of};
use super::{ScreenCaps, navigation};
use crate::plugins::{InstalledPlugin, Plugins};
use crate::users::UserRoles;

/// The slug of the Plugins screen.
pub const PLUGINS: &str = "plugins";

/// What opening the screen and activating a plugin need, as `plugins.php` does.
pub const ACTIVATE_PLUGINS: &str = "activate_plugins";

/// What installing a plugin needs, as `plugin-install.php` does.
pub const INSTALL_PLUGINS: &str = "install_plugins";

/// What deleting a plugin needs, as `delete_plugins` does.
pub const DELETE_PLUGINS: &str = "delete_plugins";

/// The admin's path, for the settings links.
const ADMIN_PATH: &str = "/mc-admin";

const DO_NOT_ALLOW: &str = "do_not_allow";

const SLUG: &str = "slug";
const ACTIVE: &str = "active";
const NAME: &str = "name";
const VERSION: &str = "version";
const AUTHOR: &str = "author";
const DESCRIPTION: &str = "description";
const LICENSE: &str = "license";
const SETTINGS_PATH: &str = "settings_path";
const COL_NAME: &str = "col_name";
const COL_VERSION: &str = "col_version";
const COL_AUTHOR: &str = "col_author";
const COL_DESCRIPTION: &str = "col_description";
const COL_LICENSE: &str = "col_license";
const COL_STATUS: &str = "col_status";

/// The Status column's text for an active plugin.
pub const ACTIVE_LABEL: &str = "Active";
/// The Status column's text for an inactive plugin.
pub const INACTIVE_LABEL: &str = "Inactive";

/// What the screen's data and actions use: the plugins and the roles provider of the app that
/// registered it last. Ignite's registry is the process's, not the app's, so the resource reads
/// them here at each request instead of holding them: a second app in the process (a test)
/// replaces them and the screen follows it, where a held `Arc` would keep the first app's
/// database.
struct Context {
    plugins: Arc<Plugins>,
    roles: Arc<dyn UserRoles>,
}

static CONTEXT: std::sync::RwLock<Option<Context>> = std::sync::RwLock::new(None);

fn context() -> Option<(Arc<Plugins>, Arc<dyn UserRoles>)> {
    let guard = CONTEXT.read().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .map(|c| (Arc::clone(&c.plugins), Arc::clone(&c.roles)))
}

fn field(name: &str, label: &str, kind: FieldKindDef) -> FieldDef {
    FieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required: false,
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

/// The Plugins screen as an Ignite runtime resource. It works on the plugins and roles given to
/// the last [`register_plugins_resource`].
pub fn plugins_resource() -> RuntimeResource {
    let mut resource = RuntimeResource::new(
        PLUGINS,
        "Plugins",
        "Plugin",
        PluginsData,
    )
    .record_route_key_name(SLUG)
    .read_only_when(|_| true)
    .row_action(
        RowAction::make("settings")
            .label("Settings")
            .url(format!("{}/{{{SETTINGS_PATH}}}", ADMIN_PATH))
            .visible(|row| !text(row, SETTINGS_PATH).is_empty()),
    )
    .row_action(
        RowAction::make("activate")
            .label("Activate")
            .hidden(is_active)
            .action(|db, user, _id, record| toggle(true, db, user, record))
            .success_notification_title("Plugin activated."),
    )
    .row_action(
        RowAction::make("deactivate")
            .label("Deactivate")
            .visible(is_active)
            .action(|db, user, _id, record| toggle(false, db, user, record))
            .success_notification_title("Plugin deactivated."),
    )
    .row_action(
        RowAction::make("delete_plugin")
            .label("Delete")
            .color(BadgeColor::Danger)
            .authorize(ActionAbility::Delete)
            .hidden(is_active)
            .requires_confirmation()
            .modal_description(
                "Delete this plugin? Its files are removed; the database tables it made are kept.",
            )
            .action(|_db, _user, _id, record| remove(record))
            .success_notification_title("Plugin deleted."),
    )
    .badge(COL_STATUS)
    // The built-in Delete posts to `<slug>/<id>/delete`, which a plugin's slug does not match.
    // The plugin's own Delete (`delete_plugin`, above) is the one Delete on the list.
    .hide_default_delete_when(ListFilter::new());
    resource.fields = vec![
        field(NAME, "Plugin", FieldKindDef::Text),
        field(VERSION, "Version", FieldKindDef::Text),
        field(AUTHOR, "Author", FieldKindDef::Text),
        field(LICENSE, "License", FieldKindDef::Text),
        field(DESCRIPTION, "Description", FieldKindDef::Textarea),
    ];
    resource.columns = vec![
        column(COL_NAME, "Plugin", true, true),
        column(COL_VERSION, "Version", true, false),
        column(COL_AUTHOR, "Author", true, true),
        column(COL_LICENSE, "License", true, false),
        column(COL_DESCRIPTION, "Description", false, true),
        column(COL_STATUS, "Status", false, false),
    ];
    navigation::place(&mut resource, navigation::PLUGINS, navigation::PLUGINS_ICON);
    resource.navigation_create_item = false;
    ScreenCaps {
        view: ACTIVATE_PLUGINS,
        create: DO_NOT_ALLOW,
        update: ACTIVATE_PLUGINS,
        delete: DELETE_PLUGINS,
    }
    .apply(resource)
}

/// Registers the Plugins screen with Ignite, working on `plugins` (and `roles`, which give the
/// acting user's capabilities to the lifecycle): the slug registered, or the refusal.
///
/// Ignite's registry belongs to the process. When this screen is registered already (an app
/// started before in the same process) the screen is kept and works on the new `plugins`.
///
/// # Errors
///
/// Ignite's [`RuntimeError`] when another resource holds the slug or the definition is refused.
pub fn register_plugins_resource(
    plugins: Arc<Plugins>,
    roles: Arc<dyn UserRoles>,
) -> Result<&'static str, RuntimeError> {
    *CONTEXT.write().unwrap_or_else(|e| e.into_inner()) = Some(Context { plugins, roles });
    match ignite_core::register_runtime(plugins_resource()) {
        Ok(()) => Ok(PLUGINS),
        Err(RuntimeError::SlugTaken(_))
            if ignite_core::runtime_resource(PLUGINS)
                .is_some_and(|r| r.row_actions().iter().any(|a| a.name() == "delete_plugin")) =>
        {
            Ok(PLUGINS)
        }
        Err(e) => Err(e),
    }
}

const NOT_READY: &str = "The plugins are not available.";

/// Activate or deactivate the plugin of `record`, with the acting user.
fn toggle<'a>(
    activate: bool,
    db: &'a Database,
    user: &'a ActingUser,
    record: &'a Row,
) -> RuntimeFuture<'a, ActionResult> {
    let slug = text(record, SLUG);
    let user_id = user.id();
    Box::pin(async move {
        let Some((plugins, roles)) = context() else {
            return Ok(Err(NOT_READY.to_owned()));
        };
        let caps = roles.roles(db, user_id).await?.user_caps(user_id);
        let outcome = if activate {
            plugins.activate(&slug, caps).await.map(|()| true)
        } else {
            plugins.deactivate(&slug, caps).await
        };
        Ok(outcome.map(|_| ()).map_err(|e| e.to_string()))
    })
}

/// Delete the plugin of `record`, keeping its database tables.
fn remove(record: &Row) -> RuntimeFuture<'_, ActionResult> {
    let slug = text(record, SLUG);
    Box::pin(async move {
        let Some((plugins, _)) = context() else {
            return Ok(Err(NOT_READY.to_owned()));
        };
        Ok(plugins
            .delete(&slug, false)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()))
    })
}

fn text(row: &Row, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn is_active(row: &Row) -> bool {
    row.get(ACTIVE) == Some(&Value::Bool(true))
}

/// Where the screen's records live: the plugins folder, through the lifecycle.
#[derive(Clone)]
struct PluginsData;

fn row_of(plugin: &InstalledPlugin) -> Row {
    let m = &plugin.manifest;
    let text = |v: &Option<String>| json!(v.clone().unwrap_or_default());
    let mut row = Row::new();
    row.insert(SLUG.into(), json!(m.slug));
    row.insert(ACTIVE.into(), json!(plugin.active));
    row.insert(NAME.into(), json!(m.name));
    row.insert(VERSION.into(), json!(m.version.to_string()));
    row.insert(AUTHOR.into(), text(&m.author));
    row.insert(LICENSE.into(), json!(m.license));
    row.insert(DESCRIPTION.into(), text(&m.description));
    let settings = m
        .settings_url
        .as_deref()
        .and_then(|url| url.strip_prefix(&format!("{}/", ADMIN_PATH)))
        .filter(|_| plugin.active)
        .unwrap_or_default();
    row.insert(SETTINGS_PATH.into(), json!(settings));
    row.insert(COL_NAME.into(), json!(m.name));
    row.insert(COL_VERSION.into(), json!(m.version.to_string()));
    row.insert(COL_AUTHOR.into(), text(&m.author));
    row.insert(COL_LICENSE.into(), json!(m.license));
    row.insert(COL_DESCRIPTION.into(), text(&m.description));
    row.insert(
        COL_STATUS.into(),
        json!(if plugin.active {
            ACTIVE_LABEL
        } else {
            INACTIVE_LABEL
        }),
    );
    row
}

fn failed(e: crate::plugins::LifecycleError) -> Error {
    super::settings::refused_save(&e.to_string())
}

impl PluginsData {
    async fn rows(&self) -> Result<Vec<Row>, Error> {
        let (plugins, _) = context().ok_or_else(|| super::settings::refused_save(NOT_READY))?;
        let installed = plugins.installed().await.map_err(failed)?;
        Ok(installed.iter().map(row_of).collect())
    }
}

impl RuntimeData for PluginsData {
    fn list<'a>(&'a self, _db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            Ok(page_of(
                self.rows().await?,
                query,
                &[COL_NAME, COL_AUTHOR, COL_DESCRIPTION],
                COL_NAME,
            ))
        })
    }

    fn find<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async { Ok(None) })
    }

    fn find_by_key_for<'a>(
        &'a self,
        _db: &'a Database,
        _user: &'a ActingUser,
        key: &'a str,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            Ok(self
                .rows()
                .await?
                .into_iter()
                .find(|row| row.get(SLUG).and_then(Value::as_str) == Some(key)))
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
}
