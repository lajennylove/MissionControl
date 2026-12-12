//! The Users screens, as WordPress's `users`, `user-new` and `user-edit`, built on
//! Ignite's Users screen (`ignite_panel::screens::users_resource`, a Filament `UserResource`)
//! with Mission Control's fields and WordPress's labels, and Ignite's Roles screen for the roles
//! and their capabilities.
//!
//! - **Users** in the Site group at WordPress's position (70), with its submenu as WordPress's:
//!   All Users, Add New User, Your Profile (a link to the panel's profile page), then Roles.
//! - **The list** (`users`): the user's picture (see the `avatars` submodule), then the
//!   columns Username, Name (the first and last name), Email,
//!   Role and Posts (the published posts, `count_many_users_posts`); a search on the username
//!   and the email; one view per role with its count, after All ("Administrator (1)"), as
//!   `WP_Users_List_Table::get_views`; the row action Delete; and the bulk actions "Change role
//!   to ..." (WordPress's bulk `promote` action, one per role) in the select above the table,
//!   applied to the ticked rows.
//! - **Add New User** (`user-new`): Username, Email, First Name, Last Name, Website,
//!   Password (with WordPress's "Generate password" button) and Role, the new user's role
//!   chosen in a select (`wp_dropdown_roles`) that starts at the site's New User Default Role
//!   (the `default_role` option of Settings > General, Subscriber by default); a user added
//!   without a role gets that role, as `wp_insert_user` gives it. A username already taken is
//!   refused with WordPress's "Sorry, that username already exists!", and one `validate_username`
//!   refuses (only letters, digits, spaces, `_`, `.`, `-` and `@`) with its "This username is
//!   invalid because it uses illegal characters. ..."; an email `is_email` refuses gets
//!   `edit_user`'s "The email address is not correct." (on Edit User too).
//! - **Edit User** (`user-edit`): the same fields; the username is shown, not changed
//!   ("Usernames cannot be changed."), and a blank password keeps the stored one.
//! - The list offers no Delete on the signed-in user's own row, and the Roles screen none on the
//!   administrator role, as WordPress offers neither.
//!
//! The capabilities are WordPress's: the list needs `list_users`, Add New User `create_users`,
//! the edit form `edit_users`, Delete `delete_users`, and changing a role `promote_users`
//! (`users`'s `promote` action); the Roles screen needs `promote_users` too. Ignite checks
//! them as the screens' abilities, so a user without one sees neither the entry nor the screen
//! (403).
//!
//! The first and last names are the `first_name` and `last_name` user meta, as WordPress keeps
//! them; the website is the `user_url` user meta (WordPress keeps it in `wp_users`, whose
//! columns are Ignite's here).

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::ignite_core::{
    ActingUser, ActionAbility, BulkAction, ColumnDef, FieldDef, FieldErrors, FieldKindDef,
    FormInput, ListQuery, Operation, Page, Row, RowAction, RuntimeData, RuntimeFuture,
    RuntimeResource, Tab, ValidationError,
};
use ignite_panel::role_label;
use ignite_panel::screens::{ROLES_SLUG, USERS_SLUG, UsersData, roles_resource, users_resource};
use ignite_panel::{Ignite, authz};
use mission_control_core::admin::field_checks::{self, FieldRule};
use mission_control_core::admin::location_fields::{self, LocationField};
use mission_control_core::admin::navigation;
use mission_control_core::admin::{ScreenCaps, stay_on_edit};
use mission_control_core::content::is_email;
use mission_control_core::content::set_user_meta;
use mission_control_core::hooks::Hooks;
use mission_control_core::hooks::names::{MC_PROFILE_UPDATE, MC_USER_REGISTER};
use mission_control_core::hooks::payloads::{ProfileUpdate, UserRegister};
use mission_control_core::types::{FieldLocation, Registry};
use mission_control_core::users::new_user_notice;
use mission_control_core::users::profile::{
    EMAIL_EXISTS, EMAIL_TOO_LONG, INVALID_EMAIL, INVALID_USERNAME, MAX_EMAIL_CHARS,
    MAX_USERNAME_CHARS, USERNAME_TOO_LONG, normalize_url, validate_username,
};
use mission_control_core::users::{
    ADMINISTRATOR, IGNITE_SUPER_ADMIN, WORDPRESS_ROLES, default_role, new_user_default_role,
};
use orbit_orm::{Database, Error, Value as Sql, raw};
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Method, Status};
use rocket::response::Redirect;
use rocket::route::Route;
use rocket::{Request, Response};
use serde_json::{Value, json};

use super::ADMIN_PATH;

/// Registers the profile layer's user lifecycle callbacks on `ignite` (Task 8.1): each user Ignite
/// creates gets its `user_profiles` row in the creation's transaction, and each user it deletes
/// loses it with its meta, from the panel and from the app's `ignite` console alike. (The
/// installer creates its administrator before any panel is built; its `sync_nicenames` call
/// writes that row.)
pub fn user_lifecycle(ignite: Ignite) -> Ignite {
    use mission_control_core::users::profile::{create_profile, delete_profile};
    ignite
        .on_user_created(create_profile)
        .on_user_deleted(delete_profile)
}

/// The slug of the "Your Profile" entry, which opens the panel's profile page.
pub(crate) const PROFILE_SLUG: &str = "your-profile";

/// The label of the Users screen's create link, as WordPress's Users > Add New User.
const ADD_NEW_USER: &str = "Add New User";

