//! The status of a site audit scan (SEOPress PRO's Site Audit, feature 2): a scan runs in steps
//! on the scheduler, so a row is `running` until its last step.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Adds `status` to `site_audit_scans`: `running` while a scan has steps to run, `done` after.
/// Existing scans are `done`.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100400_add_status_to_site_audit_scans",
        vec![schema::table("site_audit_scans", |t| {
            t.string("status").length(16).default("done");
        })],
        vec![schema::table("site_audit_scans", |t| {
            t.drop_column("status");
        })],
    )
}
