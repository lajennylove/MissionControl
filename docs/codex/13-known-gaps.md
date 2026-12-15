# 13. Known gaps

Every open gap written in the planning docs (`MissionControl/docs/`: the `mc-t*` reports, the other reports, the designs and `agent-ledger.md`), plus the gaps found by reading the code at `acfb496` for this Codex. Where a gap was written before later work, the status column says whether the code at `acfb496` shows it closed.

Status words: **open** (still true at `acfb496`, checked in the code or confirmed by a later doc), **open as written** (the doc says so; no later change is known; not re-checked), **branch** (fixed on a branch not merged into `acfb496`), **closed** (the code at `acfb496` shows it fixed; kept for the record).

Rule: where a gap is between a specification and the code, it is stated as such, as the organisation requires.

## A. Gaps between this Codex's specification and the code at `acfb496`

| Id | Gap | Status |
| --- | --- | --- |
| A1 | The specification lists SEO screens for redirects, 404 monitoring, sitemaps, robots and `.htaccess`. The SEO menu has three screens (Automatic schemas, Breadcrumbs, Local SEO). The rest are on `feat/mc-seo-redirects` (`a068d29`); MC-T33 (merge) is RUNNING in the ledger. | branch |
| A2 | The specification says feeds are RSS 2.0, Atom and RDF, with RSS 0.9x redirecting to `/feed/`. At `acfb496` only RSS 2.0 is served; Atom, RDF and RSS 0.9x answer 404; no feed `<link>` tags. All three plus the 301 are on the branch. | branch |
| A3 | The specification names a "breadcrumb helper". There is no `mc_breadcrumb()`: the trail is the variable `breadcrumbs` and the partial `partials/breadcrumbs` (Twenty Twenty-Six only). | open |
| A4 | The specification lists "SEO hooks that are implemented". No `mc_seo_*` hook is fired; the 427 names are only reserved by a naming rule. What exists: the SEO `mc_head` callback, `mc_robots`, the title chain. | open |
| A5 | The specification covers `mc_admin_menu` and `mc_add_meta_boxes`. Both names and collectors exist, but **no running code fires them** (only tests call `collect_admin_menu` and `collect_meta_boxes`), and nothing renders their result. | open |
| A6 | The specification covers plugins' events. A WASM plugin cannot receive any `mc_*` hook (even through an alias): the bridge reaches only the typed registry, which fires `the_content`, `publish_future_post` and `mc_scheduled_auto_draft_delete`. | open |
| A7 | `docs/mc-t17h-hooks.md` lists 21 hook names; `hooks/names.rs` has 23 (adds `mc_user_register`, `mc_profile_update`). The doc is stale. | open (doc) |
| A8 | The specification says the `.htaccess` default rule to `/index.php` is a known gap: Mission Control has no `index.php`, so the generated default block is WordPress's text and must be edited. On the branch only. | branch |
| A9 | The specification's Users section asks for REST users coverage. The users controller is read-only: no create, update or delete route. So `mc_user_register` and `mc_profile_update` fire from the admin only. | open |
| A10 | The specification describes ACF-style storage as "planned". Repeaters are JSON in one meta row today; MC-T09 (the ACF build) is PLANNED, with the migration decided (Q1) but not built. | open (planned) |
| A11 | The specification lists a "default theme" and Twenty Twenty-Six; the `default` theme has no `screenshot.png` and no breadcrumb partial. Twenty Twenty-Six has no `[sidebars]`. | open |