/// The user meta of the first name.
const FIRST_NAME: &str = "first_name";
/// The user meta of the last name.
const LAST_NAME: &str = "last_name";
/// The website's form field.
const URL: &str = "url";
/// The user meta the website is kept in.
const USER_URL: &str = "user_url";
/// The role's form field.
const ROLE: &str = "role";
/// The list's Name column: the first and last name.
const DISPLAY_NAME: &str = "display_name";
/// The list's Posts column.
const POSTS: &str = "posts";
/// The list's picture: the address of the user's picture, shown as the image before the
/// username, as `users` shows the avatar in the Username column.
const AVATAR: &str = "avatar";

/// The mark of the signed-in user's own row in the Users list.
const CURRENT_USER: &str = "_mc_current_user";

/// WordPress's refusal of a username another user has (`register_new_user`, `edit_user`).
pub(crate) const USERNAME_TAKEN: &str = "Sorry, that username already exists!";

/// WordPress's refusal of a role change the user may not make (`users`).
const NOT_ALLOWED_ROLE: &str = "Sorry, you are not allowed to give users that role.";

/// WordPress's refusal of a role change that would take the current user's own user editing
/// away (`users`, `err_admin_role`).
const OWN_ROLE: &str = "The current user\u{2019}s role must have user editing capabilities.";

fn field(name: &str, label: &str, kind: FieldKindDef, required: bool) -> FieldDef {
    FieldDef {
        name: name.into(),
        label: label.into(),
        kind,
        required,
    }
}

fn column(key: &str, label: &str, sortable: bool, searchable: bool) -> ColumnDef {
    ColumnDef {
        key: key.into(),
        label: label.into(),
        sortable,
        searchable,
    }
}

