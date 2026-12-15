//! The `insights_ranks` table (SEOPress PRO's Insights, feature 22): one row per keyword per
//! daily check, so the history of a site's position is kept.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `insights_ranks`: `id`, `keyword`, `location` (a country code), `position` (the site's
/// place in the top results, 0 when it is not in them), `url` (the result the site was found at,
/// empty when none) and `checked_at` (text in UTC).
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129110000_create_insights_ranks_table",
        vec![schema::create("insights_ranks", |t| {
            t.id();
            t.string("keyword").length(255);
            t.string("location").length(8);
            t.big_integer("position").default(0);
            t.string("url").length(2000);
            t.string("checked_at").length(19);
        })],
        vec![schema::drop_if_exists("insights_ranks")],
    )
}
