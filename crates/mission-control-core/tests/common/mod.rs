//! Helpers the MC-T09 ACF tests share: a user, the Ignite roles the author choices read, a code
//! post type, and Ignite's `validate_update` of a form.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ignite_core::{
    FormInput, Row, RuntimeResource, register_runtime, runtime_resource, unregister_runtime,
};
use mission_control_core::migrations::migrator;
use mission_control_core::types::{Origin, PostTypeDef, Support};
use mission_control_testing::{create_users_table, unique_email};
use orbit_orm::{Database, raw};

/// Runs the core migrations and returns the id of a new user.
pub async fn setup(db: &Database) -> i64 {
    create_users_table(db).await;
    migrator()
        .unwrap()
        .run(db)
        .await
        .expect("runs the migrations");
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["ann".into(), unique_email("ann").into(), "hash".into()],
    )
    .await
    .expect("inserts the user");
    raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the user id")
}

/// Held while a test registers on Ignite's runtime registry, which is one per process.
static IGNITE: Mutex<()> = Mutex::new(());

fn ignite_lock() -> MutexGuard<'static, ()> {
    IGNITE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The row Ignite's `validate_update` makes of `form`, for `resource`.
pub fn validated(resource: RuntimeResource, form: &[(&str, &str)]) -> Row {
    let _ignite = ignite_lock();
    let slug = resource.slug.clone();
    register_runtime(resource).expect("registers the resource");
    let registered = runtime_resource(&slug).expect("registered");
    let values: HashMap<String, String> = form
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let row = registered
        .validate_update(&FormInput::new(values))
        .expect("the form is valid");
    unregister_runtime(&slug).expect("unregisters the resource");
    row
}

/// A code post type `slug` that supports the title.
pub fn post_type(slug: &str) -> PostTypeDef {
    PostTypeDef {
        public: true,
        show_in_rest: true,
        supports: vec![Support::Title],
        origin: Origin::Code,
        ..PostTypeDef::new(slug, "Books", "Book")
    }
}