fn text_of<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The role names of a row's `roles`: the JSON list the edit form's row has.
fn role_names(row: &Row) -> Vec<String> {
    match row.get("roles") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The Users screen: Ignite's, with WordPress's fields, columns, views and actions. See the
/// [module](self).
pub(crate) fn users_screen(hooks: Option<Arc<Hooks>>, registry: Arc<Registry>) -> RuntimeResource {
    let mut resource = stay_on_edit(users_resource());
    resource.title = "Users".to_owned();
    let mut fields = vec![
        field("name", "Username", FieldKindDef::Text, true),
        // Text, not Ignite's Email and URL kinds: they refuse with Ignite's own wording ("Email
        // must be a valid email address."), and `refused_fields` checks both as `edit_user`
        // does, with WordPress's messages.
        field("email", "Email", FieldKindDef::Text, true),
        field(FIRST_NAME, "First Name", FieldKindDef::Text, false),
        field(LAST_NAME, "Last Name", FieldKindDef::Text, false),
        field(URL, "Website", FieldKindDef::Text, false),
        field("password", "Password", FieldKindDef::Password, true),
        field(ROLE, "Role", FieldKindDef::Lookup, false),
    ];
    // The field group fields of user roles (ACF's `user` location): each shows only for the users
    // whose role its group's rules match, as the form's role decides.
    let mut names: HashSet<String> = fields.iter().map(|f| f.name.clone()).collect();
    let (group_fields, custom): (Vec<_>, Vec<LocationField>) =
        location_fields::user_fields(&registry, &mut names)
            .into_iter()
            .unzip();
    fields.extend(group_fields);
    resource.fields = fields;
    for group_field in &custom {
        let group = group_field.group.clone();
        let registry = Arc::clone(&registry);
        resource.conditions = resource
            .conditions
            .visible(group_field.field.clone(), move |form| {
                let roles = match form.get(ROLE).map(str::trim).filter(|r| !r.is_empty()) {
                    Some(role) => vec![role.to_owned()],
                    None => form.record().map(role_names).unwrap_or_default(),
                };
                location_fields::group_applies_to_user(&registry, &group, &roles)
            });
    }
    field_checks::register_rules(&resource.slug, &USER_RULES);
    resource.data = Arc::new(McUsersData {
        hooks,
        registry,
        custom,
    });
    resource.columns = vec![
        column(AVATAR, "", false, false),
        column("name", "Username", true, true),
        column(DISPLAY_NAME, "Name", false, false),
        column("email", "Email", true, true),
        column("roles", "Role", false, false),
        column(POSTS, "Posts", false, false),
    ];
    // WordPress's row actions: Delete stays Ignite's (it refuses the user's own account), and is
    // not offered on the signed-in user's own row, as `WP_Users_List_Table` leaves it out there;
    // Disable and Enable are not WordPress's.
    let delete: Vec<RowAction> = resource
        .row_actions
        .drain(..)
        .filter(|action| action.name() == "delete")
        .map(|action| action.hidden(|row| row.get(CURRENT_USER) == Some(&json!(true))))
        .collect();
    resource.row_actions = delete;
    // WordPress's bulk `promote` action: one "Change role to ..." per role, in the select above
    // the table, run on each ticked user with `change_role`'s rules.
    for role in WORDPRESS_ROLES {
        resource = resource.bulk_action(change_role_bulk_action(role));
    }
    let mut resource = resource
        .navigation_group(navigation::SITE)
        .navigation_sort(navigation::USERS)
        .navigation_icon(navigation::USERS_ICON)
        .navigation_create_item(true)
        .navigation_create_label(ADD_NEW_USER)
        // "Usernames cannot be changed." (`user-edit`).
        .disabled_on("name", &[Operation::Edit]);
    resource = ScreenCaps {
        view: "list_users",
        create: "create_users",
        update: "edit_users",
        delete: "delete_users",
    }
    .apply(resource);
    resource
}

/// "Change role to <Role>", WordPress's bulk `promote` action of the Users list for one role,
/// run on each ticked user: `change_role` refuses a user per its rules, and the others change.
fn change_role_bulk_action(role: &'static str) -> BulkAction {
    // The role's WordPress name: Ignite's labels are installed when the panel is built.
    let label = default_role(role).map_or_else(|| role.to_owned(), |r| r.display_name);
    BulkAction::make(format!("role-{role}"))
        .label(format!("Change role to {label}"))
        .authorize(ActionAbility::Update)
        .action(move |db, user, id, _| Box::pin(change_role(db, user, id, role)))
        .success_notification_title("Changed roles for :count users.")
}

/// Gives user `id` the role `role` in place of their WordPress role, as `users`'s `promote`
/// does (`WP_User::set_role`): only for a user with `promote_users`, never so that the current
/// user loses it, and a super-admin only by a super-admin, who keeps the role.
async fn change_role(
    db: &Database,
    user: &ActingUser,
    id: i64,
    role: &str,
) -> Result<Result<(), String>, Error> {
    if !user.can("promote_users") {
        return Ok(Err(NOT_ALLOWED_ROLE.to_owned()));
    }
    let current = authz::roles_of(db, id).await.map_err(database_error)?;
    let super_admin = current.iter().any(|r| r == IGNITE_SUPER_ADMIN);
    if super_admin && !user.is_super_admin() {
        return Ok(Err(
            "Only a super-admin can change a super-admin.".to_owned()
        ));
    }
    if id == user.id() && !user.is_super_admin() {
        let caps = authz::role_permissions(db, role)
            .await
            .map_err(database_error)?;
        if !caps.iter().any(|cap| cap == "promote_users") {
            return Ok(Err(OWN_ROLE.to_owned()));
        }
    }
    let mut roles = vec![role.to_owned()];
    if super_admin {
        roles.push(IGNITE_SUPER_ADMIN.to_owned());
    }
    authz::sync_user_roles(db, id, &roles)
        .await
        .map_err(database_error)?;
    Ok(Ok(()))
}

/// The Roles screen: Ignite's roles and their abilities, which are WordPress's capabilities
/// here, under Users. Changing a role needs `promote_users`, as `users` asks for it.
pub(crate) fn roles_screen() -> RuntimeResource {
    let mut resource = stay_on_edit(roles_resource());
    // The administrator role is never deleted, as WordPress's administrator role cannot be
    // removed from the admin; Ignite's `super-admin` neither (Ignite refuses it).
    resource.row_actions = resource
        .row_actions
        .drain(..)
        .map(|action| {
            if action.name() == "delete" {
                action.hidden(|row| {
                    matches!(text_of(row, "name"), ADMINISTRATOR | IGNITE_SUPER_ADMIN)
                })
            } else {
                action
            }
        })
        .collect();
    let resource = resource
        .navigation_group(navigation::SITE)
        .navigation_parent_item(USERS_SLUG)
        .navigation_sort(2)
        .navigation_create_item(false);
    ScreenCaps::all("promote_users").apply(resource)
}

/// The "Your Profile" entry under Users: a link to the panel's profile page, which every user
/// with `read` may open (`profile`). Its list address redirects there ([`routes`]).
pub(crate) fn profile_entry() -> RuntimeResource {
    let resource = RuntimeResource::new(PROFILE_SLUG, "Your Profile", "Profile", ProfileLink)
        .navigation_group(navigation::SITE)
        .navigation_parent_item(USERS_SLUG)
        .navigation_sort(1)
        .navigation_create_item(false);
    ScreenCaps {
        view: "read",
        create: "do_not_allow",
        update: "do_not_allow",
        delete: "do_not_allow",
    }
    .apply(resource)
}

/// The data of the "Your Profile" entry: none. Its list address is a redirect.
#[derive(Debug, Clone, Copy)]
struct ProfileLink;

impl RuntimeData for ProfileLink {
    fn list<'a>(&'a self, _: &'a Database, _: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async {
            Ok(Page {
                rows: Vec::new(),
                total: 0,
            })
        })
    }

    fn find<'a>(&'a self, _: &'a Database, _: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async { Ok(None) })
    }

    fn create<'a>(&'a self, _: &'a Database, _: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(Error::NotFound { table: "users" }) })
    }

    fn update<'a>(&'a self, _: &'a Database, _: i64, _: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async { Err(Error::NotFound { table: "users" }) })
    }

    fn delete<'a>(&'a self, _: &'a Database, _: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}

/// The route of "Your Profile": a redirect to the panel's profile page, before Ignite's list
/// and the settings screens' list address.
pub(crate) fn routes() -> Vec<Route> {
    let mut routes = rocket::routes![your_profile];
    for route in &mut routes {
        route.rank = super::SETTINGS_RANK - 1;
    }
    routes
}

#[rocket::get("/your-profile")]
fn your_profile() -> Redirect {
    Redirect::to(format!("{ADMIN_PATH}/profile"))
}

/// An error of Ignite's role functions as a database error.
fn database_error(error: authz::AuthzError) -> Error {
    match error {
        authz::AuthzError::Database(error) => error,
        other => Error::Database(orbit_orm::__sqlx::Error::Protocol(other.to_string())),
    }
}

/// The Users screen's rows: Ignite's [`UsersData`], with the first and last names, the website,
/// the role and the number of published posts. See the [module](self).
#[derive(Debug, Clone, Default)]
pub(crate) struct McUsersData {
    /// Where `mc_user_register` and `mc_profile_update` run; none runs no hook.
    hooks: Option<Arc<Hooks>>,
    /// The groups whose location is a user role, to tell which of [`custom`](Self::custom) apply
    /// to a user.
    registry: Arc<Registry>,
    /// The field group fields of the user screen, saved for the users they apply to.
    custom: Vec<LocationField>,
}

