//! The `user_profiles` table: one row for each of Ignite's users, keyed by `users.id`, with what
//! WordPress keeps in a `wp_users` row beside the account and Ignite's `users` table has no
//! column for: the author nicename (`user_nicename`), unique. The login (`user_login`) and the
//! registration date (`user_registered`) are Ignite's `users.name` and `users.created_at`; the
//! display name and the website are user meta, where the profile page keeps them
//! (`users::profile`).
//!
//! The rows replace `user_nicenames`, whose nicenames are copied over before it is dropped.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `user_profiles`: `user_id` (the primary key, one row per user) and `nicename` (unique,
/// up to 200 characters, `NULL` for a login with no letters or digits). The rows are written by
/// `users::profile::create_profile` when Ignite creates a user, removed by
/// `users::profile::delete_profile` when it deletes one, and filled in for older users by
/// `users::nicename::sync_nicenames`.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261207120000_create_user_profiles_table",
        vec![
            schema::create("user_profiles", |t| {
                t.big_integer("user_id").primary();
                t.string("nicename").length(200).nullable();
                t.unique(["nicename"]);
            }),
            schema::statement(
                "INSERT INTO user_profiles (user_id, nicename) \
                 SELECT user_id, nicename FROM user_nicenames",
            ),
            schema::drop_if_exists("user_nicenames"),
        ],
        vec![
            schema::create("user_nicenames", |t| {
                t.big_integer("user_id");
                t.string("nicename").length(200);
                t.unique(["user_id"]);
                t.unique(["nicename"]);
            }),
            schema::statement(
                "INSERT INTO user_nicenames (user_id, nicename) \
                 SELECT user_id, nicename FROM user_profiles WHERE nicename IS NOT NULL",
            ),
            schema::drop_if_exists("user_profiles"),
        ],
    )
}
