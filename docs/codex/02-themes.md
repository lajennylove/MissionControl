# 2. Themes

How a theme is laid out, what it must print, what `theme.toml` holds, the two shipped themes, and how to develop one. Modelled on WordPress's Theme Handbook; developer names follow Laravel and Filament (Propel templates, Vite), user-facing behaviour follows WordPress.

## Layout of a theme folder

A theme is a folder in the themes folder (`MC_THEMES_DIR`). The folder name is the slug; the manifest cannot set it. Templates are Propel files (`.propel`).

| Path | Purpose | WordPress |
| --- | --- | --- |
| `theme.toml` | The manifest (required). | The header of `style.css` |
| `index.propel` | The fallback every request can reach (required in practice: every candidate list ends with `index`). | `index.php` |
| `single.propel`, `page.propel`, `archive.propel`, `home.propel`, `search.propel`, `404.propel` | Templates of the hierarchy. | same names |
| `layouts/app.propel` | The layout the templates extend with `@extends('layouts.app')`. | `header.php` and `footer.php` |
| `partials/` | Included with `@include('partials.name')`. | `get_template_part` |
| `templates/` | Page templates (`Template Name:` header, see below). | page templates |
| `theme.json` | Global styles and font faces (read by Mission Control; Twenty Twenty-Six has one). | `theme.json` |
| `screenshot.png` | The theme card on the Themes screen. | `screenshot.png` |
| `resources/`, `package.json`, `vite.config.js` | Asset sources and the Vite build. | none (Laravel's Vite convention) |
| `public/build/` | Built CSS and JavaScript, served at `/themes/<slug>/build/`. | none |

A child theme names its parent's slug in `template`; the parent is the sibling folder of that name, one level only. Templates are found child first, then parent (`locate_template`). `@extends` and `@include` resolve only inside the theme and its parent (a confined loader), never elsewhere on disk.

Source: `crates/mission-control-core/src/theme/loader.rs`, `theme/mod.rs`, `theme/manifest.rs`; `themes/` folders.

## The template hierarchy

The candidate list for a request, most specific first. `index` is last in every list. A kind with no file found falls through to the next.

| Request | Candidates (in order) |
| --- | --- |
| Not found | `404`, `index` |
| Search | `search`, `index` |
| Front page | `front-page`, then a static page's page rules and `singular`, or `home`, then `index` |
| Posts page | `home`, `index` |
| Post | page template if chosen, `single-{type}-{slug}`, `single-{type}`, `single`, `singular`, `index` |
| Page | page template if chosen, `page-{slug}`, `page-{id}`, `page`, `singular`, `index` |
| Attachment | MIME type names, `attachment`, then the single rules |
| Post type archive | `archive-{type}`, `archive`, `index` |
| Custom taxonomy term | `taxonomy-{tax}-{term}`, `taxonomy-{tax}`, `taxonomy`, `archive`, `index` |
| Category and tag | `category-{slug}`, `category-{id}`, `category` (and `tag-...`), `archive`, `index` |
| Author | `author-{id}`, `author`, `archive`, `index` |
| Date | `date`, `archive`, `index` |

Left out on purpose: `author-{nicename}` (only the user id is carried), the privacy-policy page template, the deprecated `paged` template, and embed templates. A slug with letters outside ASCII is listed in both decoded and percent-encoded forms. Names containing `/` (other than the page template's one folder), `\`, `..` or control characters are dropped.

Source: `crates/mission-control-core/src/theme/hierarchy.rs`.

## The theme layout contract

Every layout must call three helpers, as a WordPress theme calls `wp_head()`, `wp_footer()` and `wp_body_open()`. A Propel template cannot call a function (the only call syntax is `{{ asset('..') }}`), so the front end runs `mc_head()`, `mc_footer()` and `mc_body_open()` while it builds the template context and hands the results to the layout as variables:

| Helper | Variable | Required | Print it |
| --- | --- | --- | --- |
| `mc_head()` | `head` | yes | `{!! $head !!}` inside `<head>` |
| `mc_footer()` | `footer` | yes | `{!! $footer !!}` just before `</body>` |
| `mc_body_open()` | `body_open` | recommended | `{!! $body_open !!}` right after `<body>` |

An escaped echo (`{{ $head }}`) does not count: it would print the tags as text. `check_contract(&Theme)` reads every template a request can render (top-level `.propel` files of the theme and its parent, and `templates/*`), follows `@extends` and `@include` inside the theme, and reports one `ContractViolation { theme, template, missing }` for each template that does not print `head` or `footer` raw. The front end logs each violation at start; **the theme still loads** (a hard error would break themes that predate the contract). A layout that leaves them out loses the SEO tags, scripts and styles that plugins and the theme's own build add.

A minimal layout:

```html
<!doctype html>
<html lang="{{ $site.language }}">
  <head>
    <meta charset="utf-8">
    <title>{{ $document_title }}</title>
    {!! $head !!}
  </head>
  <body class="{{ $body_class }}">
    {!! $body_open !!}
    @yield('content')
    {!! $footer !!}
  </body>
</html>
```

What `head` contains: the robots meta tag (`mc_robots`, priority 1), the theme's global styles from `theme.json`, its bundled fonts and the tags for its built CSS and JavaScript (priority 8), then whatever other callbacks add (the SEO JSON-LD at priority 10).

Source: `crates/mission-control-core/src/theme/contract.rs`, `theme/manifest.rs` (module docs), `front/helpers.rs`, `front/render.rs`; `docs/mc-t17h-hooks.md` (The theme contract).

## `theme.toml`

The manifest, the equivalent of the header of WordPress's `style.css`. Parsing is strict: an unknown key or an unknown `supports` value is refused by name. The file is at most 64 KiB (`MAX_MANIFEST_BYTES`).

| Key | Type | WordPress header | Notes |
| --- | --- | --- | --- |
| `name` | string | Theme Name | Required. |
| `author` | string | Author | |
| `author_uri` | string | Author URI | Shown only when it is an http(s) address. |
| `version` | string | Version | |
| `description` | string | Description | |
| `license` | string | License | An SPDX expression such as `GPL-2.0-or-later`. Spelled `license`; `licence` is refused. |
| `requires` | string | Requires at least | Oldest Mission Control version. |
| `tested` | string | Tested up to | |
| `template` | string | Template | The parent theme's slug. Empty is none. |
| `supports` | array of strings | `add_theme_support` | See below. `menus` and `widgets` are added when the theme declares menu locations or widget areas. |
| `tags` | array of strings | Tags | At most 20 tags (`MAX_TAGS`), each at most 40 characters (`MAX_TAG_LENGTH`); trimmed, empty and repeated ones dropped. Shown in the theme details on the Themes screen. A theme without tags shows no Tags line. |
| `[menus]` | table | `register_nav_menus` | `location = "Description"`. Read in templates as `menus.{location}`. |
| `[sidebars]` | table | `register_sidebar` | `id = "Name"`. Read as `sidebars.{id}`. |
| `[image_sizes]` | table | `add_image_size` | `name = { width = 1200, height = 800, crop = true }`; name is lowercase ASCII letters, digits, `-`, `_`. |

Menu location and widget area ids are template names: lowercase ASCII letters, digits and `_`, starting with a letter or `_`, at most 64 characters. WordPress allows `-` too (`sidebar-1`); Propel paths cannot read it.

`supports` values (kebab case, as WordPress): `automatic-feed-links`, `custom-background`, `custom-header`, `custom-logo`, `editor-styles`, `html5`, `menus`, `post-formats`, `post-thumbnails`, `responsive-embeds`, `title-tag`, `widgets`. Block-editor features are not listed because Mission Control has no block editor. Features that take arguments in WordPress (`html5`, `post-formats`, `custom-logo`) are plain flags here.

Example (from the default theme):

```toml
name = "Default"
version = "1.0.0"
license = "GPL-2.0-or-later"
requires = "0.1"
supports = ["title-tag", "menus", "widgets", "post-thumbnails", "html5", "responsive-embeds"]
tags = ["blog", "one-column", "custom-menu", "featured-images"]

[menus]
primary = "Primary menu"

[sidebars]
footer = "Footer"
```

### Page templates

A template file in the theme folder or one folder below it is a page template when its header has a `Template Name:` line written in a Propel comment. The page form offers it next to "Default template". A `Template Post Type:` line that does not list `page` keeps it off the page form. The stored value (`_wp_page_template`) is the file name without `.propel` (for example `templates/page-no-title`).

```blade
{{-- Template Name: Full width --}}
@extends('layouts.app')
```

Source: `crates/mission-control-core/src/theme/manifest.rs`; `README.md` (Page templates); `themes/*/theme.toml`.

## The Twenty Twenty-Six theme

Slug `twentytwentysix`. Mission Control's default theme for 2026, in the role of WordPress's yearly default theme; its look and structure come from WordPress's Twenty Twenty-Five 1.5 (templates, parts, class names, `theme.json`), written as Propel templates. `DEFAULT_THEME` is `twentytwentysix`: it is the active theme when the `stylesheet` option is unset.

- Manifest: version `0.1.0`, `requires`/`tested` `0.1`, `supports` = `title-tag`, `menus`, `post-thumbnails`, `custom-logo`, `widgets`, `html5`, `responsive-embeds`, `automatic-feed-links`. Tags: `blog`, `one-column`, `custom-logo`, `custom-menu`, `featured-images`. Menus: `primary`, `footer_1`, `footer_2`. No `[sidebars]` (so the Widgets screen lists no area with this theme) and no image sizes.
- Templates: `index`, `home`, `single`, `page`, `archive`, `search`, `404`, and the page template `templates/page-no-title`. Partials include `header`, `footer`, `navigation` (three levels deep), `query-loop`, `query-pagination`, `post-content`, `post-terms`, `post-navigation`, `featured-image`, `written-by`, `search-form`, `breadcrumbs` and `styles`.
- Design tokens are WordPress's presets (`--wp--preset--*`) from `theme.json`, so content brought from WordPress keeps its colours and sizes. The typeface is Manrope (bundled; see `readme.txt`).
- The breadcrumb trail is included at the top of `<main>` in single, page, archive, search, 404, index and home.
- Its layout prints `head`, `body_open` and `footer`.

Source: `themes/twentytwentysix/`, `crates/mission-control-core/src/front/render.rs` (`DEFAULT_THEME`), `docs/frontend-2026-report.md`, `docs/appearance-report.md`.

## The default theme

Slug `default`, name "Default": a second shipped theme, a clean readable blog layout built with Propel views, Tailwind CSS and Vite. It declares one menu location (`primary`) and one widget area (`footer`). Its templates: `index`, `home`, `single`, `page`, `archive`, `search`, `404`, with partials `header`, `footer`, `menu`, `menu-item`, `loop`, `entry`, `summary`, `meta`, `pagination`, `search-form`, `none`. It has no `screenshot.png` and no breadcrumb partial. Its layout prints all three contract variables.

Note: the active theme of a new site is Twenty Twenty-Six, not `default`. The Docker image copies the whole repository `themes/` folder (both themes) into the install folder on first start; the entrypoint's comments call that "the default theme".

Source: `themes/default/`, `deploy/docker-entrypoint.sh`, `Dockerfile`.

## Theme development

1. Create a folder in `themes/` with a `theme.toml`, an `index.propel` and a layout that prints `head`, `footer` (and `body_open`).
2. Print values with `{{ $x }}` (escaped). Use `{!! !!}` only for what Mission Control prepared as safe HTML: `head`, `body_open`, `footer`, `post.content`, `post.excerpt`, widget `content`.
3. Read data from the template context (see [Template tags](03-template-tags.md)). Do not expect to compute in the template: values are prepared in Rust.
4. For CSS and JavaScript, each theme has `package.json` and `vite.config.js` (Vite with `laravel-vite-plugin`): `npm run dev` for the dev server (Propel reads its URL from `public/hot`), `npm run build` for `public/build`. The build copies `resources/images` and `resources/fonts` into `public/build/resources`. Reference built files with `{{ asset('resources/...') }}`. The theme works unbuilt (`theme.built` is false until the build exists).
5. A theme added to the folder after the server started has no served assets until a restart.
6. Activate the theme on Appearance > Themes. Live Preview shows it to a user with `switch_themes` without activating it.

Source: `themes/twentytwentysix/package.json`, `vite.config.js`; `crates/mission-control-core/src/front/render.rs` (context docs); `docs/mc-t19-theme-browser.md`.

## `screenshot.png`

The theme card on Appearance > Themes shows the theme folder's screenshot: `screenshot.png`, else `.gif`, `.jpg`, `.jpeg`, `.webp` (WordPress's order, `WP_Theme::get_screenshot`). It must be a regular file (a link is not followed) of at most 4 MiB (`MAX_SCREENSHOT_BYTES`). A theme without one has a blank card. It is served at `/mc-admin/themes/{slug}/screenshot` (a visitor is refused, a subscriber gets 403). WordPress's size is 1200 x 900 (4:3); `scripts/theme-screenshot.sh` makes Twenty Twenty-Six's from its rendered home page on macOS (a Rust test renders the HTML, `qlmanage` draws it, `sips` crops it to 1200 x 900).

Source: `crates/mission-control-core/src/admin/theme_browser.rs`, `crates/mission-control/src/admin/theme_browser.rs`, `scripts/theme-screenshot.sh`.

## The Themes screen (theme browser)

Appearance > Themes at `/mc-admin/themes` is a grid of cards (name, version, author, screenshot, an Active badge, Activate, Live Preview) with a details dialog (description, version, author, tags, parent, widget areas). Live Preview applies a theme to the front end for one user: `/mc-admin/themes?preview={slug}` shows the front end in a frame with the query argument `customize_theme` (WordPress's name); it needs `switch_themes` and writes no option. Activate stores the `stylesheet` option. See [Admin screens](07-admin-screens.md) for gaps (no Customize, no search or sort).

Source: `crates/mission-control-core/src/admin/theme_browser.rs`, `docs/mc-t19-theme-browser.md`.