impl McUsersData {
    /// `user_register` (`wp-includes/user.php`, `wp_insert_user`): once, after a user is created.
    /// Then the new user notices, as `wp_new_user_notification` sends them after the creation.
    async fn fired_register(&self, db: &Database, id: i64) {
        if let Some(hooks) = &self.hooks {
            hooks
                .mc_do_action(MC_USER_REGISTER, UserRegister { user_id: id })
                .await;
            new_user_notice::send(db, hooks, id).await;
        }
    }

    /// `profile_update`, as `wp_update_user` fires it: once, after an edit of the user is saved.
    async fn fired_update(&self, id: i64) {
        if let Some(hooks) = &self.hooks {
            hooks
                .mc_do_action(MC_PROFILE_UPDATE, ProfileUpdate { user_id: id })
                .await;
        }
    }

    /// The `first_name`, `last_name` and `user_url` meta of users `ids`.
    async fn meta(db: &Database, ids: &[i64]) -> Result<HashMap<(i64, String), String>, Error> {
        let mut meta = HashMap::new();
        if ids.is_empty() {
            return Ok(meta);
        }
        let mut binds: Vec<Sql> = ids.iter().map(|id| Sql::from(*id)).collect();
        for key in [FIRST_NAME, LAST_NAME, USER_URL] {
            binds.push(key.into());
        }
        let rows: Vec<(i64, String, String)> = raw::fetch_all(
            db,
            &format!(
                "SELECT user_id, meta_key, meta_value FROM user_meta WHERE user_id IN ({}) \
                 AND meta_key IN (?, ?, ?) ORDER BY id",
                vec!["?"; ids.len()].join(", ")
            ),
            &binds,
        )
        .await?;
        for (id, key, value) in rows {
            if let Ok(Value::String(text)) = serde_json::from_str(&value) {
                meta.insert((id, key), text);
            }
        }
        Ok(meta)
    }

    /// The published posts of users `ids`, as `count_many_users_posts`.
    async fn post_counts(db: &Database, ids: &[i64]) -> Result<HashMap<i64, i64>, Error> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut binds: Vec<Sql> = vec!["post".into(), "publish".into()];
        binds.extend(ids.iter().map(|id| Sql::from(*id)));
        let rows: Vec<(i64, i64)> = raw::fetch_all(
            db,
            &format!(
                "SELECT author_id, COUNT(*) FROM posts WHERE post_type = ? AND status = ? \
                 AND author_id IN ({}) GROUP BY author_id",
                vec!["?"; ids.len()].join(", ")
            ),
            &binds,
        )
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// `row` with the user's first and last names, website and role, for the edit form.
    async fn with_profile(&self, db: &Database, mut row: Row) -> Result<Row, Error> {
        let Some(id) = row.get("id").and_then(Value::as_i64) else {
            return Ok(row);
        };
        for (name, value) in
            location_fields::load_values(db, &FieldLocation::User(id), &self.custom).await?
        {
            row.insert(name, value);
        }
        let meta = Self::meta(db, &[id]).await?;
        let get = |key: &str| meta.get(&(id, key.to_owned())).cloned().unwrap_or_default();
        row.insert(FIRST_NAME.into(), json!(get(FIRST_NAME)));
        row.insert(LAST_NAME.into(), json!(get(LAST_NAME)));
        row.insert(URL.into(), json!(get(USER_URL)));
        let role = role_names(&row)
            .into_iter()
            .find(|role| role != IGNITE_SUPER_ADMIN)
            .unwrap_or_default();
        row.insert(ROLE.into(), json!(role));
        Ok(row)
    }

    /// Saves the form's field group fields that apply to user `id`, as its roles now are: the
    /// roles `roles_input` set, or the stored ones when the form has no role.
    async fn save_fields(&self, db: &Database, id: i64, input: &Row) -> Result<(), Error> {
        let roles: Vec<String> = match input.get("roles").and_then(Value::as_array) {
            Some(list) => list
                .iter()
                .filter_map(|role| role.as_str().map(str::to_owned))
                .collect(),
            None => authz::roles_of(db, id).await.map_err(database_error)?,
        };
        let applying: Vec<LocationField> = self
            .custom
            .iter()
            .filter(|field| {
                location_fields::group_applies_to_user(&self.registry, &field.group, &roles)
            })
            .cloned()
            .collect();
        location_fields::save_values(
            db,
            self.hooks.as_deref(),
            &FieldLocation::User(id),
            &applying,
            input,
        )
        .await
    }

    /// Stores the form's first and last names and website for user `id`.
    async fn save_profile(db: &Database, id: i64, input: &Row) -> Result<(), Error> {
        for (field, key) in [
            (FIRST_NAME, FIRST_NAME),
            (LAST_NAME, LAST_NAME),
            (URL, USER_URL),
        ] {
            if let Some(Value::String(text)) = input.get(field) {
                // The website as `edit_user` cleans it (checked before, by `refused_fields`).
                let text = if field == URL {
                    normalize_url(text).unwrap_or_else(|_| text.trim().to_owned())
                } else {
                    text.trim().to_owned()
                };
                set_user_meta(db, id, key, &json!(text))
                    .await
                    .map_err(|e| match e {
                        mission_control_core::content::MetaError::Database(e) => e,
                        mission_control_core::content::MetaError::InvalidJson(e) => {
                            Error::Database(orbit_orm::__sqlx::Error::Protocol(e.to_string()))
                        }
                    })?;
            }
        }
        Ok(())
    }

