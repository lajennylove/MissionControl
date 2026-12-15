# 10. Users and roles

Roles and capabilities are WordPress's, stored in Ignite's role tables. Application passwords are WordPress 6.8's. Bulk actions come from Ignite 0.7.1 (Filament's `BulkAction` shape, rendered as WordPress's select above the table).

## Users

Users are Ignite's (its `users` table: `id`, `name`, `email`, `created_at`). The username a person signs in with is the email. WordPress's profile data are user meta: `first_name`, `last_name`, `nickname`, `description`, `locale`, `user_url` and the avatar id `mc_avatar` (a media library attachment; the profile form's hidden marker `mc_avatar_shown` says the picture field was on the form, so a blank value clears the picture). Users have no capabilities of their own (WordPress's per-user grants are not stored in Ignite).

Screens (see [Admin screens](07-admin-screens.md)): All Users (`list_users`), Add New User (`create_users`), Edit User (`edit_users`), Delete (`delete_users`), Roles (`promote_users`), Your Profile.

- **Add New User:** Username, Email, First Name, Last Name, Website, Password ("Generate password") and Role (starts at the site's New User Default Role, the `default_role` option; Subscriber by default). A taken username is refused with "Sorry, that username already exists!"; one `validate_username` refuses gets its WordPress message; a bad email gets "The email address is not correct."
- **Edit User:** the same fields; the username is read-only ("Usernames cannot be changed."); a blank password keeps the stored one.
- No Delete on the signed-in user's own row.
- A website that cannot be made into an address is refused with "Please enter a valid URL." (a decision that differs from WordPress, which never refuses it).

Source: `crates/mission-control/src/admin/users.rs` (module docs), `users/profile.rs`; `docs/mc-t04-fixes.md`.

## The WordPress roles

Five roles, created once with WordPress's default capabilities (`populate_roles`): `administrator`, `editor`, `author`, `contributor`, `subscriber` (`WORDPRESS_ROLES`). Ignite's `super-admin` counts as an administrator (`IGNITE_SUPER_ADMIN`). A role made before its capabilities were stored (by the installer, or an earlier version) is given WordPress's defaults at start.

| Role | Capabilities (WordPress's `populate_roles_160`, `_210`, `_300`) |
| --- | --- |
| `administrator` | Everything below, plus `switch_themes`, `edit_themes`, `activate_plugins`, `edit_plugins`, `edit_users`, `edit_files`, `manage_options`, `import`, `unfiltered_html`, `delete_users`, `create_users`, `unfiltered_upload`, `edit_dashboard`, `update_plugins`, `delete_plugins`, `install_plugins`, `update_themes`, `install_themes`, `update_core`, `list_users`, `remove_users`, `promote_users`, `edit_theme_options`, `delete_themes`, `export`, and `level_0` to `level_10`. |
| `editor` | `moderate_comments`, `manage_categories`, `manage_links`, `upload_files`, `unfiltered_html`, posts and pages: edit, publish, delete, others', published, private (`edit_posts`, `edit_others_posts`, `edit_published_posts`, `publish_posts`, `edit_pages`, `edit_others_pages`, `edit_published_pages`, `publish_pages`, `delete_pages`, `delete_others_pages`, `delete_published_pages`, `delete_posts`, `delete_others_posts`, `delete_published_posts`, `delete_private_posts`, `edit_private_posts`, `read_private_posts`, `delete_private_pages`, `edit_private_pages`, `read_private_pages`), `read`, `level_0` to `level_7`. |
| `author` | `upload_files`, `edit_posts`, `edit_published_posts`, `publish_posts`, `delete_posts`, `delete_published_posts`, `read`, `level_0` to `level_2`. |
| `contributor` | `edit_posts`, `delete_posts`, `read`, `level_0`, `level_1`. |
| `subscriber` | `read`, `level_0`. |

Behaviour that follows from this: administrators and editors see and edit every post and page; authors and contributors see and edit only their own posts (not pages); an author publishes, a contributor's Published is saved as Pending; contributors' and authors' HTML is filtered by kses (no `unfiltered_html`); subscribers reach the dashboard and their profile only.

### Checking a capability

`mission_control_core::users`:

| Item | Use |
| --- | --- |
| `UserCaps::with_default_roles(id, &[role], &extra)` / `from_roles(...)` | A user's capabilities (`allcaps`). |
| `has_cap(&user, "publish_posts")` | WordPress's `has_cap` for a primitive capability. |
| `can(&user, "edit_post", Some(Object::Post(...)))` | WordPress's `current_user_can` with `map_meta_cap`: maps a check on one object to primitive capabilities. |
| `PostTypeCaps`, `TaxonomyCaps`, `SitePages`, `PostContext`, `TermContext` | The objects `map_meta_cap` needs. |
| `all_capabilities()`, `is_capability_name(name)` | Capability names (no `.`; Ignite's own resource abilities such as `post.viewAny` are not WordPress capabilities and are left out). |
| `IgniteUserRoles` (a `UserRoles` provider) | Reads a user's roles from Ignite's tables; also `InMemoryUserRoles` and `NoUserRoles` for tests. |
| `users_with_cap`, `ignite_roles_with_cap`, `role_choices`, `new_user_default_role` | Helpers for the admin forms. |

Ignite keeps roles in `roles` (by `name`), gives them to users in `role_user`, and gives each role its permissions in `role_permission` (the Spatie laravel-permission shape). A role's capabilities are its permissions whose names are WordPress capabilities; the Roles screen changes them and the next request reads them (as WordPress reads `wp_user_roles`). Any role counts, the five and the ones made on the Roles screen. Each screen's abilities are the WordPress capabilities it checks (`ScreenCaps`); Ignite's per-screen `<slug>.viewAny` abilities are not used (decided in MC-T04-FIX2).

Source: `users/capabilities.rs`, `users/meta_cap.rs`, `users/ignite_roles.rs`, `users/user_roles.rs`, `admin.rs` (module docs "Roles and capabilities"); `docs/mc-t04-fixes.md` (G16).

## The Roles screen

Users > Roles at `/mc-admin/roles`, ability `promote_users`. A role's capabilities are WordPress's capability checkboxes in groups. A change applies from the next request. The administrator role has no Delete.

Creating the first role before the site's first start: `mission-control-app ignite role create administrator` (only before the first start; a role made this way gets WordPress's capabilities at the next start). See [Getting started](01-getting-started.md).

Source: `crates/mission-control/src/admin/users.rs`, `README.md`; commit `983f58d` (role form).

## Application passwords

Passwords a user creates for REST clients, sent by HTTP Basic. Rules (24 characters, shown once, only available over HTTPS or with `MC_ENV=local`, login by email or username, refusals as 401 `invalid_email`, `invalid_username`, `incorrect_password`) are in [REST API](06-rest-api.md). Management is on the user's profile page: create (`POST /mc-admin/profile/application-passwords`), revoke one (`.../revoke`) and revoke all (`.../revoke-all`). Table `application_passwords`; a hash made by WordPress 6.8 verifies here too.

Source: `users/app_password.rs`, `crates/mission-control/src/admin/profile.rs`.

## Bulk actions (Ignite 0.7.1)

Ignite 0.7.1 adds bulk actions to runtime resources. Mission Control uses them in two places.

| Screen | Bulk actions | Authorization |
| --- | --- | --- |
| Users | Five: `role-administrator`, `role-editor`, `role-author`, `role-contributor`, `role-subscriber`, labelled "Change role to <Role>". Each runs the same `change_role` as before for every ticked row. | `edit_users` on the screen; per record `promote_users`; no self-demotion without user editing; `super-admin` only by a super-admin. A user with `edit_users` but not `promote_users` gets "Sorry, you are not allowed to give users that role." (0 of N processed). |
| Posts, Pages, custom types | `trash`, "Move to Trash". Calls the row's `trash_row`. | The type's update ability; per post `delete_post`. Hidden for a post already in the trash. |

The API (Ignite): `RuntimeResource::bulk_action(BulkAction::make("name").label(..).authorize(ActionAbility::..).hidden(..).visible(..).action(..).success_notification_title("... :count ..."))`. A handler answers `Ok(Ok(()))` (done), `Ok(Err(message))` (refuse this record) or a database error. The UI is a select above the table with an Apply button (WordPress's pattern): the form posts `bulk_action` and `ids[]` to `POST /mc-admin/{slug}/bulk`. The notice is the success title with `:count`; a partial run shows "N of M records processed. <reasons>". The select-all box selects the current page only.

Differences from WordPress and Filament, from the reports: no singular form of the success title ("Changed roles for 1 users."); no `requiresConfirmation`, `BulkActionGroup` or "select all across pages"; no "Delete Permanently" or "Restore" bulk actions and nothing for the trash view; the post select appears for anyone who may update the type (`edit_posts`) where WordPress shows it by `delete_posts`; the URLs are not WordPress's (`action` and `post[]`). The route `POST /{slug}/bulk` ranks before `POST /{slug}/<id>`, so a record keyed `bulk` cannot be updated by that route (numeric ids are not affected).

Source: `docs/ignite-bulk-report.md`, `docs/ignite-0.7.1-release-prep.md`, `docs/mc-t03-bulk.md`; `crates/mission-control/src/admin/users.rs`, `types/resource.rs`.
