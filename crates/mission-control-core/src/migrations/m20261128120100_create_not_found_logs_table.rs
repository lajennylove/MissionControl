//! The `not_found_logs` table: the addresses visitors asked for that answered 404 (SEOPress
//! PRO's 404 monitoring), one row per address with a counter, so a bot that asks a thousand
//! times fills one row, not a thousand.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `not_found_logs`: `id`, `url` (the path and query as asked, up to 2000 characters),
/// `url_hash` (the SHA-256 of `url` in hex, unique: a 2000-character column cannot be indexed
/// portably, and the hash finds the row of an address in one lookup), `hits`, `redirect_to` (the
/// target a reviewer typed for the one-click redirect) and the first and last time the address
/// was asked for (UTC). `last_seen_at` is indexed for the list and for dropping the oldest rows.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261128120100_create_not_found_logs_table",
        vec![schema::create("not_found_logs", |t| {
            t.id();
            t.string("url").length(2000);
            t.string("url_hash").length(64);
            t.big_integer("hits").default(1);
            t.string("redirect_to").length(2000).default("");
            t.date_time("first_seen_at");
            t.date_time("last_seen_at");
            t.unique(["url_hash"]);
            t.index(["last_seen_at"]);
        })],
        vec![schema::drop_if_exists("not_found_logs")],
    )
}
