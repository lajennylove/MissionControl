# 3. Template tags and Propel helpers

What a layout or template can use: the `mc_*` helpers (template tags), and the variables every template receives. The name pattern is WordPress's name with the `mc_` prefix (`wp_head` is `mc_head`, `the_title` is `mc_the_title`); see [Naming](12-naming.md).

## How template tags work here

In WordPress a template calls `wp_head()` or `the_title()`. In Mission Control it cannot: Propel 0.3.0 has no function calls (the only call syntax is `{{ asset('..') }}`), no comparisons, no recursion (a partial cannot include itself) and no queries in templates. So:

- The `mc_*` helpers are Rust functions in `mission_control_core::front`. The front end calls them while it builds the template context, and **the values are prepared in Rust**.
- The template prints the results as variables: `{!! $head !!}`, `{{ $document_title }}`, and so on.
- Each helper runs the hook of its name (see [Hooks](04-hooks.md)), so a theme, the SEO code or a plugin can change the value.

Propel's limits, as they affect a theme author:

| Limit | What to do instead | Evidence |
| --- | --- | --- |
| No function calls except `asset('..')` | Use the prepared variables. | `front/helpers.rs` (module docs), `propel_parser` |
| No comparisons (`==`, `<`) in `@if` | `@if ($x)` tests truthiness only; Rust prepares booleans such as `is.single`, `item.current`, `pagination.has_pages`. | `front/helpers.rs`, `seo/breadcrumbs.rs` (module docs) |
| No recursion: a partial cannot include itself | Write one loop per level. The shipped menus are three levels deep (`partials/menu.propel`, `partials/navigation.propel`). | `themes/default/partials/menu.propel` (header comment) |
| No queries in templates | The loop's data arrives as `posts`, `post`, `menus`, `sidebars`, `breadcrumbs`. A template cannot fetch more. | `front/render.rs` (context docs) |
| `@extends` chains are capped at 32 levels | Do not extend in a cycle. | `Propel/propel_runtime/src/lib.rs` (`MAX_LAYOUT_DEPTH`) |

Source: `crates/mission-control-core/src/front/helpers.rs`, `front/render.rs`.

## The helpers

All are async free functions that take `&Hooks`; they are exported from `mission_control_core::front`. A caller outside the front end (the REST API, a feed) can use the same filters on the same values.

| Helper (and hook) | Signature | Template variable | Prints as | WordPress |
| --- | --- | --- | --- | --- |
| `mc_head` | `(hooks, &Arc<PageInfo>) -> String` | `head` | `{!! $head !!}` in `<head>` | `wp_head()` |
| `mc_body_open` | `(hooks, &Arc<PageInfo>) -> String` | `body_open` | `{!! $body_open !!}` after `<body>` | `wp_body_open()` |
| `mc_footer` | `(hooks, &Arc<PageInfo>) -> String` | `footer` | `{!! $footer !!}` before `</body>` | `wp_footer()` |
| `mc_body_class` | `(hooks, Vec<String>, &PageInfo) -> String` | `body_class` | `class="{{ $body_class }}"` | `body_class()` |
| `mc_post_class` | `(hooks, Vec<String>, post_id) -> String` | `post.classes` | `{{ $post.classes }}` | `post_class()` |
| `mc_document_title` | `(hooks, TitleParts, &PageInfo) -> String` | `document_title` | `<title>{{ $document_title }}</title>` | `wp_get_document_title()` |
| `mc_the_title` | `(hooks, String, post_id) -> String` | `post.title` | `{{ $post.title }}` | `the_title()` |
| `mc_the_content` | `(hooks, String, post_id) -> String` | `post.content` | `{!! $post.content !!}` | `the_content()` |
| `mc_the_excerpt` | `(hooks, String, post_id) -> String` | `post.excerpt` | `{!! $post.excerpt !!}` | `the_excerpt()` |
| `mc_get_title_rss` | `(hooks, String, &PageInfo) -> String` | feed channel title | feed only | `get_wp_title_rss()` |
| `mc_title_rss` | `(hooks, String, &PageInfo) -> String` | feed channel title | feed only | `wp_title_rss()` |

