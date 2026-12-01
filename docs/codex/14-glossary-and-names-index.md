# 14. Glossary and names index

## Glossary

| Term | Meaning |
| --- | --- |
| Action | A hook that runs callbacks at a point (`mc_do_action`); callbacks return nothing. WordPress's action. |
| Alias | A WordPress event name a plugin may use, mapped to an `mc_` name by `HOOK_ALIASES` before the deny check. |
| Application password | A 24-character password a user creates for REST clients, sent by HTTP Basic. |
| Collector | A payload (`AdminMenu`, `MetaBoxes`) that callbacks add entries to, read by `collect_admin_menu` and `collect_meta_boxes`. |
| Contract (theme) | A layout prints `head` and `footer` (and `body_open`), the results of `mc_head()`, `mc_footer()`, `mc_body_open()`. |
| Core namespace | `mc/v2`, under `/mc-json`. WordPress's `wp/v2`. |
| Deny list | `DENIED_HOOKS` and `DENIED_HOOK_PREFIXES`: hooks no plugin may subscribe to. |
| Filter | A hook that passes a value through callbacks (`mc_apply_filter`). WordPress's filter. |
| Field group | A set of custom fields shown on screens that match its location rules (ACF). |
| Ignite | The admin panel library (Filament-shaped), mounted at `/mc-admin`. |
| Orbit | The ORM library. |
| Owner | Who registered a callback (`Core`, `Theme`, `Frontend`, `Plugin`, `PluginLoad`), so it can be removed together. |
| Page template | A theme file with a `Template Name:` header, chosen on the page form. |
| Payload | The typed value an action is fired with (`HeadArgs`, `SavePost`, ...). |
| Propel | The template engine (`.propel` files); no function calls, comparisons or recursion. |
| REST base | The route segment of a type or taxonomy (`posts`, `pages`, `categories`, `tags`, or its own). |
| Setup mode | The state of a site with no `.env`: only the installer is served. |
| Typed registry | The older hook registry (`Action<A>`, `Filter<V>`, JSON bridge) that WASM plugins reach. |
| WIT | The interface definition of the plugin API, `wit/mission-control.wit`. |

## Other names that are not `mc_*`

