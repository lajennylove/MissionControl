//! The Chrome UX Report field data of a PageSpeed test (SEOPress PRO's Core Web Vitals, feature
//! 18): the 75th percentile of each metric as the real visitors saw it.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Adds `field_lcp_ms`, `field_cls_milli`, `field_inp_ms` and `field_category` to
/// `pagespeed_reports`: zero and empty for a test with no field data.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100500_add_field_data_to_pagespeed_reports",
        vec![schema::table("pagespeed_reports", |t| {
            t.big_integer("field_lcp_ms").default(0);
            t.big_integer("field_cls_milli").default(0);
            t.big_integer("field_inp_ms").default(0);
            t.string("field_category").length(32).default("");
        })],
        vec![schema::table("pagespeed_reports", |t| {
            t.drop_column("field_lcp_ms");
            t.drop_column("field_cls_milli");
            t.drop_column("field_inp_ms");
            t.drop_column("field_category");
        })],
    )
}
