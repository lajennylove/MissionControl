//! A plugin's post types, taxonomies and their capabilities follow the plugin's active state
//! (MC-T49). WordPress shows a plugin's menu and pages, and lists its capabilities on the Roles
//! screen, only while the plugin is active, and it keeps a deactivated plugin's capabilities in
//! the roles, unshown. Before each admin request, when the active plugins or their definitions
//! changed since the last request:
//!
//! - the screens of the post types, taxonomies and field groups are registered again, so an
//!   inactive plugin's screens are taken away and an active one's are served;
//! - an active plugin's capabilities (its manifest's `capabilities`) are registered; on its first
//!   activation, Administrator is granted all of them, and the other roles the names their
//!   manifest declares (`[grants]`), and nothing else;
//! - an inactive plugin's capabilities are taken off the Roles screen: their permissions are
//!   removed, and the roles that held them are kept in the option [`OPTION`], to be given back on
//!   activation.
//!
//! The capabilities come from each installed plugin's manifest on every start, so a row left by a
//! plugin deactivated before this version is hidden at the first request, with no step of its own.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use ignite_panel::authz;
use mission_control_core::admin::managers::Managers;
use mission_control_core::content::{get_option, set_option};
use mission_control_core::plugins::{InstalledPlugin, Plugins};
use mission_control_core::users::capabilities::all_capabilities;
use orbit_orm::{Database, raw};
use rocket::fairing::{Fairing, Info, Kind};
use rocket::serde::{Deserialize, Serialize};
use rocket::{Data, Request};

use super::ADMIN_SEGMENT;

/// The option that keeps, for each plugin hidden from the Roles screen, the roles that held its
/// capabilities.
pub(crate) const OPTION: &str = "mc_plugin_abilities";

/// One plugin's state as the Roles screen holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(crate = "rocket::serde")]
struct Held {
    /// Whether the plugin's capabilities are off the Roles screen, the plugin being inactive.
    hidden: bool,
    /// The capabilities each role held when they were hidden, by role name.
    #[serde(default)]
    grants: BTreeMap<String, Vec<String>>,
}

/// The fairing that makes the plugins' screens and abilities follow their active state, before
/// each request under the admin path. The state it last applied is kept, so a request that
/// changes nothing does no work.
pub(crate) struct PluginSurfaces {
    pub(crate) plugins: Arc<Plugins>,
    pub(crate) managers: Managers,
    applied: Mutex<Option<String>>,
}

impl PluginSurfaces {
    pub(crate) fn new(plugins: Arc<Plugins>, managers: Managers) -> Self {
        Self {
            plugins,
            managers,
            applied: Mutex::new(None),
        }
    }

    /// The state that matters: the active plugins, and every definition in the registry.
    fn fingerprint(&self, installed: &[InstalledPlugin]) -> String {
        let mut active: Vec<&str> = installed
            .iter()
            .filter(|p| p.active)
            .map(|p| p.manifest.slug.as_str())
            .collect();
        active.sort_unstable();
        format!(
            "{active:?}|{:?}|{:?}|{:?}",
            self.managers.registry.all_post_types(),
            self.managers.registry.all_taxonomies(),
            self.managers.registry.all_field_groups(),
        )
    }

    async fn apply(&self, db: &Database) {
        let installed = match self.plugins.installed().await {
            Ok(installed) => installed,
            Err(e) => {
                log::error!("The plugins could not be read for the admin's screens: {e}");
                return;
            }
        };
        let fingerprint = self.fingerprint(&installed);
        let unchanged = self
            .applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            == Some(fingerprint.as_str());
        if unchanged {
            return;
        }
        self.managers.sync();
        match reconcile(db, &installed).await {
            Ok(()) => {
                // The screens read the roles again, so the grants apply from this request on.
                self.managers.resources.access().forget();
                *self.applied.lock().unwrap_or_else(PoisonError::into_inner) = Some(fingerprint);
            }
            Err(e) => log::error!("The plugins' abilities could not be applied: {e}"),
        }
    }
}

