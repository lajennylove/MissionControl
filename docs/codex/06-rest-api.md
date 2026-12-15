# 6. REST API

Mission Control's REST API follows WordPress's REST API shape (controllers, parameters, `context`, `_fields`, `_embed`, error bodies). The address and namespace are Mission Control's own.

## The base

| | Value | WordPress |
| --- | --- | --- |
| Root | `/mc-json/` (`REST_PREFIX = "mc-json"`) | `/wp-json/` |
| Core namespace | `mc/v2` (`CORE_NAMESPACE`) | `wp/v2` |
| Core base | `/mc-json/mc/v2` | `/wp-json/wp/v2` |
| Plain form | `/?rest_route=/` and `/?rest_route=/mc/v2` only | `/?rest_route=/wp/v2/posts` |
| Plugin namespace | `/mc-json/<slug>/v1` (the manifest's `rest_namespace`) | `/wp-json/<ns>/v1` |

**There is no `/wp-json` and no `wp/v2` in this build.** `/wp-json/` and `/wp-json/wp/v2/posts` answer the theme's 404 page. The REST root stays `/mc-json` by decision of the owner (MC-T28). The `?rest_route=` form works only for the root and the namespace index; `GET /?rest_route=/mc/v2/posts` is a 404 (WordPress routes any path).

Plugin slugs may not collide with the core namespaces: reserved slugs are `mc`, `wp`, `oembed`, `batch`, `mission-control` and `sqlite`, and any slug starting with `mc-`, `wp-` or `sqlite-`.

Source: `crates/mission-control-core/src/rest/discovery.rs` (`REST_PREFIX`), `rest/mod.rs` (`CORE_NAMESPACE`), `crates/mission-control/src/rest/mod.rs`, `plugins/manifest.rs`; `docs/mc-t13-rest-sweep.md`, `docs/mc-t28-names.md`.

## Authentication

Only one method exists: **application passwords** over HTTP Basic.

| Rule | Detail |
| --- | --- |
| Where tried | Only on REST requests (`/mc-json`). |
| When available | Over HTTPS, or anywhere when `MC_ENV=local`. Otherwise the credentials are ignored and the request is anonymous. This is WordPress's `wp_is_application_passwords_supported`. |
| HTTPS detection | Rocket's TLS, or `X-Forwarded-Proto: https` from a peer listed in `MC_TRUSTED_PROXIES` (as Laravel's `TrustProxies`). A client cannot claim HTTPS by sending the header. |
| Header | `Authorization: Basic base64(login:password)`. No header, or not Basic, is anonymous. A header over 2048 bytes (`MAX_AUTHORIZATION_LENGTH`) is not tried. |
| Login | The email, or the username (a login with no `@` is matched as a username). |
| Password | 24 characters from `a-z A-Z 0-9`, shown once in groups of four. When presented, every character but ASCII letters and digits is dropped (spaces and dashes do not matter); case does. |
| Storage | Table `application_passwords`; only a keyed BLAKE2b hash (WordPress 6.8's `wp_fast_hash`) is stored. Last use and IP are recorded at most once a day. |
| Refused credentials | Credentials that are tried and fail end the request with 401 and one of `invalid_email`, `invalid_username`, `incorrect_password`, for every route, even one a visitor could call. |
| Visitor | Reads public content; a route that needs a user answers 401 `rest_not_logged_in` (so over plain HTTP with default `MC_ENV` a client gets that, with no hint that application passwords are off, as in WordPress). |

Create and revoke passwords on the profile page: `POST /mc-admin/profile/application-passwords`, `.../revoke`, `.../revoke-all`.

Differences from WordPress, on purpose: WordPress ignores Basic credentials until the site has ever had an application password; Mission Control always checks them. **Not built:** cookie and nonce authentication (the admin's logged-in cookie with `X-WP-Nonce`; Controller ruling R46) and the `authorize-application` screen, so discovery's `authentication` field is empty.

Source: `rest/auth.rs`, `users/app_password.rs`, `crates/mission-control/src/rest/auth.rs`, `crates/mission-control/src/admin/profile.rs`; `docs/mc-t04-fixes.md` (H15), `docs/mc-t13-rest-sweep.md`.

## Routes

`{rest_base}` is `posts` for `post`, `pages` for `page`, `media` for attachments, `categories` and `tags` for the default taxonomies, and the type's `rest_base` (default its slug) for a custom type or taxonomy with `show_in_rest` on. Discovery (`GET /mc-json/`, `/mc-json/mc/v2`) lists the routes registered at start; a type or taxonomy made in the admin after start is routable at once but is not listed until a restart.

| Method | Route | What |
| --- | --- | --- |
| GET | `/mc-json/` | The index (name, description, url, namespaces, routes). |
| GET | `/mc-json/{namespace}` | A namespace index, such as `/mc-json/mc/v2`. An unknown route: 404 `rest_no_route`. |
| POST, PUT, PATCH, DELETE | any other `/mc-json/...` path | 404 `rest_no_route`. |
| GET | `/mc-json/mc/v2/{rest_base}` | List posts of a type. |
| POST | `/mc-json/mc/v2/{rest_base}` | Create a post. |
| GET | `/mc-json/mc/v2/{rest_base}/{id}` | One post. |
| POST, PUT, PATCH | `/mc-json/mc/v2/{rest_base}/{id}` | Update a post. |
| DELETE | `/mc-json/mc/v2/{rest_base}/{id}` | Delete; `force=true` bypasses the trash. |
| GET | `/mc-json/mc/v2/{taxonomy base}` | List terms (`categories`, `tags`, custom). |
| POST | `/mc-json/mc/v2/{taxonomy base}` | Create a term. |
| GET | `/mc-json/mc/v2/{taxonomy base}/{id}` | One term. |
| POST, PUT, PATCH | `/mc-json/mc/v2/{taxonomy base}/{id}` | Update a term. |
| DELETE | `/mc-json/mc/v2/{taxonomy base}/{id}` | Delete a term; needs `force=true` (terms have no trash). |
| GET | `/mc-json/mc/v2/media` | List attachments. |
| POST | `/mc-json/mc/v2/media` | Upload a file. |
| GET | `/mc-json/mc/v2/media/{id}` | One attachment. |
| POST, PUT, PATCH | `/mc-json/mc/v2/media/{id}` | Update `title`, `caption`, `description`, `alt_text`, `post`. |
| DELETE | `/mc-json/mc/v2/media/{id}` | Needs `force=true`, else 501 `rest_trash_not_supported`. |
| GET | `/mc-json/mc/v2/users` | List users. **Read only.** |
| GET | `/mc-json/mc/v2/users/me` | The current user, or 401 `rest_not_logged_in`. |
| GET | `/mc-json/mc/v2/users/{id}` | One user. |
| GET | `/mc-json/mc/v2/types`, `/types/{name}` | Post types shown in the REST API. |
| GET | `/mc-json/mc/v2/taxonomies`, `/taxonomies/{name}` | Taxonomies shown in the REST API (filter `type`). |
| GET | `/mc-json/mc/v2/statuses`, `/statuses/{name}` | `publish`, `future`, `draft`, `pending`, `private`, `trash`. |
| GET | `/mc-json/mc/v2/settings` | The site settings. |
| POST, PUT, PATCH | `/mc-json/mc/v2/settings` | Write settings. |
| GET | `/mc-json/mc/v2/search` | Search posts, terms or post formats. |

The `no_route_*` catch-alls and the fixed bases (`users`, `media`, `types`, `search`, ...) rank before the posts and terms routes, which share the path shape `/mc-json/mc/v2/<base>/<id>`.

Source: `crates/mission-control/src/rest/{mod,posts,terms,media,users,meta_routes,search}.rs` (the Rocket route attributes), `crates/mission-control-core/src/rest/*.rs`; `docs/mc-t13-rest-sweep.md` (route list, checked against the code).

### Common parameters and headers

| Name | Meaning |
| --- | --- |
| `context` | `view` (default), `embed` or `edit`. `edit` needs the right capability. |
| `_fields` | Keep only the keys named. |
| `_embed` | Embed linked resources that are marked embeddable in `_links` (for example a post's `author` and `featured_media`; a term's `up`; a search result's `self`). |
| `page`, `per_page` | Paging. `per_page` 1 to 100 (default 10). A page past the end is an empty list (search: 400 `rest_search_invalid_page_number`). |
| `search`, `include`, `exclude`, `offset`, `order`, `orderby`, `slug` | As WordPress. |

Response headers on lists: `X-MC-Total`, `X-MC-TotalPages` (WordPress's `X-WP-Total` and `X-WP-TotalPages`) and `Link` (prev/next). A write that creates answers 201.

Errors have WordPress's body and codes: `{"code": "rest_no_route", "message": "...", "data": {"status": 404}}`. A server failure is 500 `internal_server_error` with the cause logged, never sent.

### Posts (`{rest_base}`)

List parameters: `context`, `page`, `per_page`, `search`, `author`, `author_exclude`, `exclude`, `include`, `menu_order` and `parent` and `parent_exclude` (types with parents), `offset`, `order` (default `desc`), `orderby` (default `date`; also `author`, `id`, `include`, `modified`, `parent`, `relevance`, `slug`, `include_slugs`, `title`, `menu_order`), `slug`, `status` (default `publish`; `publish`, `future`, `draft`, `pending`, `private`, `trash`, `any`), one parameter per taxonomy base and `{base}_exclude`, `sticky` (types with sticky), and for media `media_type` and `mime_type`. The date filters of WordPress (`after`, `before`, `modified_after`, ...) do not appear in `collection_args`, so the list does not take them.

Write fields (the schema's args): `date`, `date_gmt`, `slug`, `status` (`publish`, `future`, `draft`, `pending`, `private`), `password`, `parent`, `title`, `content`, `author`, `excerpt`, `featured_media`, `comment_status`, `ping_status`, `menu_order`, `format`, `meta`, `sticky`, `template`, plus the term ids per taxonomy base. Which of these a given type accepts depends on its `supports`: not verified per type (the schema function takes the post type, but the per-type rules were not read). A post's JSON has WordPress's keys (`id`, `date`, `guid`, `slug`, `status`, `type`, `link`, `title`, `content`, `excerpt`, `author`, `featured_media`, `meta`, `class_list`, `_links`, ...). `title`, `content` and `excerpt` may be sent as a string or `{"raw": ...}`. Content is passed through kses for a user without `unfiltered_html`. An update without `If-Unmodified-Since` is retried up to 5 times if another save lands between its read and write.

Create and update fire [`mc_save_post`](04-hooks.md). A password-protected post's body is shown only with the `password` parameter.

### Terms

List parameters: `context`, `page`, `per_page`, `search` (name and slug), `exclude`, `include`, `offset` (flat taxonomies), `order` (default `asc`), `orderby` (default `name`), `hide_empty`, `parent` (hierarchical), `post`, `slug`. Write fields: `name`, `description`, `slug`, `parent`, `meta`. Creating a term of a hierarchical taxonomy needs its `edit_terms`; a flat one needs `assign_terms` (so an author may add tags, not categories). Names pass through `sanitize_text_field`, descriptions through kses, for every user. Mission Control's codes where WordPress has none or answers 500: `empty_term_name`, `invalid_term_name`, `invalid_term_slug`, `duplicate_term_slug` (400) and `rest_content_too_large` (413).

### Media

`POST /media` takes the raw body with `Content-Disposition: attachment; filename=...` and a `Content-Type`, or a `multipart/form-data` body with a `file` part; a `Content-MD5` header is checked when sent. It needs `upload_files` (and `edit_post` on the `post` it is attached to). A refused file answers 400 (`rest_upload_sideload_error` for a raw body, `rest_upload_unknown_error` for multipart); a file over `MC_UPLOAD_MAX_BYTES` is 400 `rest_upload_file_too_big`. Allowed types are WordPress's allowlist (MC-T15). Left out: `/media/{id}/edit`, `post-process`, EXIF titles, and writing `slug`, `author`, `status`, `date`, `meta` on an attachment.

### Users (read only)

The users controller is **read-only** at `acfb496`: `POST /users`, and `POST` or `DELETE /users/{id}`, answer 404 `rest_no_route`. Users belong to Ignite's tables. List parameters: `page`, `per_page`, `search`, `include`, `exclude`, `offset`, `order` (default `asc`), `orderby` (default `name`; also `id`, `include`, `registered_date`, `slug`, `include_slugs`, `email`, `url`), `slug`, `roles`, `capabilities`, `who=authors`. The view context has `id`, `name`, `url`, `description`, `link`, `slug`, `avatar_urls`, `meta`, `_links`; the edit context (needs `list_users`, or the current user) adds `username`, `first_name`, `last_name`, `email`, `locale`, `nickname`, `registered_date`, `roles`, `capabilities`, `extra_capabilities`. A user who may not `list_users` sees only users with published posts of a REST type. `username` is the email; `slug` is the name through `make_slug`; `url` is empty. Because users are read-only, no REST path fires `mc_user_register` or `mc_profile_update`.

### Types, taxonomies, statuses, search, settings

- `types`, `taxonomies`, `statuses`: the edit context needs the type's `edit_posts`, the taxonomy's `assign_terms`, or the right to edit posts of some REST type; errors `rest_cannot_view`, `rest_cannot_read_type`, `rest_type_invalid`, `rest_cannot_read_status`.
- `search`: `type` (`post` default, `term`, `post-format`), `subtype` (`any` default), `search`, `include`, `exclude`, `page`, `per_page`, `context`. Posts are published, non-password-protected, by relevance. `type=post-format` finds nothing (no post formats).
- `settings`: needs `manage_options` (401 for a visitor, 403 for a user, `rest_forbidden`). Keys: `title` (`blogname`), `description` (`blogdescription`), `url` (`siteurl`), `email` (`admin_email`), `timezone` (`timezone_string`), `date_format`, `time_format`, `start_of_week`, `language` (`WPLANG`), `use_smilies`, `default_category`, `default_post_format`, `posts_per_page`, `show_on_front`, `page_on_front`, `page_for_posts`, `default_ping_status`, `default_comment_status`, `site_logo`, `site_icon`. Each value is checked against its schema and sanitized as `sanitize_option` does; `null` deletes the option. A value `sanitize_option` refuses keeps the stored value. Code that extends the site registers more settings with `Settings::register` then `register_routes`.

Source: `rest/posts/query.rs`, `rest/posts/write.rs`, `rest/terms.rs`, `rest/media.rs`, `rest/users.rs`, `rest/meta_routes.rs`, `rest/search.rs`, `rest/settings.rs`, `rest/shared.rs`.

## Plugin routes

A plugin registers routes on `RestRoutes` (`mc_rest_api_init` hands the registry to a callback): `RouteSpec::new(path, vec![Endpoint::new(["GET"], args)])`; discovery lists them. The manifest permission is `rest-routes` and the namespace is `/mc-json/<slug>/v1`. A WASM plugin has no host interface for routes at `acfb496` (see [Plugins](11-plugins.md)); Rust code in a site's own binary can.

Source: `rest/mod.rs`, `plugins/manifest.rs`.
