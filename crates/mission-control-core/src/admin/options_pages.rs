//! The admin screens of the options pages (MC-T09, gap 2), as ACF's `acf_add_options_page`
//! makes them. A page defined in code ([`OptionsPageDef`]) gets one Ignite screen at
//! `/mc-admin/<slug>`. The screen holds one record, the page itself: its fields are those of the
//! field groups whose location is the page, and a save stores each value as an option, with
//! [`FieldLocation::Option`] (ACF's `update_field( $name, $value, 'option' )`).
//!
//! The page has no add and no delete: the record is hidden from Delete (as the Ignite resource's
//! `hide_default_delete_when`), and `create` and `delete` refuse. Its fields follow the field
//! groups, so [`register_options_pages`] runs at start and after each field group save.

use std::sync::Arc;

use ignite_core::{ListFilter, ListQuery, Page, Row, RuntimeData, RuntimeFuture, RuntimeResource};
use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::location_fields::{self, LocationField};
use super::navigation;
use super::{ScreenCaps, stay_on_edit};
use crate::hooks::Hooks;
use crate::types::{FieldLocation, OptionsPageDef, Registry, ScreenContext};

/// The record id of the page: the only one it has.
const PAGE_ID: i64 = 1;
/// The row key that marks the page's record, which Delete is hidden on.
const PAGE_KEY: &str = "options_page";

/// The data of one options page screen: its fields, read and saved on the options page.
pub struct OptionsPageData {
    fields: Vec<LocationField>,
    /// Where `mc_acf_update_value` runs on the options page's values; none runs no filter.
    hooks: Option<Arc<Hooks>>,
}

impl OptionsPageData {
    async fn row(&self, db: &Database) -> Result<Row, Error> {
        let mut row =
            location_fields::load_values(db, &FieldLocation::Option, &self.fields).await?;
        row.insert("id".into(), json!(PAGE_ID));
        row.insert(PAGE_KEY.into(), json!(true));
        Ok(row)
    }
}

impl RuntimeData for OptionsPageData {
    fn list<'a>(&'a self, db: &'a Database, _query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let rows = vec![self.row(db).await?];
            Ok(Page { rows, total: 1 })
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            if id != PAGE_ID {
                return Ok(None);
            }
            self.row(db).await.map(Some)
        })
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move { Err(Error::NotFound { table: "options" }) })
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            if id != PAGE_ID {
                return Err(Error::NotFound { table: "options" });
            }
            location_fields::save_values(
                db,
                self.hooks.as_deref(),
                &FieldLocation::Option,
                &self.fields,
                &input,
            )
            .await?;
            self.row(db).await
        })
    }

    fn delete<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async move { Ok(0) })
    }
}

/// The screen of `def`, with the fields of the groups whose location is the page, as the
/// registry has them now.
pub fn options_page_resource(def: &OptionsPageDef, registry: &Registry) -> RuntimeResource {
    let groups = registry.groups_for(&ScreenContext::options_page(&def.slug));
    let mut names = std::collections::HashSet::new();
    let (fields, custom): (Vec<_>, Vec<LocationField>) = location_fields::screen_fields(
        &format!("`{}` options page", def.slug),
        &groups,
        &mut names,
    )
    .into_iter()
    .unzip();
    let mut resource = stay_on_edit(RuntimeResource::new(
        def.slug.clone(),
        def.title.clone(),
        def.menu_title.clone(),
        OptionsPageData {
            fields: custom,
            hooks: registry.hooks_handle(),
        },
    ));
    resource.fields = fields;
    resource.hide_default_delete_when =
        Some(ListFilter::new().where_eq(PAGE_KEY, Value::Bool(true)));
    // Under Settings in Site, as ACF's options pages sit in the menu after the settings.
    navigation::place(
        &mut resource,
        navigation::SETTINGS + 1,
        navigation::SETTINGS_ICON,
    );
    ScreenCaps {
        view: &def.capability,
        create: &def.capability,
        update: &def.capability,
        delete: &def.capability,
    }
    .apply(resource)
}

/// Registers the screen of every options page the registry has, replacing the screens this
/// registered before. Call at start and after each save of a field group. Returns Ignite's
/// refusals (a slug another screen holds).
pub fn register_options_pages(registry: &Arc<Registry>) -> Vec<ignite_core::RuntimeError> {
    let mut refused = Vec::new();
    for def in registry.options_pages() {
        let _ = ignite_core::unregister_runtime(&def.slug);
        let resource = options_page_resource(&def, registry);
        if let Err(e) = ignite_core::register_runtime(resource) {
            refused.push(e);
        }
    }
    refused
}
