//! The site audit's tables (SEOPress PRO's Site Audit, feature 2): one row per scan, and one row
//! per problem a scan found, so the history of the site's SEO survives its later changes.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `site_audit_scans` (`id`, `started_at` as text in site time, `pages` checked, `issues`
/// found, `score` out of 100) and `site_audit_issues` (`id`, `scan_id`, `post_id`, `kind` (a
/// stable slug) and `message`), indexed by scan.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100000_create_site_audit_tables",
        vec![
            schema::create("site_audit_scans", |t| {
                t.id();
                t.string("started_at").length(19);
                t.big_integer("pages").default(0);
                t.big_integer("issues").default(0);
                t.big_integer("score").default(100);
            }),
            schema::create("site_audit_issues", |t| {
                t.id();
                t.big_integer("scan_id");
                t.big_integer("post_id");
                t.string("kind").length(40);
                t.string("message").length(255);
                t.index(["scan_id"]);
            }),
        ],
        vec![
            schema::drop_if_exists("site_audit_issues"),
            schema::drop_if_exists("site_audit_scans"),
        ],
    )
}
