# 11. Plugins

Mission Control plugins are WebAssembly components run in wasmtime's sandbox, built against a WIT interface. The lifecycle (install, activate, deactivate, recovery) follows WordPress's plugin screens and recovery mode; the sandbox and permissions follow browser extensions and Laravel's package conventions (a manifest, explicit permissions).

## What a plugin is

A zip with a manifest (`plugin.toml`) and a component (`plugin.wasm`, `MODULE_FILE`), plus any files the plugin reads. The plugin API version is `HOST_API_VERSION` (`0.1.0`), the version of the WIT package `mission-control:plugin@0.1.0`; it changes with the WIT interface, not with Mission Control's own version.

Source: `crates/mission-control-core/src/plugins/{mod,manifest,host}.rs`, `wit/mission-control.wit`.

### The manifest (`plugin.toml`)

Parsing is strict: an unknown key, an unknown permission or a value of the wrong type is refused. At most 64 KiB.

| Key | WordPress header | Notes |
| --- | --- | --- |
| `slug` | plugin folder name | Required. Lowercase ASCII letters, digits and single `-`, starts with a letter, ends with a letter or digit, at most 32 bytes. Not `mc`, `wp`, `oembed`, `batch`, `mission-control`, `sqlite`, and not starting with `mc-`, `wp-` or `sqlite-`. It names the REST namespace `<slug>/v1` and prefixes table names (`acme_forms__entries`). |
| `name` | Plugin Name | Required. |
| `version` | Version | Required, a semantic version. |
| `license` | License | Required; any licence is accepted, GPL-compatible ones are marked. |
| `license_uri`, `plugin_uri`, `author`, `author_uri`, `description` | same | Optional. |
| `requires` | Requires at least | The oldest plugin API version (`"0.1"` means 0.1.0 or newer). Install and activation refuse a newer one. |
| `permissions` | none | See below. |
| `hosts` | none | Hosts the plugin may call; not empty exactly when `http` is granted. At most 64. |

Permissions (kebab case): `hooks`, `read-content`, `write-content`, `migrations`, `register-types`, `admin-pages`, `rest-routes`, `shortcodes`, `http`, `data-files`. The host links only the interfaces the manifest grants (a plugin that imports another fails to load, naming the import and the permission). **Only five interfaces exist** (`INTERFACES`): `logging` (always linked), `hooks` (`hooks`), `content-read` (`read-content`), `content-write` (`write-content`), `types` (`register-types`); plus the optional exported `migrations` interface (`migrations`). The permissions `admin-pages`, `rest-routes`, `shortcodes`, `http` and `data-files` are declared in the manifest but have no host interface at `acfb496`.

Source: `plugins/manifest.rs`, `plugins/host.rs` (`INTERFACES`), `wit/mission-control.wit`.

## The host and its events

A plugin exports the `handler` interface:

