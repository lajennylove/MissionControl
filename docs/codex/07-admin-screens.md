# 7. Admin screens

The admin is Ignite's panel mounted at `/mc-admin`. Screens are Ignite runtime resources. Screen behaviour follows WordPress (labels, capabilities, menu order); the structure (resources, policies, fairings) follows Laravel and Filament through Ignite.

## Two admin themes

Every screen renders in both admin themes:

| Theme | What it is | How chosen |
| --- | --- | --- |
| Ignite (default) | Ignite's own theme; Tabler icons; light and dark mode. | The default. |
| WordPress | wp-admin's look: admin bar, dark menu, `.wp-list-table.widefat` lists, `.postbox` dashboard boxes, WordPress's profile page and sign-in pages, Dashicons, no dark mode. | A user chooses it on the profile page (setting name `wordpress`); a signed-out page uses the site's default admin theme. |

Each theme maps Ignite's icon names (`post`, `media`, `page`, `comment`, `appearance`, `plugins`, `users`, `tools`, `settings`, `seo`, `post-types`, `taxonomies`, `field-groups`) to its own icons.

Source: `crates/mission-control/src/admin.rs`, `admin/wordpress_theme.rs`, `crates/mission-control-core/src/admin/navigation.rs`.

## Navigation groups

The sidebar follows WordPress's menu order. Ignite lists the dashboard first, then its navigation groups sorted by position.

| Group | Entries (position) |
| --- | --- |
| (top) | Dashboard |
| **Content** | Posts (5; Categories and Tags under it), Media (10), Pages (20), then every custom post type (each takes its `menu_position`, or the next free position after Comments, 25; a type not in the menu is listed last) |
| **Site** | Appearance (60: Themes, Widgets, Menus), Users (70: All Users, Add New User, Your Profile, Roles), Post Types, Taxonomies, Field Groups (above Settings), Settings (80: General, Writing, Reading, Discussion, Media, Permalinks, Privacy), SEO (90) |

The create link's label is "Add new" on every screen (the owner's choice; WordPress labels it with the type's `add_new_item`). Positions follow WordPress's `wp-admin/menu`; every post type is in Content whatever its position. Plugins and Tools have positions and icon constants but **no screen** is built for them at `acfb496` (no Plugins screen, no Tools screen): the Plugins screen of WordPress has no counterpart in the admin yet, although the plugin lifecycle exists in code (see [Plugins](11-plugins.md)).

Source: `admin/navigation.rs`.

## Screens

Capabilities are WordPress's. A user without the capability sees neither the menu entry nor the screen (403). A post outside the user's list is 404.

