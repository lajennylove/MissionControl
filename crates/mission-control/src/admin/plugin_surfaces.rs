//! A plugin's post types, taxonomies and their capabilities follow the plugin's active state
//! (MC-T49). WordPress shows a plugin's menu and pages, and lists its capabilities on the Roles
//! screen, only while the plugin is active. Before each admin request, when the active plugins or
//! their definitions changed since the last request:
//!
//! - the screens of the post types, taxonomies and field groups are registered again, so an
//!   inactive plugin's screens are taken away and an active one's are served;
//! - an active plugin's abilities are registered, and a new plugin's capabilities are granted to
//!   Administrator, as a new post type's are on save;
//! - an inactive plugin's abilities are taken off the Roles screen (their permissions are removed,
//!   with the grants held on them), and the grants are kept in the site's options, so activating
//!   the plugin again gives them back.
//!
//! The kept state is the option [`OPTION`]: each plugin's abilities, whether they are hidden, and
//! the roles that held them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use ignite_panel::authz;
use mission_control_core::admin::managers::{ADMINISTRATOR, Managers};
use mission_control_core::admin::plugin_abilities::plugin_abilities;
use mission_control_core::content::{get_option, set_option};
use mission_control_core::plugins::{InstalledPlugin, Plugins};
use orbit_orm::{Database, raw};
use rocket::fairing::{Fairing, Info, Kind};
use rocket::serde::{Deserialize, Serialize};
use rocket::{Data, Request};

use super::ADMIN_SEGMENT;

/// The option that keeps each plugin's abilities, whether they are hidden, and the grants.
pub(crate) const OPTION: &str = "mc_plugin_abilities";

/// One plugin's abilities as the Roles screen holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(crate = "rocket::serde")]
struct Held {
    /// The abilities the plugin owned when it was last active, in name order.
    abilities: Vec<String>,
    /// Whether the abilities are off the Roles screen, the plugin being inactive.
    hidden: bool,
    /// The abilities each role held when they were hidden, by role name.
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
        match reconcile(db, &installed, &self.managers).await {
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

/// Brings the abilities of every installed plugin in line with its active state: an active one's
/// are registered (a new one's granted to Administrator); an inactive one's are taken off the
/// Roles screen, its grants kept, and given back when it is active again.
async fn reconcile(
    db: &Database,
    installed: &[InstalledPlugin],
    managers: &Managers,
) -> Result<(), String> {
    let mut record: BTreeMap<String, Held> = match get_option(db, OPTION).await {
        Ok(Some(value)) => serde_json::from_value(value).unwrap_or_default(),
        Ok(None) => BTreeMap::new(),
        Err(e) => return Err(e.to_string()),
    };
    let before = record.clone();
    let mut post_types = managers.registry.all_post_types();
    post_types.extend(managers.resources.post_types());
    let taxonomies = managers.registry.all_taxonomies();

    for plugin in installed {
        let slug = plugin.manifest.slug.as_str();
        if plugin.active {
            let owned = plugin_abilities(&post_types, &taxonomies, slug);
            match record.get(slug).cloned() {
                None => {
                    if !owned.is_empty() {
                        managers
                            .grants
                            .grant(db, ADMINISTRATOR, owned.clone())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    record.insert(
                        slug.to_owned(),
                        Held {
                            abilities: owned,
                            ..Held::default()
                        },
                    );
                }
                Some(held) if held.hidden => {
                    ignite_panel::register_abilities(db, owned.iter().cloned())
                        .await
                        .map_err(|e| e.to_string())?;
                    for (role, caps) in &held.grants {
                        for cap in caps {
                            if let Err(e) = authz::grant_permission(db, role, cap).await {
                                log::warn!("The role `{role}` was not given `{cap}` back: {e}");
                            }
                        }
                    }
                    record.insert(
                        slug.to_owned(),
                        Held {
                            abilities: owned,
                            ..Held::default()
                        },
                    );
                }
                Some(held) if held.abilities != owned => {
                    ignite_panel::register_abilities(db, owned.iter().cloned())
                        .await
                        .map_err(|e| e.to_string())?;
                    record.insert(
                        slug.to_owned(),
                        Held {
                            abilities: owned,
                            ..held
                        },
                    );
                }
                Some(_) => {}
            }
        } else if let Some(held) = record.get(slug).filter(|held| !held.hidden).cloned() {
            let mut grants: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for role in authz::roles(db).await.map_err(|e| e.to_string())? {
                let mut held_here = Vec::new();
                for permission in authz::role_permissions(db, &role)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    if held.abilities.contains(&permission) {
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
            for name in &held.abilities {
                raw::execute(
                    db,
                    "DELETE FROM permissions WHERE name = ?",
                    &[name.as_str().into()],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            record.insert(
                slug.to_owned(),
                Held {
                    abilities: held.abilities,
                    hidden: true,
                    grants,
                },
            );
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