Behaviour:

- **`mc_head`** runs the `mc_head` action; callbacks write to `args.out` and must escape what they print. Order: robots meta tag at priority 1, the theme's styles, fonts and built-file tags at 8, everything else at the priority the callback chooses (10 by default; the SEO JSON-LD is at 10). WordPress prints font faces at 50; Mission Control prints them with the styles.
- **`mc_body_class` and `mc_post_class`** drop empty and repeated classes and join with spaces; the template escapes the result. They take fewer arguments than WordPress (no extra `$css_class`, because a Propel template cannot ask for extra classes).
- **`mc_document_title`**: `mc_pre_document_title` first (a non-empty value is the whole title), then the separator (`mc_document_title_separator`, default an en dash), then the parts (`mc_document_title_parts`: `title`, `page`, `tagline`, `site`; empty parts are left out), joined with the separator, then `mc_document_title`. The layouts print `<title>` themselves (a theme with `title-tag` support), so `mc_head` does not print a title.
- **`mc_the_content`** passes the body through the typed `the_content` filter first (`wpautop`, `shortcode_unautop` at priority 10, shortcodes at 11), then `mc_the_content`, so a callback sees expanded shortcodes. Output it raw. A post's content is kses-filtered on save, not on display.
- **`mc_get_title_rss` / `mc_title_rss`**: the feed channel title is the document title (so it passes through the `mc_document_title_*` filters), then `mc_get_title_rss`; the main feed then also passes `mc_title_rss`; the comments feeds use only `mc_get_title_rss`. No separator is added by `mc_title_rss` (WordPress adds none either).

The data a hook may ask about the page is `PageInfo`: `path`, `query`, `home`, `site_name`, `description`, `language`, `public`, the conditional tags `is`, and for a singular request `post_id`, `post_type`, `post_title`. `HeadArgs { out, page }` is what the printing hooks receive. `TemplateRedirect` is what `mc_template_redirect` receives (see [Hooks](04-hooks.md)).

Source: `front/helpers.rs`, `front/render.rs`, `hooks/payloads.rs`; `docs/mc-t17h-hooks.md` (Template helpers), `docs/mc-t23-feed-titles.md`, `docs/mc-t25-feed-filters.md`.

## The template context

Every template gets the same variables; a value that does not apply is empty, `null` or `false`, never missing.

