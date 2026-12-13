//! The `insights_competitor_ranks` and `insights_backlinks` tables (SEOPress PRO's Insights,
//! feature 22): the competitors' positions per daily check, and the weekly backlink counts.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `insights_competitor_ranks` (`id`, `domain`, `keyword`, `location`, `position` (0 when
/// the domain is not in the top results), `url`, `checked_at`) and `insights_backlinks` (`id`,
/// `domain`, `backlinks`, `referring_domains`, `checked_at`).
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129110100_create_insights_competitors_and_backlinks_tables",
        vec![
            schema::create("insights_competitor_ranks", |t| {
                t.id();
                t.string("domain").length(255);
                t.string("keyword").length(255);
                t.string("location").length(8);
                t.big_integer("position").default(0);
                t.string("url").length(2000);
                t.string("checked_at").length(19);
            }),
            schema::create("insights_backlinks", |t| {
                t.id();
                t.string("domain").length(255);
                t.big_integer("backlinks").default(0);
                t.big_integer("referring_domains").default(0);
                t.string("checked_at").length(19);
            }),
        ],
        vec![
            schema::drop_if_exists("insights_competitor_ranks"),
            schema::drop_if_exists("insights_backlinks"),
        ],
    )
}
