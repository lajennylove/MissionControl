//! A post's discussion settings (Task A9): whether it takes comments and pings, WordPress's
//! `wp_posts.comment_status` and `wp_posts.ping_status`.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Adds `comment_status` and `ping_status` to `posts`, 20 characters each, as `wp_posts` sizes
/// them, holding `open` or `closed`.
///
/// The default is `closed`, where `wp_posts`' is `open`: WordPress never relies on its column
/// default, as `wp_insert_post` always writes the type's default
/// (`get_default_comment_status`), which is `closed` for menu items, revisions and every type
/// without comment support. Here the paths that know the type write that default
/// ([`crate::content::get_default_comment_status`]); a row written by any other path, and every
/// post that existed before this migration, reads `closed`, as the REST API reported them
/// before.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261207120000_add_discussion_to_posts",
        vec![schema::table("posts", |t| {
            t.string("comment_status").length(20).default("closed");
            t.string("ping_status").length(20).default("closed");
        })],
        vec![schema::table("posts", |t| {
            t.drop_column("comment_status");
            t.drop_column("ping_status");
        })],
    )
}
