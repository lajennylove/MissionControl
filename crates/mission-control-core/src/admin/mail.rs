//! The Mail screen as an Ignite runtime resource (MC-T49, round 4), so the screen is drawn in the
//! admin chrome of both themes, under Settings. The resource has no records of its own: the
//! `mission-control` crate's fairing draws the Mail sections into the page (the settings, the
//! connections, the test email, the log, and the views: connectivity, diagnostics, setup, tester,
//! health). The screen needs `manage_options`, as WordPress's settings screens do.

use ignite_core::{
    ActingUser, ListQuery, Page, Row, RuntimeData, RuntimeError, RuntimeFuture, RuntimeResource,
};
use orbit_orm::Database;

use super::managers::MANAGE_OPTIONS;
use super::{ScreenCaps, navigation};

/// The slug of the Mail screen: `/mc-admin/mail`.
pub const MAIL: &str = "mail";
const DO_NOT_ALLOW: &str = "do_not_allow";

/// The screen's data: none. The page is drawn by the fairing.
struct MailData;

impl RuntimeData for MailData {
    fn list<'a>(
        &'a self,
        _db: &'a Database,
        _query: &'a ListQuery,
    ) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async {
            Ok(Page {
                rows: Vec::new(),
                total: 0,
            })
        })
    }

    fn find<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async { Ok(None) })
    }

    fn find_by_key_for<'a>(
        &'a self,
        _db: &'a Database,
        _user: &'a ActingUser,
        _key: &'a str,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async { Ok(None) })
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(super::managers::not_found()) })
    }

    fn update<'a>(&'a self, _db: &'a Database, _id: i64, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(super::managers::not_found()) })
    }

    fn delete<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}

/// The Mail screen's Ignite resource, under Settings.
pub fn mail_resource() -> RuntimeResource {
    let mut resource =
        RuntimeResource::new(MAIL, "Mail", "Mail", MailData).read_only_when(|_| true);
    navigation::place(
        &mut resource,
        navigation::SETTINGS,
        navigation::SETTINGS_ICON,
    );
    resource.navigation_create_item = false;
    ScreenCaps {
        view: MANAGE_OPTIONS,
        create: DO_NOT_ALLOW,
        update: MANAGE_OPTIONS,
        delete: DO_NOT_ALLOW,
    }
    .apply(resource)
}

/// Registers the Mail screen with Ignite: its slug, or the refusal. Registered once per process.
///
/// # Errors
///
/// Ignite's [`RuntimeError`] when another resource holds the slug or the definition is refused.
pub fn register_mail_resource() -> Result<&'static str, RuntimeError> {
    match ignite_core::register_runtime(mail_resource()) {
        Ok(()) => Ok(MAIL),
        Err(RuntimeError::SlugTaken(_)) if ignite_core::runtime_resource(MAIL).is_some() => {
            Ok(MAIL)
        }
        Err(e) => Err(e),
    }
}

/// Shows the Mail screen while the Mail plugin is active, and takes it away while it is not:
/// WordPress shows a plugin's menu and pages only while the plugin is active. The screen is
/// registered or unregistered to match `active`, so the panel's menu and page answer as they do
/// for a screen that does not exist. Call it before each admin request. Serialized by a lock, so
/// two requests do not both change the registration.
///
/// # Errors
///
/// Ignite's [`RuntimeError`] when the screen cannot be registered.
pub fn show_mail_resource(active: bool) -> Result<(), RuntimeError> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = ignite_core::runtime_resource(MAIL).is_some();
    match (active, shown) {
        (true, false) => register_mail_resource().map(|_| ()),
        (false, true) => ignite_core::unregister_runtime(MAIL),
        _ => Ok(()),
    }
}