    /// Whether another user than `id` has the username `name`.
    async fn username_taken(db: &Database, name: &str, id: i64) -> Result<bool, Error> {
        let n: i64 = raw::fetch_scalar(
            db,
            "SELECT COUNT(*) FROM users WHERE name = ? AND id <> ?",
            &[name.trim().into(), id.into()],
        )
        .await?;
        Ok(n > 0)
    }

    /// The form's `role` as Ignite's `roles`: the chosen role, and `super-admin` when the user
    /// `target` holds it (it is not a WordPress role, so the select does not offer it). A new
    /// user (`target` `None`) sent without a role gets the site's New User Default Role, as
    /// `wp_insert_user` gives `get_option( 'default_role' )`.
    async fn roles_input(db: &Database, input: &mut Row, target: Option<i64>) -> Result<(), Error> {
        let role = input.remove(ROLE);
        let chosen = role
            .as_ref()
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|role| !role.is_empty())
            .map(str::to_owned);
        let mut roles: Vec<String> = match (chosen, target) {
            (Some(role), _) => vec![role],
            (None, None) => new_user_default_role(db).await?.into_iter().collect(),
            // An existing user's form without the field leaves the roles alone.
            (None, Some(_)) if role.is_none() => return Ok(()),
            (None, Some(_)) => Vec::new(),
        };
        if let Some(id) = target {
            let current = authz::roles_of(db, id).await.map_err(database_error)?;
            if current.iter().any(|r| r == IGNITE_SUPER_ADMIN) {
                roles.push(IGNITE_SUPER_ADMIN.to_owned());
            }
        }
        input.insert("roles".into(), json!(roles));
        Ok(())
    }

    /// WordPress's checks of Add New User and Edit User that Ignite's form does not make
    /// (`edit_user`): a username `validate_username` refuses (on Add New User only, as a username
    /// is not changed) and an email `is_email` refuses, each with WordPress's message.
    fn refused_fields(input: &Row, new_user: bool) -> Option<ValidationError> {
        let mut refused: Vec<(&str, &str)> = Vec::new();
        if new_user && !validate_username(text_of(input, "name")) {
            refused.push(("name", INVALID_USERNAME));
        }
        let email = text_of(input, "email").trim();
        if !email.is_empty() && !is_email(email) {
            refused.push(("email", INVALID_EMAIL));
        }
        // The website: `edit_user` cleans it (`example.com` is `http://example.com`); one it
        // cannot make an address of is refused.
        if let Err(message) = normalize_url(text_of(input, URL)) {
            refused.push((URL, message));
        }
        (!refused.is_empty()).then(|| ValidationError::with_messages(refused))
    }

    /// WordPress's "This email is already registered. Please choose another one." when another
    /// user than `id` (0 for a new user) has the form's email (`edit_user`'s `email_exists`).
    async fn email_refusal(
        db: &Database,
        input: &Row,
        id: i64,
    ) -> Result<Option<ValidationError>, Error> {
        let email = text_of(input, "email").trim();
        if email.is_empty() || !is_email(email) {
            return Ok(None);
        }
        let taken = ignite_panel::users::email_taken(db, email, id).await?;
        Ok(taken.then(|| ValidationError::with_messages([("email", EMAIL_EXISTS)])))
    }

    /// The roles the Role select offers: WordPress's five in their order, then the others, but
    /// not Ignite's `super-admin`.
    async fn role_choices(db: &Database) -> Result<Vec<(String, String)>, Error> {
        let stored = authz::roles(db).await.map_err(database_error)?;
        let mut names: Vec<String> = WORDPRESS_ROLES
            .iter()
            .filter(|role| stored.iter().any(|s| s == *role))
            .map(|role| (*role).to_owned())
            .collect();
        for role in stored {
            if role != IGNITE_SUPER_ADMIN && !names.contains(&role) {
                names.push(role);
            }
        }
        Ok(names
            .into_iter()
            .map(|role| {
                let label = role_label(&role);
                (role, label)
            })
            .collect())
    }
}

