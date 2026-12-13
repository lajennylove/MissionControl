//! The `broken_links` table (SEOPress PRO's broken link checker, feature 8): one row per external
//! link that failed its last check, so the report stays small on a big site.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `broken_links`: `id`, `post_id` (the post that holds the link), `url` (the address as
/// written, up to 2000 characters), `status` (the HTTP status, or 0 when there was no answer),
/// `message` (the reason, up to 255 characters) and `checked_at` (text in UTC), indexed by post.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100100_create_broken_links_table",
        vec![schema::create("broken_links", |t| {
            t.id();
            t.big_integer("post_id");
            t.string("url").length(2000);
            t.big_integer("status").default(0);
            t.string("message").length(255).default("");
            t.string("checked_at").length(19);
            t.index(["post_id"]);
        })],
        vec![schema::drop_if_exists("broken_links")],
    )
}