| Name | What | File |
| --- | --- | --- |
| `HOOK_ALIASES` | The 30-row table of accepted WordPress event names | [Hooks](04-hooks.md) |
| `DENIED_HOOKS`, `DENIED_HOOK_PREFIXES` | The plugin deny list (100 names, 4 prefixes) | [Hooks](04-hooks.md) |
| `MC_ENV`, `MC_DEBUG`, `MC_UPLOAD_MAX_BYTES`, `MC_THEMES_DIR`, `MC_UPLOADS_DIR`, `MC_PLUGINS_DIR`, `MC_TRUSTED_PROXIES`, `MC_RESTART` | Environment variables (upper case; not counted as `mc_*` names) | [Getting started](01-getting-started.md) |
| `the_content`, `publish_future_post` | Typed hooks that keep WordPress names | [Hooks](04-hooks.md) |
| `caption` | The one registered shortcode (WordPress's name) | [Shortcodes](05-shortcodes.md) |
| `mission_control_plugin_notices` | Option holding plugin failure notices | [Plugins](11-plugins.md) |

## Names index (`mc_*`)

Every lower-case `mc_*` name documented in this Codex, alphabetical, with the file that documents it and the WordPress name it follows. `pre_mc_mail` is included because it carries the prefix inside the name.

| Name | Kind | File | WordPress name |
| --- | --- | --- | --- |
| `mc_add_action` | registry method | [04-hooks.md](04-hooks.md) | `add_action` |
| `mc_add_action_as` | registry method (with an owner) | [04-hooks.md](04-hooks.md) | `add_action` |
| `mc_add_filter` | registry method | [04-hooks.md](04-hooks.md) | `add_filter` |
| `mc_add_filter_as` | registry method (with an owner) | [04-hooks.md](04-hooks.md) | `add_filter` |
| `mc_add_meta_boxes` | hook: action (never fired by the app) | [04-hooks.md](04-hooks.md) | `add_meta_boxes` |
| `mc_admin_init` | hook: action | [04-hooks.md](04-hooks.md) | `admin_init` |
| `mc_admin_menu` | hook: action (never fired by the app) | [04-hooks.md](04-hooks.md) | `admin_menu` |
| `mc_apply_filter` | registry method | [04-hooks.md](04-hooks.md) | `apply_filters` |
| `mc_authenticate` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_authenticate` |
| `mc_authenticate_application_password` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_authenticate_application_password` |
| `mc_authenticate_application_password_errors` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_authenticate_application_password_errors` |
| `mc_authenticate_user` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_authenticate_user` |
| `mc_avatar` | user meta (avatar attachment id) | [10-users-and-roles.md](10-users-and-roles.md) | none |
| `mc_avatar_shown` | profile form marker | [10-users-and-roles.md](10-users-and-roles.md) | none |
| `mc_block` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_block` |
| `mc_body_class` | filter and helper | [03-template-tags.md](03-template-tags.md) | `body_class` |
| `mc_body_open` | action and helper | [03-template-tags.md](03-template-tags.md) | `wp_body_open` |
| `mc_check_filetype_and_ext` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_check_filetype_and_ext` |
| `mc_create_application_password` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_create_application_password` |
| `mc_did_action` | registry method | [04-hooks.md](04-hooks.md) | `did_action` |
| `mc_do_action` | registry method | [04-hooks.md](04-hooks.md) | `do_action` |
| `mc_document_title` | filter and helper | [03-template-tags.md](03-template-tags.md) | `document_title` |
| `mc_document_title_parts` | hook: filter | [04-hooks.md](04-hooks.md) | `document_title_parts` |
| `mc_document_title_separator` | hook: filter | [04-hooks.md](04-hooks.md) | `document_title_separator` |
| `mc_font_face` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_font_face` |
| `mc_font_family` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_font_family` |
| `mc_footer` | action and helper | [03-template-tags.md](03-template-tags.md) | `wp_footer` |
| `mc_get_title_rss` | filter and helper | [03-template-tags.md](03-template-tags.md) | `get_wp_title_rss` |
| `mc_global_styles` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_global_styles` |
| `mc_has_action` | registry method | [04-hooks.md](04-hooks.md) | `has_action` |
| `mc_has_filter` | registry method | [04-hooks.md](04-hooks.md) | `has_filter` |
| `mc_hash_password_algorithm` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_hash_password_algorithm` |
| `mc_hash_password_options` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_hash_password_options` |
| `mc_head` | action and helper | [03-template-tags.md](03-template-tags.md) | `wp_head` |
| `mc_inactive_widgets` | widget area (storage) | [07-admin-screens.md](07-admin-screens.md) | `wp_inactive_widgets` |
| `mc_is_application_passwords_available` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_is_application_passwords_available` |
| `mc_is_application_passwords_available_for_user` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_is_application_passwords_available_for_user` |
| `mc_is_application_passwords_supported` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_is_application_passwords_supported` |
| `mc_kses_allowed_html` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_kses_allowed_html` |
| `mc_login` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_login` |
| `mc_login_failed` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_login_failed` |
| `mc_mail` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_mail` |
| `mc_navigation` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_navigation` |
| `mc_new_user_notification_email` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_new_user_notification_email` |
| `mc_new_user_notification_email_admin` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_new_user_notification_email_admin` |
| `mc_nonce` | installer form field | [01-getting-started.md](01-getting-started.md) | `_wpnonce` |
| `mc_page_for_privacy_policy` | option | [12-naming.md](12-naming.md) | `wp_page_for_privacy_policy` |
| `mc_pattern_category` | reserved taxonomy | [08-types-and-fields.md](08-types-and-fields.md) | `wp_pattern_category` |
| `mc_post_class` | filter and helper | [03-template-tags.md](03-template-tags.md) | `post_class` |
| `mc_pre_document_title` | hook: filter | [04-hooks.md](04-hooks.md) | `pre_get_document_title` |
| `mc_pre_insert_user_data` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_pre_insert_user_data` |
| `mc_privacy_personal_data_email_content` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_privacy_personal_data_email_content` |
| `mc_profile_update` | hook: action (plugin-denied) | [04-hooks.md](04-hooks.md) | `profile_update` |
| `mc_remove_action` | registry method | [04-hooks.md](04-hooks.md) | `remove_action` |
| `mc_remove_filter` | registry method | [04-hooks.md](04-hooks.md) | `remove_filter` |
| `mc_rest_api_init` | hook: action | [04-hooks.md](04-hooks.md) | `rest_api_init` |
| `mc_robots` | hook: filter | [04-hooks.md](04-hooks.md) | `wp_robots` |
| `mc_save_post` | hook: action | [04-hooks.md](04-hooks.md) | `save_post` |
| `mc_scheduled_auto_draft_delete` | typed action (scheduler, daily) | [04-hooks.md](04-hooks.md) | `wp_scheduled_auto_draft_delete` |
| `mc_seo_breadcrumb_hidden` | post and term meta | [03-template-tags.md](03-template-tags.md) | none |
| `mc_seo_breadcrumb_title` | post and term meta | [03-template-tags.md](03-template-tags.md) | none |
| `mc_seo_breadcrumbs` | option (breadcrumb settings) | [03-template-tags.md](03-template-tags.md) | none |
| `mc_seo_local` | option (Local SEO) | [07-admin-screens.md](07-admin-screens.md) | none |
| `mc_seo_schema_rules` | option (automatic schemas) | [07-admin-screens.md](07-admin-screens.md) | none |
| `mc_seo_schemas` | post and term meta (JSON-LD editor) | [07-admin-screens.md](07-admin-screens.md) | none |
| `mc_set_password` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_set_password` |
| `mc_template` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_template` |
| `mc_template_part` | reserved post type | [08-types-and-fields.md](08-types-and-fields.md) | `wp_template_part` |
| `mc_template_part_area` | reserved taxonomy | [08-types-and-fields.md](08-types-and-fields.md) | `wp_template_part_area` |
| `mc_template_redirect` | hook: action | [04-hooks.md](04-hooks.md) | `template_redirect` |
| `mc_the_content` | filter and helper | [03-template-tags.md](03-template-tags.md) | `the_content` |
| `mc_the_excerpt` | filter and helper | [03-template-tags.md](03-template-tags.md) | `the_excerpt` |
| `mc_the_title` | filter and helper | [03-template-tags.md](03-template-tags.md) | `the_title` |
| `mc_theme` | reserved taxonomy | [08-types-and-fields.md](08-types-and-fields.md) | `wp_theme` |
| `mc_title_rss` | filter and helper | [03-template-tags.md](03-template-tags.md) | `wp_title_rss` |
| `mc_update_application_password` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `wp_update_application_password` |
| `mc_upload_error` | cookie (failed upload message) | [07-admin-screens.md](07-admin-screens.md) | none |
| `mc_user_register` | hook: action (plugin-denied) | [04-hooks.md](04-hooks.md) | `user_register` |
| `pre_mc_mail` | reserved plugin-denied hook (alias target, not fired) | [04-hooks.md](04-hooks.md) | `pre_wp_mail` |

Total: 79 names.

## `mc_*` names mentioned but not defined at `acfb496`

Not counted above: these are planned, reserved by a rule, retired, or do not exist.

| Name | Status | File | WordPress name |
| --- | --- | --- | --- |
| `mc_seo_*` (for example `mc_seo_titles_title`) | 427 names reserved by the rule `seopress_X` to `mc_seo_X`; none is fired | [04-hooks.md](04-hooks.md) | `seopress_*` |
| `mc_init`, `mc_wp...` | later; no such hook | [04-hooks.md](04-hooks.md) | `init`, `wp`, `plugins_loaded`, `after_setup_theme` |
| `mc_enqueue_scripts...` | later; needs an asset enqueue API | [04-hooks.md](04-hooks.md) | `wp_enqueue_scripts`, `admin_enqueue_scripts`, `admin_notices` |
| `mc_pre_get_posts`, `mc_transition_post_status...` | later; query and post-write filters | [04-hooks.md](04-hooks.md) | `pre_get_posts`, `transition_post_status` |
| `mc_rest_pre_dispatch...` | later; REST request filters | [04-hooks.md](04-hooks.md) | `rest_request_before_callbacks`, `rest_pre_serve_request` |
| `mc_robots_txt` | not added (branch only has the robots text served as saved) | [04-hooks.md](04-hooks.md) | `robots_txt` |
| `mc_manage_posts_columns` | not built (Ignite has no extra-column API) | [04-hooks.md](04-hooks.md) | `manage_posts_columns` |
| `mc_caption` | retired in MC-T28; the shortcode is `[caption]` | [05-shortcodes.md](05-shortcodes.md) | `caption` |
| `mc_breadcrumb()` | does not exist; the trail is the variable `breadcrumbs` | [03-template-tags.md](03-template-tags.md) | none |