impl RuntimeData for McUsersData {
    fn list<'a>(&'a self, db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let mut page = UsersData.list(db, query).await?;
            let ids: Vec<i64> = page
                .rows
                .iter()
                .filter_map(|row| row.get("id").and_then(Value::as_i64))
                .collect();
            let meta = Self::meta(db, &ids).await?;
            let posts = Self::post_counts(db, &ids).await?;
            let avatars = super::avatars::urls(db, &ids).await?;
            for row in &mut page.rows {
                let Some(id) = row.get("id").and_then(Value::as_i64) else {
                    continue;
                };
                let get = |key: &str| meta.get(&(id, key.to_owned())).cloned().unwrap_or_default();
                let name = format!("{} {}", get(FIRST_NAME), get(LAST_NAME));
                row.insert(DISPLAY_NAME.into(), json!(name.trim()));
                row.insert(POSTS.into(), json!(posts.get(&id).copied().unwrap_or(0)));
                row.insert(
                    AVATAR.into(),
                    json!(avatars.get(&id).map_or("", String::as_str)),
                );
            }
            Ok(page)
        })
    }

    /// The list, with the signed-in user's own row marked ([`CURRENT_USER`]), so its Delete is
    /// not offered.
    fn list_for<'a>(
        &'a self,
        db: &'a Database,
        user: &'a ActingUser,
        query: &'a ListQuery,
    ) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let mut page = self.list(db, query).await?;
            for row in &mut page.rows {
                if row.get("id").and_then(Value::as_i64) == Some(user.id()) {
                    row.insert(CURRENT_USER.into(), json!(true));
                }
            }
            Ok(page)
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            match UsersData.find(db, id).await? {
                Some(row) => Ok(Some(self.with_profile(db, row).await?)),
                None => Ok(None),
            }
        })
    }

    fn create<'a>(&'a self, db: &'a Database, mut input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            Self::roles_input(db, &mut input, None).await?;
            let row = UsersData.create(db, input.clone()).await?;
            let id = row.get("id").and_then(Value::as_i64).unwrap_or_default();
            Self::save_profile(db, id, &input).await?;
            self.save_fields(db, id, &input).await?;
            self.fired_register(db, id).await;
            self.with_profile(db, row).await
        })
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, mut input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            Self::roles_input(db, &mut input, Some(id)).await?;
            let row = UsersData.update(db, id, input.clone()).await?;
            Self::save_profile(db, id, &input).await?;
            self.save_fields(db, id, &input).await?;
            self.fired_update(id).await;
            self.with_profile(db, row).await
        })
    }

    fn delete<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, u64> {
        UsersData.delete(db, id)
    }

    fn options<'a>(
        &'a self,
        db: &'a Database,
        field: &'a str,
    ) -> RuntimeFuture<'a, Vec<(String, String)>> {
        Box::pin(async move {
            if field == ROLE {
                Self::role_choices(db).await
            } else {
                Ok(Vec::new())
            }
        })
    }

    fn find_for<'a>(
        &'a self,
        db: &'a Database,
        user: &'a ActingUser,
        id: i64,
    ) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            match UsersData.find_for(db, user, id).await? {
                Some(row) => Ok(Some(self.with_profile(db, row).await?)),
                None => Ok(None),
            }
        })
    }

    fn try_create_for<'a>(
        &'a self,
        db: &'a Database,
        user: &'a ActingUser,
        mut input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(async move {
            if let Some(refused) = Self::refused_fields(&input, true) {
                return Ok(Err(refused));
            }
            if let Some(refused) = Self::email_refusal(db, &input, 0).await? {
                return Ok(Err(refused));
            }
            if Self::username_taken(db, text_of(&input, "name"), 0).await? {
                return Ok(Err(ValidationError::with_messages([(
                    "name",
                    USERNAME_TAKEN,
                )])));
            }
            Self::roles_input(db, &mut input, None).await?;
            let row = match UsersData.try_create_for(db, user, input.clone()).await? {
                Ok(row) => row,
                Err(refused) => return Ok(Err(refused)),
            };
            let id = row.get("id").and_then(Value::as_i64).unwrap_or_default();
            Self::save_profile(db, id, &input).await?;
            self.save_fields(db, id, &input).await?;
            self.fired_register(db, id).await;
            Ok(Ok(self.with_profile(db, row).await?))
        })
    }

    fn try_update_for<'a>(
        &'a self,
        db: &'a Database,
        user: &'a ActingUser,
        id: i64,
        mut input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(async move {
            // The username is not changed (the field is disabled on the edit form).
            input.remove("name");
            if let Some(refused) = Self::refused_fields(&input, false) {
                return Ok(Err(refused));
            }
            if let Some(refused) = Self::email_refusal(db, &input, id).await? {
                return Ok(Err(refused));
            }
            Self::roles_input(db, &mut input, Some(id)).await?;
            let row = match UsersData
                .try_update_for(db, user, id, input.clone())
                .await?
            {
                Ok(row) => row,
                Err(refused) => return Ok(Err(refused)),
            };
            Self::save_profile(db, id, &input).await?;
            self.save_fields(db, id, &input).await?;
            self.fired_update(id).await;
            Ok(Ok(self.with_profile(db, row).await?))
        })
    }

    fn tabs_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
    ) -> RuntimeFuture<'a, Option<Vec<Tab>>> {
        Box::pin(async move {
            // `WP_Users_List_Table::get_views`: All, then each role with users, by its label.
            let mut tabs = vec![Tab::make("all").label("All")];
            for (role, label) in Self::role_choices(db).await? {
                if role == "all" {
                    continue;
                }
                tabs.push(Tab::make(role.clone()).label(label).where_eq("role", role));
            }
            Ok(Some(tabs))
        })
    }

    /// Ignite's checks of the users form, and the lengths WordPress stores ([`USER_RULES`]).
    fn validate_form(&self, form: &FormInput, operation: Operation) -> FieldErrors {
        let mut errors = UsersData.validate_form(form, operation);
        for (field, message) in field_checks::refusals(&USER_RULES, form) {
            errors.entry(field).or_insert(message);
        }
        errors
    }
}

/// The lengths `wp_insert_user` refuses, with its messages: a username longer than 60
/// characters and an email longer than 100 (the website's is `normalize_url`'s).
const USER_RULES: [FieldRule; 2] = [
    FieldRule::chars("name", "Username", MAX_USERNAME_CHARS).with_message(USERNAME_TOO_LONG),
    FieldRule::chars("email", "Email", MAX_EMAIL_CHARS).with_message(EMAIL_TOO_LONG),
];

/// WordPress's "Generate password" button beside the password of Add New User and Edit User
/// (`user-new`'s `wp-generate-pw`): it fills the field with a new 24-character password,
/// shown, as `wp_generate_password( 24 )` does.
pub(crate) struct UserFormViews;

