# 4. Actions and filters (Hooks)

The hook system: WordPress's actions and filters with string names, typed Rust payloads and async callbacks. Names are WordPress's name with the `mc_` prefix. The shape follows Laravel's event dispatcher (a named event with a typed payload; listeners own what they need) and Filament's render hooks (`FilamentView::registerRenderHook`, named insertion points that print HTML) for `mc_head` and `mc_footer`; the behaviour (priorities, `did_action`) follows WordPress.

## The API

Methods of `mission_control_core::hooks::Hooks` (`hooks/mc.rs`):

| Method | WordPress | Notes |
| --- | --- | --- |
| `mc_add_action(name, callback, priority) -> CallbackId` | `add_action` | The callback gets the payload as `Arc<A>` and may `.await`. |
| `mc_add_action_as(owner, name, callback, priority)` | `add_action` | Takes an `Owner` so `remove_owner` and `remove_plugin` can remove it. |
| `mc_do_action(name, payload).await` | `do_action` | Runs every callback in priority order. An action nobody hooked does nothing. Counts the run for `mc_did_action`. |
| `mc_add_filter(name, callback, priority) -> CallbackId` | `add_filter` | The callback gets the value and the `args`, and returns the new value. |
| `mc_add_filter_as(owner, name, callback, priority)` | `add_filter` | As above, with an owner. |
| `mc_apply_filter(name, value, args).await -> V` | `apply_filters` | Passes the value through each callback in turn. |
| `mc_remove_action(name, id) -> bool` | `remove_action` | By the id `mc_add_action` returned. |
| `mc_remove_filter(name, id) -> bool` | `remove_filter` | |
| `mc_has_action(name) -> bool` | `has_action` | |
| `mc_has_filter(name) -> bool` | `has_filter` | |
| `mc_did_action(name) -> u64` | `did_action` | How many times the action ran. |

```rust
// Actions: the callback gets the payload as Arc<A>; it may .await.
hooks.mc_add_action("mc_head", |args: Arc<HeadArgs>| async move { args.out.print("<meta ...>"); }, 10);
hooks.mc_do_action("mc_my_event", payload).await;

// Filters: the callback gets the value and the args, and returns the new value.
hooks.mc_add_filter("mc_the_title", |title: String, id: Arc<i64>| async move { title }, 10);
let title = hooks.mc_apply_filter("mc_the_title", title, post_id).await;
```

Rules:

