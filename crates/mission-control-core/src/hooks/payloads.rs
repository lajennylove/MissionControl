//! The payloads of the `mc_*` actions that are not front-end ones.

/// What the field value filters (`mc_acf_load_value`, `mc_acf_format_value`, `mc_acf_update_value`)
/// are given beside the value: the field's name and key, and the location its value is on, as ACF
/// names it (a post's id, `user_5`, `term_3`, or `option`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldFilterArgs {
    /// The field's name.
    pub name: String,
    /// The field's key (`field_…`).
    pub key: String,
    /// The location as ACF names it.
    pub location: String,
}

impl FieldFilterArgs {
    /// The arguments for the field `name` (`key`) on `location`.
    pub fn new(name: &str, key: &str, location: &str) -> Self {
        Self {
            name: name.to_owned(),
            key: key.to_owned(),
            location: location.to_owned(),
        }
    }
}

use std::sync::{Arc, Mutex};

/// What callbacks of a printing hook (`mc_head`, `mc_footer`, `mc_body_open`) write to: the
/// equivalent of the output buffer WordPress's `echo` fills. Clones share one buffer.
#[derive(Clone, Debug, Default)]
pub struct Output(Arc<Mutex<String>>);

impl Output {
    /// An empty buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `html`. The callback escapes what it prints, as WordPress's `esc_*` do: nothing
    /// here does.
    pub fn print(&self, html: impl AsRef<str>) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_str(html.as_ref());
    }

    /// What was printed.
    pub fn contents(&self) -> String {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// `save_post`'s arguments: the post that was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavePost {
    /// The post's id.
    pub post_id: i64,
    /// Its type.
    pub post_type: String,
    /// False for the first save of a new post, true for an update (`$update`).
    pub update: bool,
}

/// `user_register`'s argument: the user that was created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRegister {
    /// The new user's id.
    pub user_id: i64,
}

/// `profile_update`'s argument: the user whose profile was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileUpdate {
    /// The user's id.
    pub user_id: i64,
}

/// `rest_api_init`'s argument: the registry a callback adds its routes to
/// (`$wp_rest_server`).
#[derive(Clone, Debug)]
pub struct RestApiInit {
    /// The REST routes, which take new ones at any time.
    pub routes: Arc<crate::rest::RestRoutes>,
}