/// The button and its script, put after the password input.
const GENERATE_PASSWORD: &str = "<button type=\"button\" class=\"ig-btn button wp-generate-pw\" \
data-mc-generate-password>Generate password</button><script>(function(){var b=document.\
querySelector('[data-mc-generate-password]');if(!b)return;b.addEventListener('click',\
function(){var c='abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()',\
r=new Uint32Array(24),p='';crypto.getRandomValues(r);for(var i=0;i<r.length;i++)p+=c[r[i]%c.\
length];var f=document.getElementById('password');f.type='text';f.value=p;f.focus();});})();\
</script>";

/// The password input the panel renders.
const PASSWORD_INPUT: &str = "id=\"password\" name=\"password\" type=\"password\"";

/// The form with the "Generate password" button after its password input, or `None` when it
/// has no password input.
fn with_generate_password(html: &str) -> Option<String> {
    let start = html.find(PASSWORD_INPUT)?;
    let end = start + html[start..].find('>')? + 1;
    Some(format!(
        "{}{GENERATE_PASSWORD}{}",
        &html[..end],
        &html[end..]
    ))
}

/// WordPress's capabilities in the groups of its capability reference (Roles and Capabilities):
/// the heading and the capabilities of each, in order. A capability of none (a custom post
/// type's `edit_books`, a plugin's own) is listed last under [`OTHER_CAPABILITIES`].
const CAPABILITY_GROUPS: &[(&str, &[&str])] = &[
    (
        "Posts",
        &[
            "edit_posts",
            "edit_others_posts",
            "edit_published_posts",
            "edit_private_posts",
            "publish_posts",
            "read_private_posts",
            "delete_posts",
            "delete_others_posts",
            "delete_published_posts",
            "delete_private_posts",
        ],
    ),
    (
        "Pages",
        &[
            "edit_pages",
            "edit_others_pages",
            "edit_published_pages",
            "edit_private_pages",
            "publish_pages",
            "read_private_pages",
            "delete_pages",
            "delete_others_pages",
            "delete_published_pages",
            "delete_private_pages",
        ],
    ),
    (
        "Media, comments and categories",
        &[
            "upload_files",
            "moderate_comments",
            "manage_categories",
            "manage_links",
        ],
    ),
    (
        "Appearance",
        &[
            "switch_themes",
            "edit_themes",
            "install_themes",
            "update_themes",
            "delete_themes",
            "edit_theme_options",
        ],
    ),
    (
        "Plugins",
        &[
            "activate_plugins",
            "edit_plugins",
            "install_plugins",
            "update_plugins",
            "delete_plugins",
        ],
    ),
    (
        "Users",
        &[
            "list_users",
            "create_users",
            "edit_users",
            "delete_users",
            "promote_users",
            "add_users",
            "remove_users",
        ],
    ),
    (
        "Site and tools",
        &[
            "manage_options",
            "import",
            "export",
            "update_core",
            "edit_dashboard",
            "edit_files",
            "unfiltered_html",
            "unfiltered_upload",
        ],
    ),
    ("Reading", &["read"]),
    (
        "Legacy levels",
        &[
            "level_0", "level_1", "level_2", "level_3", "level_4", "level_5", "level_6", "level_7",
            "level_8", "level_9", "level_10",
        ],
    ),
];

/// The heading of the capabilities that are in no group of [`CAPABILITY_GROUPS`].
const OTHER_CAPABILITIES: &str = "Other capabilities";

/// The Roles form with its Abilities select as WordPress's capability checkboxes, one group
/// (fieldset) for each of [`CAPABILITY_GROUPS`], then the others. Every ability the select
/// offers stays, checked when it was selected; `do_not_allow`, which WordPress never grants, is
/// not offered. A page without the select is returned as it is.
fn with_capability_groups(html: &str) -> String {
    const SELECT: &str =
        "<select class=\"ig-input min-h-32\" id=\"abilities\" name=\"abilities[]\" multiple>";
    let Some(start) = html.find(SELECT) else {
        return html.to_owned();
    };
    let Some(end) = html[start..].find("</select>").map(|end| start + end) else {
        return html.to_owned();
    };
    let mut offered: Vec<(String, bool)> = Vec::new();
    let mut rest = &html[start + SELECT.len()..end];
    while let Some(at) = rest.find("<option value=\"") {
        rest = &rest[at + "<option value=\"".len()..];
        let Some(close) = rest.find('"') else { break };
        let name = rest[..close].to_owned();
        let tag_end = rest.find('>').unwrap_or(rest.len());
        let selected = rest[close..tag_end].contains("selected");
        if !name.is_empty() && name != "do_not_allow" {
            offered.push((name, selected));
        }
    }
    let mut out = String::from("<div id=\"abilities\" class=\"grid gap-4\" role=\"group\">");
    let mut placed: Vec<&str> = Vec::new();
    let mut group = |heading: &str, names: Vec<&(String, bool)>| {
        if names.is_empty() {
            return;
        }
        out.push_str(&format!(
            "<fieldset class=\"mc-capability-group\"><legend class=\"ig-label\">{heading}</legend>\
             <div class=\"grid gap-1\">"
        ));
        for (name, selected) in names {
            out.push_str(&format!(
                "<label class=\"flex items-center gap-2\"><input type=\"checkbox\" \
                 name=\"abilities[]\" value=\"{name}\"{}> <span>{name}</span></label>",
                if *selected { " checked" } else { "" }
            ));
        }
        out.push_str("</div></fieldset>");
    };
    for (heading, names) in CAPABILITY_GROUPS {
        let members: Vec<&(String, bool)> = names
            .iter()
            .filter_map(|name| offered.iter().find(|(offer, _)| offer == name))
            .collect();
        placed.extend(members.iter().map(|(name, _)| name.as_str()));
        group(heading, members);
    }
    let others: Vec<&(String, bool)> = offered
        .iter()
        .filter(|(name, _)| !placed.contains(&name.as_str()))
        .collect();
    group(OTHER_CAPABILITIES, others);
    out.push_str("</div>");
    format!(
        "{}{out}{}",
        &html[..start],
        &html[end + "</select>".len()..]
    )
}

