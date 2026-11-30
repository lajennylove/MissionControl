//! The last visitor's headers of each 404 address (SEOPress PRO's 404 monitoring, feature 7): the
//! referrer and the user agent of the last request for the address.

use orbit_orm::Migration;
use orbit_orm::schema;

/// Adds `last_referrer` (the `Referer` of the last request, up to 2000 characters) and
/// `last_user_agent` (up to 255 characters) to `not_found_logs`; both empty until a visit brings
/// them.
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261129100300_add_visitor_to_not_found_logs",
        vec![schema::table("not_found_logs", |t| {
            t.string("last_referrer").length(2000).default("");
            t.string("last_user_agent").length(255).default("");
        })],
        vec![schema::table("not_found_logs", |t| {
            t.drop_column("last_referrer");
            t.drop_column("last_user_agent");
        })],
    )
}