## B. Hooks and plugins

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| B1 | No literal `@mc_head` directive: Propel has no function calls, so helpers are prepared variables. A Propel change would be needed. | `mc-t17h-hooks.md` gap 1 | open |
| B2 | Post list columns (`mc_manage_posts_columns`): Ignite 0.7.1 has no extra-column API. | gap 2 | open |
| B3 | `mc_save_post` does not fire from `Post::create` or `Post::save` directly (import, quick draft, bulk actions, media upload). | gap 4 | open |
| B4 | `mc_body_class` and `mc_post_class` take fewer arguments than WordPress (no `$css_class`). | gap 5 | open (by design) |
| B5 | Callbacks are not removable by function name; only by `CallbackId` or owner. | gap 6 | open (by design) |
| B6 | `mc_robots` is a `Vec<String>`, not PHP's keyed array. | gap 7 | open (by design) |
| B7 | `mc_do_action` cannot stop at the first redirect: the first `TemplateRedirect::redirect` wins; callbacks must check `redirected()`. | gap 8 | open (by design) |
| B8 | Layouts print `<title>` themselves, so `mc_head` prints no title at priority 1. | gap 9 | open (by design) |
| B9 | Typed and string registries coexist; the typed one keeps WordPress names (`the_content`, `publish_future_post`). | gap 10 | open |
| B10 | The denied list must grow with core; a "restricted" property on the hook constant (`Action::restricted`) is a follow-up, not built. | `plugins/host.rs` | open |
| B11 | The 264 SEOPress names marked "not covered" (admin chrome 65, sitemaps 43, content analysis 41, other internals 23, redirects 4, getters 2, analytics and consent 72, third-party 14) have no `mc_` hook. | `mc-t17h-hooks.md` Mapping B | open |
| B12 | `mc_robots_txt` filter is not added (on the branch, the robots text is served as saved). | `mc-t17b-seo-redirects.md` gap 3 | branch |
| B13 | The feed channel title has no `page` or `tagline` part, so a paged feed has no `Page N` and the front page's feed has no tagline. | `mc-t23-feed-titles.md` | open |
| B14 | Permissions `admin-pages`, `rest-routes`, `shortcodes`, `http`, `data-files` have no host interface; a plugin can only log, subscribe (typed registry), read and write posts and meta, and register types. | `plugins/host.rs` (`INTERFACES`) | open |
| B15 | No admin Plugins screen; no code calls `Plugins::install`, `activate` or `delete`. Replacing an installed plugin is not built. | code | open |
| B16 | WordPress posts that contain `[wp_caption]` or `[mc_caption]` do not render as captions (an alias was removed, by decision). | `mc-t27-merge.md`, `mc-t28-names.md` | open (decided) |
| B17 | Planning docs still mention the old names: `design.md` line 129 (fixed to `mc_user_register` in MC-T31), `mc-t21-rename.md`, `mc-t27-merge.md`, `agent-ledger.md` mention `mc_caption` and `wp_caption` as history. | `mc-t28-names.md` | open (docs) |

## C. REST API

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| C1 | No `/wp-json` and no `wp/v2` (decided: the root is `/mc-json`). | `mc-t13-rest-sweep.md`, `mc-t28-names.md` | decided |
| C2 | Cookie and nonce authentication is not built (rule R46); the admin does not call the API with its session. | `rest/auth.rs` | open |
| C3 | No `authorize-application` screen: discovery's `authentication` is empty. | `rest/discovery.rs` | open |
| C4 | The users controller is read-only (no `POST`, `PUT`, `PATCH`, `DELETE`, no `/users/me` write). | `rest/users.rs`, `mc-t31-merge.md` | open |
| C5 | `?rest_route=` works only for `/` and a namespace index. | `mc-t13-rest-sweep.md` | open |
| C6 | A custom type or taxonomy is not listed in discovery until restart; a deleted one stays listed (the route registry has no unregister, R90). | `mc-t13-rest-sweep.md`, `admin.rs` | open |
| C7 | Media: no `/media/{id}/edit`, `post-process`, EXIF titles, and no `slug`, `author`, `status`, `date`, `meta` writes. A refused upload is 400 where WordPress answers 500 (decided). | `rest/media.rs` | open |
| C8 | Terms: no `Allow` header, no term aliases, no `default_term` of a custom taxonomy; a custom taxonomy's link is the query form where WordPress has its own query var. | `rest/terms.rs` | open as written |
| C9 | `POST /mc/v2/settings` with `posts_per_page=-5` answers 200 (not compared with WordPress). | `mc-t13-rest-sweep.md` | open as written |
| C10 | Users `search` never matches the email; `slug` is the name through `make_slug`; `url` is empty. | `rest/users.rs` | open |