/// The Edit User form with the username read only and WordPress's note under it, as
/// `user-edit` shows it ("Usernames cannot be changed."). The server ignores a name sent anyway.
fn with_read_only_username(html: &str) -> String {
    const INPUT: &str = "id=\"name\" name=\"name\"";
    let Some(start) = html.find(INPUT) else {
        return html.to_owned();
    };
    let Some(end) = html[start..].find('>').map(|end| start + end + 1) else {
        return html.to_owned();
    };
    format!(
        "{}{INPUT} readonly aria-describedby=\"name-description\"{}<p class=\"mt-1.5 mb-0 text-sm\" \
         id=\"name-description\">Usernames cannot be changed.</p>{}",
        &html[..start],
        &html[start + INPUT.len()..end],
        &html[end..]
    )
}

/// Add New User's form with the Role select at `default` and without its blank placeholder.
fn with_default_role(html: &str, default: Option<&str>) -> String {
    super::forms::edit_select(html, ROLE, |options| {
        options.retain(|o| !o.value.is_empty());
        if !options.iter().any(|o| o.selected) {
            for option in options.iter_mut() {
                option.selected = Some(option.value.as_str()) == default;
            }
        }
    })
}

#[rocket::async_trait]
impl Fairing for UserFormViews {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control user forms",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        // The Roles forms, and again after a refused save (422): the abilities as WordPress's
        // capability checkboxes, in groups.
        let roles = format!("{ADMIN_PATH}/{ROLES_SLUG}");
        let path = request.uri().path().as_str();
        if (path == roles || path.starts_with(&format!("{roles}/")))
            && matches!(request.method(), Method::Get | Method::Post)
            && matches!(response.status(), Status::Ok | Status::UnprocessableEntity)
            && response.content_type() == Some(ContentType::HTML)
        {
            let Ok(html) = response.body_mut().to_string().await else {
                return;
            };
            let html = with_capability_groups(&html);
            response.set_sized_body(html.len(), Cursor::new(html));
            return;
        }
        // The form, or the Edit form again after a refused save (422).
        let refused = request.method() == Method::Post
            && response.status() == Status::UnprocessableEntity
            && request
                .uri()
                .path()
                .as_str()
                .rsplit('/')
                .next()
                .is_some_and(|id| id.parse::<i64>().is_ok());
        if !refused
            && (request.method() != Method::Get
                || response.status() != Status::Ok
                || response.content_type() != Some(ContentType::HTML))
        {
            return;
        }
        let list = format!("{ADMIN_PATH}/{USERS_SLUG}");
        if request.uri().path().as_str() == list {
            // The pictures, 32 pixels wide, as `users` shows them.
            let Ok(html) = response.body_mut().to_string().await else {
                return;
            };
            let html = super::media::with_images(&html, 32, "mc-list-avatar");
            response.set_sized_body(html.len(), Cursor::new(html));
            return;
        }
        let base = format!("{list}/");
        let Some(rest) = request.uri().path().as_str().strip_prefix(&base) else {
            return;
        };
        let new = rest == "new";
        let form = new
            || refused
            || rest
                .strip_suffix("/edit")
                .is_some_and(|id| id.parse::<i64>().is_ok());
        if !form {
            return;
        }
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        let mut html = with_generate_password(&html).unwrap_or(html);
        // The username is not changed (`user-edit` shows it read only).
        if !new {
            html = with_read_only_username(&html);
        }
        // Add New User's Role starts at the site's New User Default Role, as `user-new`
        // selects `get_option( 'default_role' )`, and offers no blank choice.
        if new && let Some(db) = request.rocket().state::<Arc<Database>>() {
            match new_user_default_role(db).await {
                Ok(default) => html = with_default_role(&html, default.as_deref()),
                Err(e) => log::error!("Could not read the New User Default Role: {e}"),
            }
        }
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_gets_wordpresss_generate_button() {
        let html = "<input class=\"ig-input\" id=\"password\" name=\"password\" type=\"password\" value=\"\"><p>x</p>";
        let out = with_generate_password(html).unwrap();
        assert!(out.starts_with(
            "<input class=\"ig-input\" id=\"password\" name=\"password\" type=\"password\" value=\"\"><button"
        ));
        assert!(out.contains(">Generate password</button>"));
        assert!(out.ends_with("</script><p>x</p>"));
        assert_eq!(with_generate_password("<p>no form</p>"), None);
    }

    #[test]
    fn the_screens_check_wordpresss_capabilities() {
        use ignite_panel::ignite_core::{RegisteredResource, ResourceAction};
        let users =
            RegisteredResource::new(users_screen(None, Arc::new(Registry::default()))).unwrap();
        assert_eq!(users.ability_for(ResourceAction::ViewAny), "list_users");
        assert_eq!(users.ability_for(ResourceAction::Create), "create_users");
        assert_eq!(users.ability_for(ResourceAction::Update), "edit_users");
        assert_eq!(users.ability_for(ResourceAction::Delete), "delete_users");
        let roles = RegisteredResource::new(roles_screen()).unwrap();
        assert_eq!(roles.ability_for(ResourceAction::ViewAny), "promote_users");
        assert_eq!(roles.ability_for(ResourceAction::Update), "promote_users");
    }
}