| Variable | Holds | WordPress |
| --- | --- | --- |
| `site.name`, `site.description`, `site.url`, `site.language` | Plain text: print with `{{ }}`, never raw. | `bloginfo` |
| `head`, `body_open`, `footer` | What `mc_head`, `mc_body_open`, `mc_footer` printed. Raw. | `wp_head`, `wp_body_open`, `wp_footer` |
| `document_title` | The `<title>` text. | `wp_get_document_title` |
| `body_class` | Classes for `<body>`. | `body_class` |
| `is.*` | Conditional tags: `front_page`, `home`, `singular`, `single`, `page`, `attachment`, `archive`, `category`, `tag`, `tax`, `author`, `date`, `post_type_archive`, `search`, `not_found`, `paged`. | `is_*` |
| `post` | The post of a singular request, or `null`. | `$post` |
| `posts` | The loop's posts; the one post of a singular request. | The Loop |
| `breadcrumbs.*` | The trail (see below). | Yoast's and SEOPress's breadcrumbs |
| `archive.title`, `archive.description` | An archive's heading and its term's description. A custom taxonomy's term is headed with the taxonomy's singular label (`Genre: Fiction`). | `the_archive_title` |
| `search_query` | The search terms as typed. | `get_search_query` |
| `pagination.*` | `current`, `total`, `has_pages`, and `previous` (newer) and `next` (older) page links or `null`. | `posts_nav_link` |
| `theme.slug`, `theme.name`, `theme.version` | The active theme. | `wp_get_theme` |
| `theme.stylesheet_url`, `theme.template_url`, `theme.built` | URLs of the built files (own and parent's) and whether the build exists. | `get_stylesheet_directory_uri` |
| `menus.{location}` | Each location the theme declares: its assigned menu (`id`, `name`, `slug`, `items`) or `null`. | `wp_nav_menu` |
| `sidebars.{id}` | Each widget area: `id`, `name`, `active`, rendered `widgets`. | `dynamic_sidebar` |

### Post helpers (fields of `post`)

| Field | Notes |
| --- | --- |
| `id`, `post_type`, `slug`, `title`, `url` | `title` goes through `mc_the_title`; `url` is the permalink. |
| `content` | Filtered by `the_content` and `mc_the_content`. Output raw. |
| `excerpt` | HTML-safe: an auto excerpt is tag-stripped, a manual one escaped. Output raw. |
| `date`, `datetime` | `datetime` is ISO 8601. |
| `author`, `author_url` | `author` is the display name (the username when unset); `author_url` is the author archive, empty when the user has no nicename. |
| `classes` | `mc_post_class`. |
| `password_required` | |
| `featured_image` | Singular only: `url`, `width`, `height`, `alt`, `srcset`, `sizes`, or `null`. |
| `categories`, `tags` | Singular only. Each term: `name`, `url` (empty when the taxonomy has no archive), `separator` (true when another term follows). |
| `taxonomies` | Singular only: one entry per other public taxonomy of the post's type that has terms, by name: `name`, singular `label`, `terms`. |
| `previous`, `next` | Single posts: older and newer post of the type, each with `title` and `url`, or `null`. |

In a list, the singular-only fields are empty.

### Term helpers

`archive.title` and `archive.description` carry a term archive's heading and description. A post's terms are `post.categories`, `post.tags` and `post.taxonomies` (above). There is no `mc_get_terms()`-style function: a template cannot query terms. Not verified: a variable that lists all terms of a taxonomy for a sidebar.

### The breadcrumb helper

There is no `mc_breadcrumb()` function. The trail is prepared in Rust (`seo::breadcrumbs`) and given as the variable `breadcrumbs`; a theme prints it with `@include('partials.breadcrumbs')`. Twenty Twenty-Six has the partial; the `default` theme does not.

| Field | Notes |
| --- | --- |
| `breadcrumbs.items` | Each item: `name`, `url` (empty when not a link), `current`, `position`. No items when the page has no trail (the front page has none). |
| `breadcrumbs.label` | The navigation's accessible name (`Breadcrumb`). |
| `breadcrumbs.separator`, `breadcrumbs.separator_css` | The separator, and its CSS form (drawn with `::before` so screen readers skip it). |

Markup: a `<nav aria-label>` around an ordered list, schema.org BreadcrumbList as microdata, `aria-current="page"` on the current item. Settings are on SEO > Breadcrumbs (option `mc_seo_breadcrumbs`) and per post and per term (`mc_seo_breadcrumb_title`, `mc_seo_breadcrumb_hidden`).

Source: `crates/mission-control-core/src/seo/breadcrumbs.rs`, `themes/twentytwentysix/partials/breadcrumbs.propel`; `docs/mc-t17a-seo.md` (feature 11).

### Menu and widget values

A menu item has `id`, `title`, `url` (empty when there is no safe link), `target`, `rel`, `attr_title`, `description`, `classes`, `current`, `aria_current`, `children`; every value is text. A widget has `id`, `id_base`, `classes`, `title` (text) and `content` (HTML with every value escaped; output raw).

Source: `front/render.rs` (module docs), `theme/menus.rs`, `theme/widgets.rs`.

## The asset helper

`{{ asset('resources/images/x.svg') }}` is Propel's one call syntax: it resolves a path in the theme's Vite build. See [Themes](02-themes.md).

Source: `front/helpers.rs` (module docs); `themes/twentytwentysix/vite.config.js`.
