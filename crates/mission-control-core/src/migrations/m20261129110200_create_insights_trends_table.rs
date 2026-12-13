//! The `insights_trends` table (SEOPress PRO's Insights, feature 22): the Google Trends series of
//! each keyword, checked daily.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `insights_trends`: `id`, `keyword`, `location` (a country code), `latest_value` (the
/// last point of the series, 0 to 100), `points` (the last 52 points as JSON) and `checked_at`.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129110200_create_insights_trends_table",
        vec![schema::create("insights_trends", |t| {
            t.id();
            t.string("keyword").length(255);
            t.string("location").length(8);
            t.big_integer("latest_value").default(0);
            t.string("points").length(16000);
            t.string("checked_at").length(19);
        })],
        vec![schema::drop_if_exists("insights_trends")],
    )
}
