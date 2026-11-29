# Mission Control Codex

The developer documentation for Mission Control, modelled on the shape of the WordPress Codex: a main page that points to topic pages (Getting started, Themes, Template tags, Hooks, Shortcodes, REST API, Admin, Types and fields, Permalinks, Users and roles, Plugins, Naming, Known gaps, Glossary). The text is written from the code and the project's planning docs; none of the WordPress Codex's text is copied.

- **Documented commit:** `acfb496` (the integration branch as of the theme-browser merge, `Merge feat/mc-theme-browser into feat/mc-integration`).
- **Written:** 2026-11-29, task MC-T30, branch `docs/mc-codex`. Documentation only: no source file was changed.
- **Where the planning docs are:** `MissionControl/docs/` of the RocketBoost workspace (git-ignored in this repository). Each file here names its sources.

## How to read it

- **"Source:"** lines name the files each section was taken from (paths under `crates/` are relative to the repository root; `docs/` files are the planning docs).
- **"not verified"** marks a claim that could not be checked in the code or in a doc. It is never a guess presented as a fact.
- **Branch only** marks features that exist on a branch that is not merged into `acfb496` (mainly `feat/mc-seo-redirects`, head `a068d29`). They are described from their report, not from code at this commit.
- **Which rule applies:** developer-facing names follow Laravel and Filament conventions where they apply; user-facing behaviour follows WordPress. Each page says which is which where it matters.
- **Decisions of the owner stand.** Where one differs from WordPress (the REST root `/mc-json`, the shortcode `[caption]`, the website refusal on profiles), the page says so.

## Contents

| # | Page | WordPress Codex section it follows | What it covers |
| --- | --- | --- | --- |
| 1 | [Getting started](01-getting-started.md) | Installing WordPress, Editing wp-config.php | Install (systemd, Docker), the installer, `.env` (`DATABASE_URL`, `IGNITE_SECRET_KEY`, `MC_ENV` and the others), running locally, `/mc-admin`, the front end. |
| 2 | [Themes](02-themes.md) | Theme Development | The theme layout contract (`mc_head()`, `mc_footer()`, `mc_body_open()`), `theme.toml` (with `tags`), the template hierarchy, Twenty Twenty-Six, the default theme, development, `screenshot.png`, the theme browser. |
| 3 | [Template tags and Propel helpers](03-template-tags.md) | Template Tags | Every `mc_*` helper, the template context, post and term values, the breadcrumb trail, Propel's limits. |
| 4 | [Actions and filters (Hooks)](04-hooks.md) | Plugin API | The `mc_add_action` family, the 23 hook names with the WordPress name each follows, the title filters, the SEO hooks, the denied plugin events and the alias table. |
| 5 | [Shortcodes](05-shortcodes.md) | Shortcode API | The registry, `Attributes`, grammar, `[caption]`. |
| 6 | [REST API](06-rest-api.md) | REST API Handbook | `/mc-json/mc/v2`, authentication (application passwords), every route, method and parameter, the read-only users controller. |
| 7 | [Admin screens](07-admin-screens.md) | Administration Screens | Navigation groups, each screen in both admin themes, the SEO menu. |
| 8 | [Custom post types, taxonomies and fields](08-types-and-fields.md) | Post Types, Taxonomies, Custom Fields | The managers, the code builders, the field kinds, storage today and the planned ACF-style storage. |
| 9 | [Permalinks, feeds and redirects](09-permalinks-and-feeds.md) | Using Permalinks | Structures, bases, feeds, redirects and statuses, robots, `.htaccess`. |
| 10 | [Users and roles](10-users-and-roles.md) | Roles and Capabilities | The five roles, capabilities, application passwords, the Roles screen, bulk actions. |
| 11 | [Plugins](11-plugins.md) | Writing a Plugin | The manifest, the host, events, lifecycle, limits. |
| 12 | [Naming](12-naming.md) | (none) | The `mc_` prefix rule and the WordPress names kept for compatibility. |
| 13 | [Known gaps](13-known-gaps.md) | (none) | Every open gap from the planning docs and from reading the code. |
| 14 | [Glossary and names index](14-glossary-and-names-index.md) | (none) | Glossary; every `mc_*` name, alphabetical, with its file and WordPress name. |

## The gaps to know first

These are the places where the specification for this Codex and the code at `acfb496` disagree (full list in [Known gaps](13-known-gaps.md)):

1. **SEO menu.** Three screens exist (Automatic schemas, Breadcrumbs, Local SEO). Redirects, 404 monitoring, sitemaps, robots and `.htaccess` are on an unmerged branch.
2. **Feeds.** Only RSS 2.0 is served; Atom, RDF and RSS 0.9x answer 404 (branch only).
3. **Hooks.** `mc_admin_menu` and `mc_add_meta_boxes` are never fired by the running app; no `mc_seo_*` hook is fired; WASM plugins cannot receive any `mc_*` hook.
4. **Plugins.** No admin screen and no caller of install or activate; five of the ten permissions have no host interface.
5. **Breadcrumb helper.** There is no function; the trail is the variable `breadcrumbs`.
6. **REST.** No `/wp-json`; no cookie authentication; the users controller is read-only.
7. **Storage.** Repeaters are JSON in one row; the ACF layout is planned (MC-T09).
8. **`.htaccess`.** The default rule to `/index.php` is a known gap (branch only).
