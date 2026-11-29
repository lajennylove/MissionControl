//! The `mail_log` table: every attempt to send mail (MC-T49, phase d), sent or failed, with the
//! transport that tried it, the provider's id for a sent message, and the reason for a failed one.
//! Recipients and subject are kept for the owner to see what was sent; no password or key is
//! ever written here (the transport's error text never holds one).

use orbit_orm::Migration;
use orbit_orm::schema;

/// Creates `mail_log`: `id`, `created_at` (UTC), `status` (`sent` or `failed`), `transport` (the
/// mailer the site named, nullable), `recipients` (the addresses, comma-separated), `subject`,
/// `provider_id` (nullable), and `error` (nullable, long).
pub(super) fn migration() -> Migration {
    Migration::schema(
        "20261128120200_create_mail_log_table",
        vec![schema::create("mail_log", |t| {
            t.id();
            t.date_time("created_at");
            t.string("status").length(10);
            t.string("transport").length(40).nullable();
            t.long_text("recipients");
            t.string("subject").length(255);
            t.string("provider_id").length(255).nullable();
            t.long_text("error").nullable();
            t.index(["created_at"]);
        })],
        vec![schema::drop_if_exists("mail_log")],
    )
}
