//! The `pagespeed_reports` table (SEOPress PRO's PageSpeed and Core Web Vitals, feature 18): one
//! row per test of a page, so the history of a page's speed is kept.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `pagespeed_reports`: `id`, `url` (the page tested), `strategy` (`mobile` or
/// `desktop`), `performance` (the score out of 100), `lcp_ms` (Largest Contentful Paint, in
/// milliseconds), `cls_milli` (Cumulative Layout Shift times 1000), `tbt_ms` (Total Blocking
/// Time, in milliseconds) and `checked_at` (text in UTC).
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100200_create_pagespeed_reports_table",
        vec![schema::create("pagespeed_reports", |t| {
            t.id();
            t.string("url").length(2000);
            t.string("strategy").length(16);
            t.big_integer("performance").default(0);
            t.big_integer("lcp_ms").default(0);
            t.big_integer("cls_milli").default(0);
            t.big_integer("tbt_ms").default(0);
            t.string("checked_at").length(19);
        })],
        vec![schema::drop_if_exists("pagespeed_reports")],
    )
}