## D. Admin and users

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| D1 | Themes screen: no Customize, no search or sort, no Escape or focus trap on the details dialog, no New or Delete; the preview's link rewriting is a small script (a canonical redirect inside the frame drops the argument; search forms are not rewritten); a theme added after start has no served assets until restart. | `mc-t19-theme-browser.md` | open |
| D2 | The Themes label counts themes with an update available from the option `update_themes`, which nothing writes. | `appearance-report.md` | open |
| D3 | Widgets: dragging between areas and reactivating inactive widgets are not built; the Widgets screen is empty with Twenty Twenty-Six. | `appearance-report.md` | open |
| D4 | The doc of `admin/appearance.rs` says a newly activated theme shows at the next start; whether that still holds after the theme browser merge is not verified. | `admin/appearance.rs` | not verified |
| D5 | Menus: drag-and-drop ordering is a follow-up; the screen reads its object types at start (M8). | `README.md`, `admin.rs` | open |
| D6 | Bulk actions: no singular success title ("Changed roles for 1 users."), no confirmation, no `BulkActionGroup`, no select-all across pages, no Restore or Delete Permanently bulk actions; a trashed post in a bulk is reported with a generic reason. | `mc-t03-bulk.md`, `ignite-bulk-report.md` | open |
| D7 | Editor: no Preview on New, no Preview Changes on a published post; no revision restore or compare; the page list pages the flattened tree; `?post_type=book` is 404 when Has Archive is off (WordPress lists); the slug endpoint does not save. Default values and the preselected Author are done in Mission Control's script, not by Ignite. | `editor-fixes-report.md` | open |
| D8 | Posts: a post password can be set but the theme has no password form. | `e2e-exhaustive-checklist.md` | open |
| D9 | Comments, Tools and Plugins have reserved menu positions and no screen. Comments are phase 2; the Discussion screen saves options with no effect. | `e2e-exhaustive-checklist.md`, `design.md` | open |
| D10 | Settings screens leave out options of unbuilt features: Membership (`users_can_register`), Site Language, Default Post Format, Post via email, Update Services, avatar previews, "Organize my uploads into month- and year-based folders", Permalinks' bases for custom post types, "Create a new Privacy Policy page". The new admin email is stored at once (no confirmation mail). | `admin/settings.rs` | open |
| D11 | Mission Control sends no mail; the 404 email on the branch uses Ignite's `Mailer` with Emailit if configured, else nothing; the panel's own mailer is `NotConfigured`. The EMAIL task waits for the owner. | `mc-t17b-seo-redirects.md` gap 2, ledger | open |
| D12 | Users: the Ignite theme's profile accepts an address with `@` that fails `is_email` (Ignite stores the email itself; Ignite needs a validation hook). A website that cannot be an address is refused (WordPress never refuses). | `mc-t04-fixes.md` | open (decided) |
| D13 | Another user's post answers 404 on the form, save and `POST /<id>/delete` (WordPress answers 403 "Sorry, you are not allowed to edit this item."); the three row actions answer 403. | `mc-t04-fixes.md` P06 vs P18 | open (to decide) |
| D14 | The reserved admin page keys are refused with the reserved-slug wording, not WordPress's (there is none). | `mc-t04-fixes.md` M08 | open (to decide) |
| D15 | Ignite's per-screen `<slug>.viewAny`, `.view`, `.create`, `.update`, `.delete` abilities are not used: screens check WordPress capabilities. | `mc-t04-fixes.md` G16 | decided |
| D16 | Over plain HTTP with default `MC_ENV` a REST client gets `rest_not_logged_in` with no hint that application passwords are off (WordPress's behaviour). | `mc-t04-fixes.md` H15 | open (as WordPress) |
| D17 | The topbar "Sign out" ends every session of the user (`/logout-everywhere`). | `mc-t04-mariadb-pass1.md` A28 | open as written |
| D18 | The Genre box on the Book screen links "+ Add New Category" (not taxonomy-aware); the display-name list on the profile offers only values from the first, last and nickname. | `e2e-mariadb-1-report.md`, `mc-t16-permalinks.md` | open as written |
| D19 | The Image field in a field group is a plain id with a link to the media library, not a picker (as reported on MariaDB pass 1). | `e2e-mariadb-1-report.md` | open as written |

## E. Themes, front end and SEO

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| E1 | Twenty Twenty-Six: the menu script is inline (not in `app.js`); the page template shows no featured image; custom taxonomy terms are not shown on a single (a product decision); "More posts", comments, numbered pagination, style variations and the more-tag handling are not built; a custom taxonomy path with wrong parents shows the term instead of redirecting. | `frontend-2026-report.md`, `frontend-theme-design.md` | open |
| E2 | No `single-book.propel` and no `author.propel`; a Book uses `single.propel`. | `e2e-exhaustive-checklist.md` | open |
| E3 | `srcset` URLs: Propel checks schemes only in `href`, `src`, `action`, `formaction`, `xlink:href`; the core must build `srcset` from attachment URLs only. | `frontend-theme-design.md` G12 | open as written |
| E4 | The front end is the same for a visitor and a signed-in user (no admin bar). | `frontend-2026-report.md` | open |
| E5 | Stored dates use `gmt_offset` only: the `timezone_string` option is not read for the front end. | `front/route.rs` | open as written |
| E6 | `author-{nicename}` templates and the privacy-policy template are not in the hierarchy; the author base does not resolve under a custom base. | `theme/hierarchy.rs`, `front/route.rs` | open |
| E7 | SEO (MC-T17a): automatic schemas support only post type, taxonomy, term and post conditions; breadcrumbs have no editor preview; the `default` theme has no breadcrumb partial; post types made after start appear in the breadcrumb lists at the next start; partial opening hours are dropped; the deepest term is used (no primary term); no schema import from SEOPress; no Google Video API fill-in. | `mc-t17a-seo.md` | open |
| E8 | SEOPress PRO features deferred by the owner: AI SEO, Search Console and Analytics, PageSpeed and Core Web Vitals, SEOPress Insights; later groups MC-T17c (WooCommerce, EDD), MC-T17d (site audit, broken links), MC-T17e (internal linking, alerts, universal metabox, llms.txt) are PLANNED. | `agent-ledger.md` | open (planned) |
| E9 | Redirects not made (`/page/1/`, `wp_old_date_redirect`, `<!--nextpage-->` pages, `?genre=`, `?taxonomy=&term=`, `?p=ID&feed=rss2`). The `?genre=` and `?taxonomy=&term=` ones are on the branch. | `mc-t16c-permalink-fixes.md`, `front/route.rs` | open / branch |
| E10 | Feed items do not write enclosures, `<comments>`, `wfw:commentRss`, `slash:comments`. | `mc-t16c-permalink-fixes.md` | open |
| E11 | Branch-only leftovers (not verified against code at `acfb496`): no `.htaccess` import or export of redirects, redirect export is a text area, the 404 log has no referrer or user agent, no author or image sitemap, no per-post noindex exclusion, no content before and after items or per-post-type feeds, no `feed_links_extra`, no redirect-rule cache, `/comments/feed/rss/` answers 404. | `mc-t17b-seo-redirects.md` | branch |
| E12 | The module docs of `front/route.rs` (author base) and `admin.rs` (Site group list) are stale; `admin/settings.rs` says feeds have no effect although `posts_per_rss` is read. | `e2e-exhaustive-checklist.md` item 7, code | open (docs) |

## F. Content model

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| F1 | Repeater, group and flexible content are one JSON row; ACF's row layout (`name_i_sub`) and the migration are planned (MC-T09, Q1). | `acf-parity-review.md` | open (planned) |
| F2 | Only post screens render and save field groups: `taxonomy` and `user_role` rules and `termmeta`, `usermeta` and options storage are unused; page template, post template, status and user role rules never match; `hide_on_screen` is not on the form. | `types/resource.rs`, `cpt-field-manager-design.md` M3, M4 | open |
| F3 | `get_field` reads posts only, does not read the `_name` reference, does not format, and there is no `the_field`; the developer methods (`get_field` family, loops, writes) are planned. | `acf-parity-review.md` section 3 | open (planned) |
| F4 | `PostTypeDef` and `TaxonomyDef` have no `active` flag. | `cpt-field-manager-design.md` M6 | open |
| F5 | Renaming a post type key is a new type (the key is locked after the first save). | `cpt-field-manager-design.md` | decided |
| F6 | ACF decisions Q2 (formatted values), Q4, Q5, Q7 (nested repeaters), Q8, Q9 are not decided. | `acf-parity-review.md` section 7 | open |
| F7 | Closed since written: M1 (`checkbox` is in `FIELD_TYPES`), M5 (custom taxonomies have term screens), position of a group (honoured). | code | closed |

## G. Install and operations

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| G1 | The installer has no language step (phase 3) and no Unix socket for PostgreSQL; no Windows handling for sockets. | `installer-socket-report.md`, `wizard.rs` | open |
| G2 | The setup wizard test helper `parse_server_url` understands only host:port URLs. | `installer-socket-report.md` | open as written |
| G3 | Setup mode is open to the first visitor. | `README.md` | open (by design) |
| G4 | The restart after setup needs a policy that covers a clean exit; a broken `.env` is a crash loop under `Restart=always`. | `README.md` | open (by design) |
| G5 | Not verified (a doc says nothing): the exact `cargo` command for a development run. | this Codex | not verified |

## H. Upload and text handling

| Id | Gap | Source | Status |
| --- | --- | --- | --- |
| H1 | The upload refusal message is core's ("Sorry, you are not allowed to upload this file type."), not the importer's text the task quoted. | `mc-t15-upload-allowlist.md` | decided |
| H2 | `esc_url_raw("index.<script ext>")` now gets `http://`, and a template ending in the script extension gets `page-template-<name>-<ext>` (WordPress strips it): the extension text was removed from the source. Two places build the extension with `concat!`. | `mc-t15-upload-allowlist.md`, `mc-t12-merge-verify.md` | open (to decide) |
| H3 | 75 lines of source still mention `.php` for compatibility (template names, `tools.php` parent now `tools`, tests); none is a route. | `mc-t02-suites.md` | open (to confirm) |
| H4 | The `.php` admin addresses were removed: the five old addresses answer 303 to the login page when signed out. | `mc-t14-frontend-crawl.md` | decided |

## I. Planned work in the ledger (not gaps in the code, but open)

| Id | Item | Status in `agent-ledger.md` |
| --- | --- | --- |
| I1 | MC-T05 and MC-T06: full browser E2E on PostgreSQL and SQLite, passes 1 and 2; the 98 NOT RUN items of MC-T04. | PLANNED |
| I2 | MC-T07 Ignite per-app registries refactor (Ignite keeps its resources in one process-wide registry, so tests run one admin app per process); MC-T08 Ignite 0.7.2. | PLANNED |
| I3 | MC-T09 the ACF build. | PLANNED |
| I4 | MC-T10 merge into `wave2-mc` and push. | PLANNED (owner approval) |
| I5 | MC-T18 post editor style against WordPress. | PLANNED |
| I6 | MC-T33 merge `feat/mc-seo-redirects` and verify. | RUNNING |
| I7 | The Ignite 0.7.1 docs: the README upgrade sentence does not mention bulk actions or the sidebar options; the CHANGELOG Tests section has no entry for the bulk actions commits. | open as written |