| Screen | Address | Capability | Notes |
| --- | --- | --- | --- |
| Dashboard | `/mc-admin` | signed in | Stat cards (Posts, Pages, Drafts, Categories, Tags, Media, Users) then WordPress's boxes: At a Glance, Activity (the five newest published posts), Quick Draft (saves a draft; shows "Your Recent Drafts"). The WordPress theme shows the boxes without the cards. |
| Posts | `/mc-admin/post` | `edit_posts` | List with status views, search, row actions (Edit, Trash, Restore, Delete Permanently), bulk "Move to Trash". Edit form with the classic editor (TinyMCE 7.9.3), permalink editor, post lock (150 s, renewed every minute). New creates nothing until saved. |
| Categories, Tags | `/mc-admin/category`, `/mc-admin/post_tag` | `manage_categories` | The default category cannot be deleted. A custom taxonomy's term screen is `/mc-admin/<key>`, under Posts. |
| Pages | `/mc-admin/page` | `edit_pages` | As Posts; page templates offered in the form. |
| Media | `/mc-admin/attachment` | `upload_files` (authors too) | Grid by default (`?mode=list` for the list; each user's last choice is remembered in the user meta `media_library_mode`), search, Load more, details panel (Title, Alternative Text, Caption, Description). Add New at `/mc-admin/attachment/new`. The picker uploads to `/mc-admin/async-upload` and lists from `/mc-admin/admin-ajax?action=query-attachments`. Delete is permanent (no trash). |
| Appearance: Themes | `/mc-admin/themes` | `edit_theme_options` (Activate: `switch_themes`) | Theme browser: cards, details, Live Preview. See [Themes](02-themes.md). |
| Appearance: Widgets | `/mc-admin/widgets` | `edit_theme_options` | One row per widget area the active theme declares in `[sidebars]`; the form is a repeater of widgets (type, title, settings); an Inactive widgets area, read-only (the stored area is `mc_inactive_widgets`; widgets of areas a newly activated theme lacks move there). |
| Appearance: Menus | `/mc-admin/nav-menus` | `edit_theme_options` | Menu name, the theme locations that show it, items as rows of JSON in the form plus WordPress's menu builder (Add menu items, Menu Structure). Drag-and-drop ordering is a follow-up. |
| Users | `/mc-admin/users` | `list_users` | Username, Name, Email, Role, Posts; search; a view per role; row action Delete; bulk "Change role to <Role>" (five actions). Add New User (`create_users`), Edit User (`edit_users`). |
| Profile | `/mc-admin/profile` | signed in | WordPress theme: WordPress's `profile` with all its fields; Ignite theme: Ignite's. Application passwords are managed here. |
| Roles | `/mc-admin/roles` | `promote_users` | The role's capabilities as WordPress's capability checkboxes in groups. No Delete on the administrator role. |
| Post Types | `/mc-admin/post-types` | `manage_options` | See [CPT and fields](08-types-and-fields.md). |
| Taxonomies | `/mc-admin/taxonomies` | `manage_options` | |
| Field Groups | `/mc-admin/field-groups` | `manage_options` | |
| Settings: General, Writing, Reading, Discussion, Media, Permalinks, Privacy | `/mc-admin/options-general`, `-writing`, `-reading`, `-discussion`, `-media`, `-permalink`, `-privacy` | `manage_options` (Privacy: `manage_privacy_options`) | Each is one record: the list address redirects (303) to `/mc-admin/<screen>/1/edit`. Values are cleaned by the same rules as the REST `settings` route (`sanitize_option`); a refused value keeps the old one. A `UTC+N` zone is saved as an offset. |
| SEO: Automatic schemas | `/mc-admin/seo-schemas` | `manage_options` | Rules (option `mc_seo_schema_rules`): an or-list of and-groups of conditions (post type, taxonomy, term, post; `is` / `is not`) and the schemas to add. |
| SEO: Breadcrumbs | `/mc-admin/seo-breadcrumbs` | `manage_options` | Option `mc_seo_breadcrumbs`: switch off, separator, text of Home, leave Home or the current page out, link the current page, per post type and per taxonomy settings. |
| SEO: Local SEO | `/mc-admin/seo-local` | `manage_options` | Option `mc_seo_local`: shared business details and a list of locations (contact, address, coordinates, opening hours, one row per day). |

Reserved admin page keys that a post type or taxonomy cannot take: `install`, `login`, `admin-ajax`, `async-upload`, `profile` (and, for post types, `post-types`, `taxonomies`, `field-groups`).

Source: `README.md` (Admin), `admin.rs`, `admin/{dashboard,appearance,menus,settings,seo,terms,media}.rs`, `admin/managers/*.rs`, `crates/mission-control/src/admin/{users,profile,media,menus}.rs`; `docs/mc-t03-bulk.md`, `docs/mc-t04-fixes.md`.

### SEO editor fields (not a screen)

The post, page and public custom post type editors get an "SEO" box (built into `post_type_resource_with_access`, not a field group, so the Field Groups manager is unchanged): the Schema.org editor (14 types plus Custom JSON-LD: Article, LocalBusiness, Service, How-to, FAQ, Course, Recipe, SoftwareApplication, Video, Event, Product, JobPosting, Review, ProfilePage) with a live preview (`POST /mc-admin/admin-ajax?action=mc-schema-preview`), stored in post and term meta `mc_seo_schemas`; and per-post breadcrumb fields (`mc_seo_breadcrumb_title`, `mc_seo_breadcrumb_hidden`). Term screens have the same field. Empty schema fields take the page's values; `%%variables%%` work in every text.

Source: `docs/mc-t17a-seo.md`, `seo/schema.rs`, `seo/terms.rs`.

### Dashboard, bulk actions and locks

- A failed upload on Media > Add New carries its message to the page shown next in the cookie `mc_upload_error` (hex-encoded; shown once, then cleared).

- Bulk actions use Ignite 0.7.1's bulk actions: a select and Apply button above the table (WordPress's pattern), posting `bulk_action` and `ids[]` to `POST /mc-admin/{slug}/bulk`. See [Users and roles](10-users-and-roles.md).
- Post locks follow WordPress: another user who opens a locked post is told who is editing and may take over; the first editor's form then says so and its save is blocked in the browser. As in WordPress (`editpost` in `wp-admin/post.php`), the server does not refuse a save of the edit form while another user holds the lock; the save locks the post for the one who saves. The heartbeat runs on forms with the rich text editor.

## Gaps between the specification and the SEO menu

The specification for this Codex lists the SEO group as: Automatic schemas, Breadcrumbs, Local SEO, **redirects, 404 monitoring, sitemaps, robots and .htaccess**. At `acfb496` the SEO menu has **three** screens (Automatic schemas, Breadcrumbs, Local SEO). The other screens exist only on the branch `feat/mc-seo-redirects` (head `a068d29`, based on `c223df9`), which is not merged into `acfb496`:

| Screen (branch only) | Per `docs/mc-t17b-seo-redirects.md` |
| --- | --- |
| XML sitemaps | `/wp-sitemap.xml` and friends; switches for post types, taxonomies, video and news sitemaps. |
| robots.txt and .htaccess | robots.txt text and the `.htaccess` block between `# BEGIN WordPress` and `# END WordPress`. |
| RSS feeds | Link tags and the Reading options `posts_per_rss`, `rss_use_excerpt`. |
| Redirects | The redirect manager (table `redirects`). |
| 404 errors | The 404 log (table `not_found_logs`) with a Redirect row action. |
| Redirect tools | URL tester, CSV import and export, and the 404 settings. |

These are described in [Permalinks, feeds and redirects](09-permalinks-and-feeds.md) as "on the branch, not in `acfb496`", from the docs file only: not verified against code at `acfb496` (the code is absent there).

## Gaps in the shipped screens (from the reports)

- Themes screen: no Customize button, no search or sort, no Escape on the details dialog; a row's details page is read-only; no New or Delete for themes. The Themes label counts themes with an update available, read from the option `update_themes`, which nothing in Mission Control writes yet.
- Widgets: with Twenty Twenty-Six (no `[sidebars]`) the Widgets screen lists no area.
- The module docs of `admin/appearance.rs` say a newly activated theme shows on the front at the next start; whether that still holds after the theme-browser merge is not verified.
- Menus: the Menus screen reads its object types at start; a post type created later is missing from it until restart (gap M8).
- Bulk actions: "Changed roles for 1 users." and "1 posts moved to the Trash." (Ignite 0.7.1 has only a `:count` placeholder, no singular form).
- Posts: no Preview, revision restore or compare; the page list pages the flattened tree.

Source: `docs/mc-t19-theme-browser.md`, `docs/appearance-report.md`, `docs/mc-t03-bulk.md`, `docs/editor-fixes-report.md`.
