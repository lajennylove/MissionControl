# 12. Naming

Two rules decide every name. Developer-facing names (functions, hooks, storage keys of our own) use our prefix and follow Laravel and Filament conventions where those apply. User-facing behaviour and content that crosses between sites keeps WordPress's names, so imported content and WordPress knowledge keep working.

## Rule 1: the `mc_` prefix is ours

Our names are WordPress's name with the `mc_` prefix: `wp_head` is `mc_head`, as `wp_` is the prefix WordPress gives its own functions and `mc_` is ours. A plugin's or feature's own names keep their name under the prefix: SEOPress's `seopress_titles_title` becomes `mc_seo_titles_title` (reserved; not fired, see [Hooks](04-hooks.md)). The names of hooks are constants in `hooks::names`; use the constant.

What carries `mc_`:

| Kind | Examples | File |
| --- | --- | --- |
| Hook and filter names, and the helper of the same name | `mc_head`, `mc_save_post`, `mc_the_title` | [Hooks](04-hooks.md), [Template tags](03-template-tags.md) |
| Registry methods | `mc_add_action`, `mc_apply_filter` | [Hooks](04-hooks.md) |
| Storage keys of our own | options `mc_page_for_privacy_policy`, `mc_seo_local`; meta `mc_seo_schemas`, `mc_avatar`; widget area `mc_inactive_widgets` | [names index](14-glossary-and-names-index.md) |
| Block-theme post types and taxonomies | `mc_template`, `mc_template_part`, `mc_global_styles`, `mc_navigation`, `mc_block`, `mc_font_family`, `mc_font_face`; `mc_theme`, `mc_template_part_area`, `mc_pattern_category` | [CPT and fields](08-types-and-fields.md) |
| Cron-style events | `mc_scheduled_auto_draft_delete` | [Hooks](04-hooks.md) |
| Form fields and cookies | `mc_nonce` (the installer token), `mc_avatar_shown`, `mc_upload_error` | [Getting started](01-getting-started.md) |
| Environment variables | `MC_ENV`, `MC_DEBUG`, `MC_UPLOAD_MAX_BYTES`, `MC_THEMES_DIR`, `MC_UPLOADS_DIR`, `MC_PLUGINS_DIR`, `MC_TRUSTED_PROXIES`, `MC_RESTART` (upper case) | [Getting started](01-getting-started.md) |
| URL spaces | `/mc-admin`, `/mc-json`, `/mc-content/uploads/`, `/mc-includes/`; the REST namespace `mc/v2` | [REST API](06-rest-api.md) |
| Response headers | `X-MC-Total`, `X-MC-TotalPages` (WordPress's `X-WP-Total`, `X-WP-TotalPages`) | [REST API](06-rest-api.md) |

Some of our own names do not use the short prefix: the plugin notices option `mission_control_plugin_notices`, the WIT package `mission-control:plugin`, and the reserved plugin slug prefix `mc-`. They are spelled out in full in those places.

Laravel and Filament conventions that apply to developer names: the `.env` file and `ignite` console (Laravel's `artisan`), `Restart=always` supervision, the hook payload as a typed event (Laravel's dispatcher), render hooks (Filament's `registerRenderHook`), the `/up` health-check path, `TrustProxies` for `MC_TRUSTED_PROXIES`, Spatie-shaped role tables, one resource per screen. Project rule (the RocketBoost working rules): where Laravel or Filament cannot be replicated, ask the owner before deciding; where the owner decided, the decision stands (see below).

## Rule 2: WordPress names kept only for compatibility

A WordPress name stays where changing it would break content, data or the knowledge the screens teach:

| Kept | Why |
| --- | --- |
| The shortcode `[caption]` | Content syntax. The editor writes it and imported WordPress posts contain it. Renamed to `mc_caption` for a time, then returned to `caption` (MC-T28, owner decision). `[wp_caption]` and `[mc_caption]` are not recognised. |
| The typed hooks `the_content`, `publish_future_post` | The typed registry still uses WordPress names; only the `mc_*` string registry and the scheduler's cron name were renamed. Not verified: whether the owner wants these renamed (no decision recorded in `docs/`). |
| WordPress's option names (`blogname`, `blogdescription`, `siteurl`, `home`, `admin_email`, `permalink_structure`, `category_base`, `tag_base`, `posts_per_page`, `active_plugins`, `stylesheet`, `blog_public`, `default_category`, ...) and REST setting names | Stored data and the settings screens follow WordPress; the REST `settings` route maps `title` to `blogname`, as WordPress. |
| Meta keys such as `_wp_page_template` | A page's chosen template. |
| REST error codes (`rest_no_route`, `rest_forbidden`, `rest_post_invalid_id`, ...), the `context` values, `_fields`, `_embed`, `_links` | Clients written for WordPress's REST API keep working. |
| Capability names and the five role names | WordPress's `populate_roles`. |
| CSS classes and variables in the 2026 theme (`wp-caption`, `wp-embed-responsive`, `--wp--preset--*`, `has-*`, `screen-reader-text`) | Content brought from WordPress keeps its look. |
| `customize_theme` (the Live Preview query argument), the `Template Name:` header, `theme.json` | WordPress's names for the same feature. |
| `array_version` (the widgets storage version key), `update_themes` (the option the Themes label reads) | Storage compatibility. |
| The BLAKE2b key `wp_fast_hash_6.8+` | A hash WordPress 6.8 made must verify here. |
| WordPress names as plugin aliases | Only the 30 rows of `HOOK_ALIASES`; see [Hooks](04-hooks.md). The table is the only place a WordPress event name remains in code. |

## Rename history (from `wp_*` to `mc_*`)

MC-T21b renamed these (code hits of `wp_` outside the alias table and its test went from 86 lines to 1, the hash key):

| From | To |
| --- | --- |
| `wp_inactive_widgets` | `mc_inactive_widgets` |
| `wp_page_for_privacy_policy` | `mc_page_for_privacy_policy` |
| `wp_template`, `wp_template_part`, `wp_global_styles`, `wp_navigation`, `wp_block`, `wp_font_family`, `wp_font_face` | the same with `mc_` |
| `wp_theme`, `wp_template_part_area`, `wp_pattern_category` | the same with `mc_` |
| `wp_scheduled_auto_draft_delete` | `mc_scheduled_auto_draft_delete` (an old database keeps the old event; the app registers the new one at start) |
| The plugin host's `wp_*` event names | `mc_*`, with the alias table |
| Internal helpers copied from WordPress (`wp_box`, `wp_caption`, `wp_space_at`, ...) | `mc_*` |

MC-T28 then applied the owner's decisions: shortcode `mc_caption` to `caption` (and the `wp_caption` alias and the `SHORTCODE_ALIASES` constant removed); hooks `user_register` to `mc_user_register` and `profile_update` to `mc_profile_update` (with two new alias rows that keep the WordPress names denied); the REST root stays `/mc-json`. MC-T31 then made core fire the two user hooks.

Source: `crates/mission-control-core/src/hooks/names.rs` (naming rule), `plugins/host.rs`, `types/definition.rs`; `docs/mc-t21-rename.md`, `docs/mc-t28-names.md`, `docs/mc-t31-merge.md`.