#[rocket::async_trait]
impl Fairing for PluginSurfaces {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control plugin screens and abilities",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut Data<'_>) {
        if request.uri().path().segments().next() != Some(ADMIN_SEGMENT) {
            return;
        }
        let Some(db) = request.rocket().state::<Arc<Database>>() else {
            return;
        };
        self.apply(db).await;
    }
}

/// The capabilities a plugin's manifest declares, less the core's own: a name the core uses is
/// not the plugin's, and is never taken off the Roles screen.
fn owned(plugin: &InstalledPlugin) -> Vec<String> {
    let core = all_capabilities();
    plugin
        .manifest
        .capabilities
        .iter()
        .filter(|name| !core.contains(&name.as_str()))
        .cloned()
        .collect()
}

/// Gives each role of `grants` its capabilities, those of `only` when given (a plugin's declared
/// grants name its own capabilities only). A role that is gone is logged, not fatal.
async fn give(db: &Database, grants: &BTreeMap<String, Vec<String>>, only: Option<&[String]>) {
    for (role, caps) in grants {
        for cap in caps {
            if only.is_some_and(|owned| !owned.contains(cap)) {
                continue;
            }
            if let Err(e) = authz::grant_permission(db, role, cap).await {
                log::warn!("The role `{role}` was not given `{cap}`: {e}");
            }
        }
    }
}

/// Brings each installed plugin's capabilities in line with its active state (see the module).
async fn reconcile(db: &Database, installed: &[InstalledPlugin]) -> Result<(), String> {
    let mut record: BTreeMap<String, Held> = match get_option(db, OPTION).await {
        Ok(Some(value)) => serde_json::from_value(value).unwrap_or_default(),
        Ok(None) => BTreeMap::new(),
        Err(e) => return Err(e.to_string()),
    };
    let before = record.clone();
    let existing: Vec<String> = authz::permissions(db).await.map_err(|e| e.to_string())?;

    for plugin in installed {
        let slug = plugin.manifest.slug.as_str();
        let owned = owned(plugin);
        if plugin.active {
            let held = record.get(slug).cloned();
            if !owned.is_empty() {
                ignite_panel::register_abilities(db, owned.iter().cloned())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            match held {
                // The first activation: Administrator's grants, and the manifest's `[grants]`.
                None => {
                    // Administrator holds every capability the plugin declares, as WordPress's
                    // administrator role does; the other roles get what `[grants]` names.
                    let mut grants = plugin.manifest.grants.clone();
                    let admin = grants.entry("administrator".to_owned()).or_default();
                    for cap in &owned {
                        if !admin.contains(cap) {
                            admin.push(cap.clone());
                        }
                    }
                    give(db, &grants, Some(&owned)).await;
                    record.insert(slug.to_owned(), Held::default());
                }
                // Active again: the roles that held the capabilities when it was hidden get them.
                Some(held) if held.hidden => {
                    give(db, &held.grants, None).await;
                    record.insert(slug.to_owned(), Held::default());
                }
                Some(_) => {}
            }
        } else if owned.iter().any(|name| existing.contains(name)) {
            let mut grants: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for role in authz::roles(db).await.map_err(|e| e.to_string())? {
                let mut held_here = Vec::new();
                for permission in authz::role_permissions(db, &role)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    if owned.contains(&permission) {
                        held_here.push(permission);
                    }
                }
                for cap in &held_here {
                    authz::revoke_permission(db, &role, cap)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                if !held_here.is_empty() {
                    grants.insert(role, held_here);
                }
            }
            for name in owned.iter().filter(|name| existing.contains(name)) {
                raw::execute(
                    db,
                    "DELETE FROM permissions WHERE name = ?",
                    &[name.as_str().into()],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            // Kept with what an earlier hiding kept, so no role loses its grant on the way.
            let entry = record.entry(slug.to_owned()).or_default();
            entry.hidden = true;
            for (role, caps) in grants {
                let kept = entry.grants.entry(role).or_default();
                for cap in caps {
                    if !kept.contains(&cap) {
                        kept.push(cap);
                    }
                }
            }
        }
    }

    if record != before {
        let value = serde_json::to_value(&record).map_err(|e| e.to_string())?;
        set_option(db, OPTION, &value)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
