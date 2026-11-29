//! The `user_nicenames` table: the author nicename of each user, unique, as WordPress's
//! `user_nicename` is. The `users` table belongs to Ignite, so the nicename is kept here.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `user_nicenames`: `user_id` (one row per user) and `nicename` (unique, up to 200
/// characters). The rows are filled by `users::nicename::sync_nicenames`, which gives the users
/// that share a name their `-2`, `-3` suffixes.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261128120200_create_user_nicenames_table",
        vec![schema::create("user_nicenames", |t| {
            t.big_integer("user_id");
            t.string("nicename").length(200);
            t.unique(["user_id"]);
            t.unique(["nicename"]);
        })],
        vec![schema::drop_if_exists("user_nicenames")],
    )
}