| Export | When | Acting user |
| --- | --- | --- |
| `init()` | Every load, at every start and when the owner activates it (before `activate`). The only place to subscribe to hooks and register types (WordPress's main plugin file). An error deactivates the plugin and tells the owner. | none (a visitor) |
| `activate()` | Once when the owner activates it, after `init` (`register_activation_hook`). An error refuses the activation. | the owner |
| `deactivate()` | Once when the owner deactivates it (`register_deactivation_hook`). An error is logged; the plugin is deactivated anyway. | the owner |
| `on-action(name, payload-json)` | An action the plugin subscribed to fires. An error is logged; other subscribers still run. | the acting user |
| `apply-filter(name, value-json, args-json)` | A filter the plugin subscribed to is applied. Return the new value as JSON of the same shape; an error, or a value that does not read back as the filter's type, keeps the value as it was. `args-json` is `[]` for every filter at this version. | the acting user |

Imports a plugin may use:

| Interface | Functions |
| --- | --- |
| `logging` | `log(level, message)`: at most 100 lines and 64 KiB per call; a message is cut at 4096 characters. |
| `hooks` | `add-action(name, priority)`, `add-filter(name, priority)`: only in `init`; at most 512 subscriptions; the name is 1 to 128 bytes of printable ASCII; a denied name fails. |
| `content-read` | `get-post(id)`, `get-post-meta(post-id, key)`, with the acting user's capabilities. |
| `content-write` | `update-post(id, changes)` (as an editor's save, needs `edit_post`), `set-post-meta`, `delete-post-meta`. |
| `types` | `register-post-type`, `register-taxonomy`, `register-field-group` (JSON definitions), in `init` only; at most 256 together. |

A subscriber sees each payload and value, and **a filter's new value is taken as given**: it is not passed through kses or any other check. Hence the deny list.

### Which events a plugin can actually receive

Subscriptions go to the typed JSON registry. `mc_do_action` and `mc_apply_filter` never call that registry, so at `acfb496` a plugin receives only the typed hooks: the filter `the_content`, the action `publish_future_post` (payload the post id) and the scheduler's `mc_scheduled_auto_draft_delete`. A plugin that subscribes to `mc_head`, `mc_save_post` or any other `mc_*` name, or to a WordPress alias such as `wp_head`, is accepted but is never called. See [Hooks](04-hooks.md).

Source: `plugins/host.rs` (module docs), `hooks/mc.rs`, `hooks/mod.rs`; `wit/mission-control.wit`; `docs/mc-t17h-hooks.md` (gap 10).

## The aliases and the deny list

Both are in [Hooks](04-hooks.md): `HOOK_ALIASES` (30 rows; a WordPress name is mapped to its `mc_` name before the deny check) and `DENIED_HOOKS` (100 names) with `DENIED_HOOK_PREFIXES` (`auth_`, `secure_auth_`, `secure_logged_in_`, `session_token_manager`). Rule when core adds a hook: if it decides who may do what, carries a credential or switches a check off, add it to `DENIED_HOOKS` under the `mc_` name core fires. The two user hooks `mc_user_register` and `mc_profile_update` are denied.

## Lifecycle (install, activate, delete, recover)

`Plugins` (`plugins/lifecycle.rs`):

| Method | What |
| --- | --- |
| `Plugins::new(hooks, db, registry, &plugins_dir, limits)` | The registry, plugins in `MC_PLUGINS_DIR`. |
| `install(&zip)` | Unpacks into `MC_PLUGINS_DIR/<slug>` (not activated). Checks before writing anything: zip size, entry count, unpacked bytes and per-entry compression ratio (`InstallLimits`); no corrupt, encrypted or non-deflate entries; every path stays inside the folder (no `..`, absolute, backslash, control characters; ASCII names; no case collisions; no symlinks); the manifest parses and `requires` is not newer than the host; the component compiles and imports only what the manifest grants. Written to a hidden `.mc-install.*` folder and moved with one rename. A slug already installed is refused (replacing is not built). |
| `activate(slug, user)` | Option `active_plugins` (a sorted JSON list, at most 256). Runs `init` then `activate`. |
| `deactivate(slug, user)` | Runs `deactivate`, removes the plugin's hooks and registered types. |
| `delete(slug, remove_data)` | Deletes the folder; with `remove_data`, rolls back the plugin's migrations. |
| `boot()` | At start, runs `init` of every active plugin. A plugin that fails (or past the limit) is deactivated with a notice for the owner. |
| `spawn_recovery()`, `recover()` | Writes run-time failures to the database (WordPress's recovery mode). |
| `notices()`, `notify_owner`, `dismiss_notice` | Notices are kept in the option `mission_control_plugin_notices` (at most 100, one per plugin, at most `MAX_NOTICE_CHARS` characters; escape them as HTML). |

**There is no Plugins screen in the admin** at `acfb496` (no source file under `admin/` or `mission-control/src/admin/` builds one); the lifecycle is code only: no code in `mission-control` or `mission-control-app` calls `install`, `activate` or `delete` (only `Plugins::new`, `boot` and `spawn_recovery` run at start). A site installs a plugin by calling `Plugins` from its own code.

### Limits (per plugin)

Fuel per call 1,000,000,000 (about one unit per WebAssembly instruction; a plugin that loops forever is stopped after about 0.1 s); fuel per host call 1,000,000 (about 1,000 host calls per plugin call); log 100 lines and 64 KiB per call; memory 64 MiB; tables 100,000 elements; at most 64 instances, 8 memories, 64 tables; component at most 32 MiB; payload or filter value at most 4 MiB of JSON; at most 4 nested plugin calls on a thread. A plugin that traps is marked failed, its hooks and types are removed, and the owner is told; the call that failed returns (a filter keeps the value it was given).

### Migrations

A plugin that exports the `migrations` interface (permission `migrations`) ships its tables as JSON that the host checks and runs on activation; tables are prefixed with the slug (`acme_forms__entries`); the host records them in the `plugin_migrations` table and rolls them back on delete with data.

Source: `plugins/lifecycle.rs`, `plugins/migrations.rs`, `plugins/host.rs` (limits).