- Argument order is WordPress's: name, callback, priority; name, value, args. WordPress's `accepted_args` is not needed: the payload type decides what a callback receives.
- A lower priority runs first; equal priorities run in registration order (as `WP_Hook`). The default priority is 10 (`DEFAULT_PRIORITY`).
- A callback registered with other types than the hook is fired with is **skipped with a warning**; a payload mismatch never panics a request.
- Callbacks never run under the registry's lock, so a callback may register or run hooks itself.
- Removal is by `CallbackId` (a closure has no name, so WordPress's `remove_action('wp_head', 'rel_canonical')` has no equivalent), or by owner.
- Owners (`Owner`): `Core`, `Theme(slug)`, `Frontend`, `Plugin(slug)`, `PluginLoad { slug, load }`. `Hooks::remove_owner(&Owner)` and `Hooks::remove_plugin(slug)` remove everything an owner added.
- An action takes one payload type; a filter takes a value and one `args` type, both chosen by the code that fires the hook. A filter with no extra argument is fired with `()`.

Source: `crates/mission-control-core/src/hooks/mc.rs`, `hooks/mod.rs`; `docs/mc-t17h-hooks.md` (The API).

### The typed registry (second registry)

An older typed registry coexists: `Hooks::add_action`, `do_action`, `add_filter`, `apply_filters`, `add_json_action`, `add_json_filter`, with typed keys `Action<A>` and `Filter<V>` and `Payload` types that are `Serialize + Deserialize` so the WASM bridge can pass them across the sandbox. The only typed hooks the code fires are below; **WASM plugins can subscribe only to the typed registry** (see [Plugins](11-plugins.md)).

| Typed name | Kind | Fired by | Notes |
| --- | --- | --- | --- |
| `the_content` | filter (`THE_CONTENT`) | `mc_the_content`, the REST posts and media controllers | `wpautop` and `shortcode_unautop` at 10, shortcodes at 11. A WordPress name kept (see [Naming](12-naming.md)). |
| `publish_future_post` | action (`PUBLISH_FUTURE_POST`, `i64` post id) | the scheduler | A WordPress name kept. |
| `mc_scheduled_auto_draft_delete` | action (`DELETE_AUTO_DRAFTS`) | the scheduler, daily | Renamed from `wp_scheduled_auto_draft_delete`. |

Source: `hooks/mod.rs`, `content/future.rs`, `content/auto_drafts.rs`, `scheduler.rs`, `front/helpers.rs`.

## The `mc_*` hook names

Constants live in `mission_control_core::hooks::names`. **Use the constant, not the string**: a typo is then a compile error. "Fired by" is what runs `mc_do_action` or `mc_apply_filter` at `acfb496`.

| Hook (constant) | Kind | Fired by | Payload (action) or value and args (filter) | WordPress name |
| --- | --- | --- | --- | --- |
| `mc_head` (`MC_HEAD`) | action | every front-end page, in `mc_head()` | `HeadArgs` | `wp_head` |
| `mc_footer` (`MC_FOOTER`) | action | every front-end page | `HeadArgs` | `wp_footer` |
| `mc_body_open` (`MC_BODY_OPEN`) | action | every front-end page | `HeadArgs` | `wp_body_open` |
| `mc_body_class` | filter | every front-end page | `Vec<String>`, `PageInfo` | `body_class` |
| `mc_post_class` | filter | each post in the context | `Vec<String>`, `i64` (post id) | `post_class` |
| `mc_pre_document_title` | filter | every front-end page | `String` (empty), `PageInfo` | `pre_get_document_title` |
| `mc_document_title_separator` | filter | every front-end page | `String`, `PageInfo` | `document_title_separator` |
| `mc_document_title_parts` | filter | every front-end page | `TitleParts`, `PageInfo` | `document_title_parts` |
| `mc_document_title` | filter | every front-end page | `String`, `PageInfo` | `document_title` |
| `mc_get_title_rss` | filter | feed channel title (main and comments feeds) | `String`, `PageInfo` | `get_wp_title_rss` |
| `mc_title_rss` | filter | main feed channel title | `String`, `PageInfo` | `wp_title_rss` |
| `mc_the_title` | filter | each post in the context | `String`, `i64` | `the_title` |
| `mc_the_content` | filter | each post in the context (after the typed `the_content`) | `String`, `i64` | `the_content` |
| `mc_the_excerpt` | filter | each post in the context | `String`, `i64` | `the_excerpt` |
| `mc_robots` | filter | the robots tag, inside `mc_head` at priority 1 | `Vec<String>` of directives, `PageInfo` | `wp_robots` |
| `mc_template_redirect` | action | `Frontend::respond`, before the template is chosen and before the built-in redirects | `TemplateRedirect` | `template_redirect` |
| `mc_admin_init` | action | each request under `/mc-admin` (a request fairing) | `AdminInit { path }` | `admin_init` |
| `mc_admin_menu` | action | `collect_admin_menu` (see below) | `AdminMenu` | `admin_menu` |
| `mc_add_meta_boxes` | action | `collect_meta_boxes` (see below) | `MetaBoxes` | `add_meta_boxes` |
| `mc_save_post` | action | after a REST post create or update, and after a save from the admin's post screens | `SavePost { post_id, post_type, update }` | `save_post` |
| `mc_rest_api_init` | action | once, before the first `/mc-json` request is answered | `RestApiInit { routes }` | `rest_api_init` |
| `mc_user_register` | action | once after a user is created on the admin's Users screen | `UserRegister { user_id }` | `user_register` |
| `mc_profile_update` | action | once after a profile is saved (profile page in either admin theme, or the Users screen's Edit User form) | `ProfileUpdate { user_id }` | `profile_update` |

That is 23 hook names. Source: `hooks/names.rs`, `front/helpers.rs`, `front/render.rs`, `crates/mission-control/src/hooks.rs`, `rest/posts/write.rs`, `types/resource.rs`, `admin/users.rs`, `admin/profile.rs`.

### Notes per hook

- **`mc_head` priorities.** Robots at 1, the theme's styles, fonts and built-file tags at 8, anything else at the callback's priority (10 by default). The SEO JSON-LD is registered at 10, owned by `Owner::Frontend`.
- **`mc_robots`** is a `Vec<String>` of directives (`noindex`, `max-image-preview:large`), not PHP's keyed array. A callback pushes or removes strings.
- **`mc_template_redirect`** receives a `TemplateRedirect`. A callback calls `redirect(location, status)` and returns (WordPress's `wp_redirect(); exit;`). The first redirect wins; later callbacks should check `redirected()`. Statuses: 301, 302, 307 or 308; any other becomes 302. A location must be an `http(s)` address or a path from the site's root; anything else (a `javascript:` address, a space or control character) is refused and logged. Because the action runs before the built-in canonical redirects, a callback at priority 1 (such as an SEO redirect) wins over them.
- **`mc_save_post`** fires from the REST controller (`update: false` on create, `true` on update) and from the admin post screens. The admin's first save of a New screen goes through `create_post`, which calls `update_post`, so it fires with `update: true`. Code that calls `Post::create` or `Post::save` directly (an import, the quick draft, bulk actions, the media upload) does **not** fire it; WordPress fires `save_post` from `wp_insert_post`.
- **`mc_admin_init`** fires on any path under `/mc-admin`.
- **`mc_rest_api_init`** receives the route registry (`Arc<RestRoutes>`) so a callback can register routes.
- **`mc_user_register`, `mc_profile_update`** fire from the admin only: there is no REST route that creates or updates a user, so no REST path fires them. Both are on the plugin deny list (below), so a plugin cannot subscribe.
- **`mc_admin_menu` and `mc_add_meta_boxes` are collectors that the running app never calls.** `collect_admin_menu` and `collect_meta_boxes` exist in `hooks/admin.rs` and are exported, and tests call them, but no code in `mission-control-core`, `mission-control` or `mission-control-app` calls them. So these two hooks do not fire in a running site, and nothing renders what a callback would add. `docs/mc-t17h-hooks.md` says "collect data but nothing renders it"; the code goes further (nothing collects). The SEO editor fields are built into the post screens instead (see [Admin screens](07-admin-screens.md)).
- **Post list columns** (`mc_manage_posts_columns`) are not built: Ignite 0.7.1 has no extra-column API.

### Payloads

| Type | Fields |
| --- | --- |
| `HeadArgs` | `out: Output` (call `out.print(html)`; escape what you print), `page: Arc<PageInfo>` |
| `PageInfo` | `path`, `query`, `home`, `site_name`, `description`, `language`, `public`, `is` (conditional tags), `post_id`, `post_type`, `post_title`; internal: `schema` (the JSON-LD subject, for the SEO callback), `theme_head` |
| `TitleParts` | `title`, `page`, `tagline`, `site` (empty parts are left out) |
| `TemplateRedirect` | `page: Arc<PageInfo>`, `redirect(location, status)`, `redirected()` |
| `AdminInit` | `path` |
| `AdminMenu` | `add_menu_page(page_title, menu_title, capability, menu_slug)`, `add_submenu_page(parent_slug, page_title, menu_title, capability, menu_slug)` (WordPress's argument order, without callback, icon or position) |
| `MetaBoxes` | `post_type`, `post_id` (`None` on New), `add_meta_box(id, title, fields, context, priority)`; fields are `MetaField { key, label, kind, help }` stored as post meta |
| `SavePost` | `post_id`, `post_type`, `update` |
| `UserRegister`, `ProfileUpdate` | `user_id` |
| `RestApiInit` | `routes` |

Source: `front/helpers.rs`, `hooks/payloads.rs`, `hooks/admin.rs`.

## Title filters

The `<title>` and the feed titles share one chain:

1. `mc_pre_document_title`: a non-empty value is the whole title.
2. `mc_document_title_separator`: default an en dash.
3. `mc_document_title_parts`: `TitleParts`.
4. The parts are joined with ` {separator} `.
5. `mc_document_title`.
6. A feed then applies `mc_get_title_rss` to that title; the main feed also applies `mc_title_rss`; the comments feeds stop after `mc_get_title_rss`. `mc_title_rss` adds no separator (WordPress adds none either). The second argument is `PageInfo` (WordPress passes an unused deprecated argument).
7. Gap: feed parts carry no `page` and no `tagline` part, so a paged feed has no `Page N` and the front page's feed has no tagline (WordPress's `wp_get_document_title()` would add them).

Source: `front/helpers.rs`; `docs/mc-t23-feed-titles.md`, `docs/mc-t25-feed-filters.md`.

## SEO hooks

The rule: SEOPress's `seopress_X` becomes `mc_seo_X`, fired by the SEO code with `mc_apply_filter` or `mc_do_action`. `docs/mc-t17h-hooks.md` (Mapping B) reserves 427 names; it counts 163 as "covered", and says "covered" means the name is reserved and the place it feeds exists, **not** that it is fired.

What is implemented at `acfb496`:

| Implemented | How |
| --- | --- |
| JSON-LD in the head | `seo::front::register_head` adds an `mc_head` callback at priority 10 (owner `Frontend`) that prints the page's schema script tags. |
| Robots meta | The front end's `mc_head` callback at priority 1 prints the robots tag after `mc_robots`. |
| Title chain | `mc_pre_document_title`, `mc_document_title_*`, `mc_document_title`, `mc_get_title_rss`, `mc_title_rss`. |

**No `mc_seo_*` hook is fired.** A search of `mission-control-core`, `mission-control` and `mission-control-app` finds no `mc_do_action` or `mc_apply_filter` call with an `mc_seo_` name (the `mc_seo_*` strings in the code are option and meta keys, listed in the [names index](14-glossary-and-names-index.md)). The 264 names marked "not covered" (admin chrome, sitemaps, content analysis, analytics and consent, third-party) are also not fired.

Source: `seo/front.rs`, `front/render.rs`; `docs/mc-t17h-hooks.md` (Mapping B), `docs/mc-t17a-seo.md`.

## The WordPress hooks SEOPress attaches to (Mapping A)

From `docs/mc-t17h-hooks.md`, checked against `hooks/names.rs`:

| WordPress name | `mc_` name | Status at `acfb496` |
| --- | --- | --- |
| `wp_head` | `mc_head` | built |
| `rest_api_init` | `mc_rest_api_init` | built |
| `admin_init` | `mc_admin_init` | built |
| `template_redirect` | `mc_template_redirect` | built |
| `pre_get_document_title` | `mc_pre_document_title` | built |
| `wp_body_open` | `mc_body_open` | built |
| `save_post` | `mc_save_post` | built (REST and admin post screens only) |
| `the_content` | `mc_the_content` | built |
| `wp_footer` | `mc_footer` | built |
| `admin_menu` | `mc_admin_menu` | name and collector exist; **never fired by the app** |
| `add_meta_boxes` | `mc_add_meta_boxes` | name and collector exist; **never fired by the app** |
| `wp_robots` | `mc_robots` | built |
| `init`, `wp`, `plugins_loaded`, `after_setup_theme` | `mc_init`, `mc_wp...` | later (no such names exist) |
| `admin_notices`, `wp_enqueue_scripts`, `admin_enqueue_scripts`, `wp_resource_hints` | `mc_enqueue_scripts...` | later (needs an asset enqueue and notice API) |
| `pre_get_posts`, `the_post`, `term_link`, `terms_clauses`, `post_link_category`, `wp_insert_post_data`, `update_post_metadata`, and other query, post-write, term, option and render filters | `mc_pre_get_posts, mc_transition_post_status...` | later |
| `rest_request_before_callbacks`, `rest_request_after_callbacks`, `rest_pre_serve_request` | `mc_rest_pre_dispatch...` | later |
| `wpml_*`, WooCommerce, Polylang, TablePress names | none | no |
| `wp_sitemaps_enabled`, `robots_txt`, `show_admin_bar`, `user_has_cap` and others | none | no (belongs to other features, or on the deny list) |

The doc's table lists 21 implemented names; the code has 23, because `mc_user_register` and `mc_profile_update` came later (MC-T31) and the doc was not updated. This is a gap between the doc and the code (see [Known gaps](13-known-gaps.md)).

## Denied plugin events and the alias table

A plugin may subscribe to any hook name **except** those on `DENIED_HOOKS` (100 names, Ruling R102) and names starting with one of `DENIED_HOOK_PREFIXES` (`auth_`, `secure_auth_`, `secure_logged_in_`, `session_token_manager`). Subscribing to one fails. The list covers hooks that decide who may do what, carry credentials, or switch a security check off:

| Group | Examples |
| --- | --- |
| Capabilities and roles | `user_has_cap`, `map_meta_cap`, `role_has_cap`, `editable_roles`, `set_user_role`, `grant_super_admin` |
| Who the current user is | `determine_current_user`, `set_current_user`, `authenticate`, `mc_authenticate`, `mc_authenticate_user`, `mc_login`, `mc_login_failed`, `rest_authentication_errors` |
| Passwords | `check_password`, `mc_set_password`, `password_reset`, `retrieve_password*`, `lostpassword_*`, `mc_hash_password_algorithm`, `mc_hash_password_options`, `random_password` |
| Application passwords | `application_password_*`, `mc_authenticate_application_password*`, `mc_is_application_passwords_*`, `mc_create_application_password`, `mc_update_application_password` |
| Mail | `mc_mail`, `pre_mc_mail`, `phpmailer_init`, `mc_new_user_notification_email*`, `password_change_email`, `email_change_email` |
| Users as written | `mc_user_register`, `mc_profile_update`, `mc_pre_insert_user_data`, `insert_user_meta` |
| Security switches | `mc_kses_allowed_html`, `pre_kses`, `kses_allowed_protocols`, `safe_style_css`, `upload_mimes`, `mc_check_filetype_and_ext`, `allowed_redirect_hosts`, `login_redirect` |
| Cookies, sessions, nonces | `send_auth_cookies`, `set_auth_cookie`, `set_logged_in_cookie`, `clear_auth_cookie`, `logged_in`, `nonce_life`, `salt` |
| Plain-text passwords and keys in emails | `check_passwords`, `new_user_email_content`, `new_admin_email_content`, `user_request_action_email_content`, `mc_privacy_personal_data_email_content` |
| Options | `pre_option_*`, `option_*`, `default_option_*`, `pre_update_option_*`, `update_option_*` for `default_role`, `users_can_register`, `siteurl`, `home`, `admin_email` |

Most of these are **not fired by Mission Control yet**; they are listed before core fires them. When core adds a hook of that kind it must be added to `DENIED_HOOKS` **under the name core fires** (the `mc_` name).

`HOOK_ALIASES` (`plugins/host.rs`) is the one place a WordPress event name remains in code: a plugin written for WordPress may subscribe with the WordPress name; the host maps it to the `mc_` name (`resolve_hook_alias`) **before** it checks the deny list, so an alias of a denied hook is denied too. A name not in the table is taken as written: the table is the only list of accepted WordPress names.

| WordPress name | `mc_` name | Denied? |
| --- | --- | --- |
| `wp_authenticate` | `mc_authenticate` | yes |
| `wp_authenticate_user` | `mc_authenticate_user` | yes |
| `wp_login` | `mc_login` | yes |
| `wp_login_failed` | `mc_login_failed` | yes |
| `wp_set_password` | `mc_set_password` | yes |
| `wp_hash_password_algorithm` | `mc_hash_password_algorithm` | yes |
| `wp_hash_password_options` | `mc_hash_password_options` | yes |
| `wp_authenticate_application_password` | `mc_authenticate_application_password` | yes |
| `wp_authenticate_application_password_errors` | `mc_authenticate_application_password_errors` | yes |
| `wp_is_application_passwords_available` | `mc_is_application_passwords_available` | yes |
| `wp_is_application_passwords_available_for_user` | `mc_is_application_passwords_available_for_user` | yes |
| `wp_is_application_passwords_supported` | `mc_is_application_passwords_supported` | yes |
| `wp_create_application_password` | `mc_create_application_password` | yes |
| `wp_update_application_password` | `mc_update_application_password` | yes |
| `wp_mail` | `mc_mail` | yes |
| `pre_wp_mail` | `pre_mc_mail` | yes |
| `wp_new_user_notification_email` | `mc_new_user_notification_email` | yes |
| `wp_new_user_notification_email_admin` | `mc_new_user_notification_email_admin` | yes |
| `user_register` | `mc_user_register` | yes |
| `profile_update` | `mc_profile_update` | yes |
| `wp_pre_insert_user_data` | `mc_pre_insert_user_data` | yes |
| `wp_kses_allowed_html` | `mc_kses_allowed_html` | yes |
| `wp_check_filetype_and_ext` | `mc_check_filetype_and_ext` | yes |
| `wp_privacy_personal_data_email_content` | `mc_privacy_personal_data_email_content` | yes |
| `wp_head` | `mc_head` | no |
| `wp_footer` | `mc_footer` | no |
| `wp_body_open` | `mc_body_open` | no |
| `get_wp_title_rss` | `mc_get_title_rss` | no |
| `wp_title_rss` | `mc_title_rss` | no |
| `wp_robots` | `mc_robots` | no |

That is 30 aliases. Other WordPress names (`save_post`, `the_title`, `body_class`, ...) have no alias row: a plugin that subscribes to `save_post` subscribes to a name nothing fires.

**Limit that matters:** the plugin bridge (`add-action`, `add-filter`) registers on the typed JSON registry. `mc_do_action` and `mc_apply_filter` never call that registry. So a WASM plugin cannot receive `mc_head`, `mc_save_post` or any other `mc_*` hook at `acfb496`, even through an alias; it can receive only the typed hooks in the table above. `docs/mc-t17h-hooks.md` (gap 10) says "WASM plugins cannot yet subscribe to `mc_*` names"; confirmed by reading `hooks/mc.rs`, which has no JSON path.

Source: `plugins/host.rs` (`DENIED_HOOKS`, `DENIED_HOOK_PREFIXES`, `HOOK_ALIASES`, `resolve_hook_alias`, `is_denied_hook`), `hooks/mc.rs`; `docs/mc-t27-merge.md`, `docs/mc-t28-names.md`, `docs/mc-t21-rename.md`.
