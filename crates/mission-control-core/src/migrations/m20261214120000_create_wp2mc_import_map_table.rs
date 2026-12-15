//! The `wp2mc_import_map` table: the importer's ledger, which WordPress item became which local
//! row (`mission-control-import`'s `ledger` module). It is the only record of what came from
//! where, so a re-run finds its earlier rows here.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `wp2mc_import_map`: `id`, `source_kind` (`term`, `user`, `post` or `attachment`, up to
/// 32 characters), `source_site` (the WordPress site's address without a trailing slash, up to
/// 255 characters), `source_id` (the WordPress ID), `local_id` (the row the item became) and
/// `created_at`. The first three columns are unique together. There is no foreign key: a local
/// row can be deleted, and the importer then imports the item again.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261214120000_create_wp2mc_import_map_table",
        vec![schema::create("wp2mc_import_map", |t| {
            t.id();
            t.string("source_kind").length(32);
            t.string("source_site").length(255);
            t.big_integer("source_id");
            t.big_integer("local_id");
            t.date_time("created_at");
            t.unique(["source_kind", "source_site", "source_id"]);
        })],
        vec![schema::drop_if_exists("wp2mc_import_map")],
    )
}
