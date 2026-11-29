//! The `redirects` table: the redirect manager's rules (SEOPress PRO's Redirections), one rule
//! per row, so a site can hold thousands of them without reading an option's JSON on every
//! request.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `redirects`: `id`, `source` (the address to match, up to 2000 characters),
/// `match_type` (`exact`, `contains`, `starts_with`, `ends_with` or `regex`), `target` (where
/// the visitor goes; empty for 410 and 451), `status` (301, 302, 307, 410 or 451), `category`
/// (a free label that groups rules, 191 characters like option names), `enabled` (0 or 1, an
/// integer so every driver reads it the same way), `hits` and `last_hit_at` (how often and when
/// the rule last answered a request), and the two dates. `source` is matched in Rust: the match
/// types other than `exact` cannot use an index, and a 2000-character column cannot be indexed
/// portably, so only `enabled` is.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261128120000_create_redirects_table",
        vec![schema::create("redirects", |t| {
            t.id();
            t.string("source").length(2000);
            t.string("match_type").length(16).default("exact");
            t.string("target").length(2000).default("");
            t.integer("status").default(301);
            t.string("category").length(191).default("");
            t.integer("enabled").default(1);
            t.big_integer("hits").default(0);
            t.date_time("last_hit_at").nullable();
            t.date_time("created_at");
            t.date_time("updated_at");
            t.index(["enabled"]);
        })],
        vec![schema::drop_if_exists("redirects")],
    )
}
