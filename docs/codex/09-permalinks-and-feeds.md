# 9. Permalinks, rewrite, feeds and redirects

How a URL becomes content, the structures and bases, the feeds, the redirects and their statuses, and the `.htaccess` block. The URL behaviour is WordPress's; Mission Control has no rewrite-rule engine of its own: routing is code that follows WordPress's rewrite rules and `WP_Query`.

**Branch status.** This file separates what is in `acfb496` from what exists only on the branch `feat/mc-seo-redirects` (head `a068d29`, from `c223df9`, not merged into `acfb496`). Branch-only items come from `docs/mc-t17b-seo-redirects.md` and are marked "branch only: not verified against code at `acfb496`" because the code is absent from that commit.

## Rewrite: how a request is read

1. The rewrite rules read the path into query variables in WordPress's order: the category and tag bases, the custom taxonomies' bases, custom post types, the root (`/page/2/`), `search/`, `author/`, the date archives, then posts and pages. Variables in the query string win over the path's, as `$_GET` does.
2. The query turns the variables into a result: one post, an archive, a search, the front page, a feed, a redirect, or not found. Before a 404, `wp_old_slug_redirect` and the 404 guess are tried.

A visitor is anonymous: only published content resolves. Private posts, drafts, pending and scheduled posts and the trash are not found. Values are compared exactly whatever the database's collation (`/Hello-World/` is not found). A path longer than `MAX_PATH_BYTES` or with more than `MAX_PATH_SEGMENTS` segments is not found.

Source: `crates/mission-control-core/src/front/route.rs` (module docs).

## Permalink structures

Settings > Permalinks (`/mc-admin/options-permalink`) stores `permalink_structure`: empty for plain (`?p=42`), or a path of literal text and tags. Tags:

`%year%`, `%monthnum%`, `%day%`, `%hour%`, `%minute%`, `%second%`, `%post_id%`, `%postname%`, `%category%` (the slug path of the post's category), `%author%`.

The screen offers WordPress's common structures:

| Choice (`permalink_selection`) | Structure |
| --- | --- |
| `plain` | (empty) `/?p=123` |
| `day` | `/%year%/%monthnum%/%day%/%postname%/` |
| `month` | `/%year%/%monthnum%/%postname%/` |
| `numeric` | `/archives/%post_id%` |
| `postname` | `/%postname%/` |
| `custom` | Any structure with at least one tag ("A structure tag is required when using custom permalinks." otherwise). It gets a leading `/` and loses `#` and repeated slashes. |

The structure, the category base and the tag base apply from the next request; the old `?p=123` addresses redirect to the new ones. Pages use their parents' path (`/parent/child/`). Optional bases for custom post types are not on the screen.

Source: `content/permalink.rs`, `admin/settings.rs`.

## The category, tag, author and taxonomy bases

| Base | Where it comes from | Default |
| --- | --- | --- |
| Category | option `category_base` | `category` when empty (`/category/news/`) |
| Tag | option `tag_base` | `tag` (`/tag/launch/`) |
| Author | fixed; there is no setting | `author` (`/author/{nicename}/`). Users have no separate nicename: it is the name through `make_slug` (Ruling R59). The base does not resolve under a custom front. Also `?author=2`. |
| Search | fixed | `search` (`/search/term/`, also `?s=`) |
| Custom taxonomy | the taxonomy's `rewrite.slug`, else its name; `rewrite.with_front` decides whether the structure's front comes first | `/genre/fiction/` |
| Custom post type | `rewrite` slug, else the type's key; archive at `/{slug}/` when `has_archive` is on | `/book/the-first-book/` |

The category and tag bases are edited on the Permalinks screen and normalised like the structure.

Source: `front/route.rs` (`ArchiveRules`, `TaxonomyRule`, `author_link`), `admin/settings.rs`; `docs/mc-t16-permalinks.md`.

## Feeds

At `acfb496`:

| Feed | Served? | Details |
| --- | --- | --- |
| RSS 2.0, site | yes | `/feed/`, `/feed/feed/`, `/feed/rss2/`, `/rss2/`, and `?feed=rss2` (`Content-Type: application/rss+xml; charset=UTF-8`). Item count: option `posts_per_rss` (default 10). |
| RSS 2.0, archives | yes | `{archive}/feed/` for categories, tags, authors, searches, dates and post types. |
| Comments feed | yes, empty | `/comments/feed/` (site) and `{post}/feed/` (one post); titles "Comments for {site}" and "Comments on: {post}". No items (no comments). |
| Atom | **no** | `/feed/atom/` and `?feed=atom` answer 404. |
| RDF | **no** | `/feed/rdf/` and `?feed=rdf` answer 404. |
| RSS 0.9x | **no** | `/feed/rss/` and `?feed=rss` answer 404 at `acfb496`. WordPress sends `?feed=rss` and `/feed/rss/` to `/feed/` with a 301 (`canonical.php`). |
| `<link rel="alternate">` feed tags in `<head>` | no | `feed_links` is not built at `acfb496`. |

Items carry title, link, `dc:creator`, `pubDate`, categories, a `guid` that is not a permalink (`?p=ID`), description and `content:encoded` (a protected post shows its excerpt). Enclosures, `<comments>`, `wfw:commentRss` and `slash:comments` are not written. The channel title goes through the `mc_document_title_*`, `mc_get_title_rss` and `mc_title_rss` filters (see [Hooks](04-hooks.md)); `posts_per_rss` and `rss_use_excerpt` are stored by the Reading screen (the module docs of `admin/settings.rs` still say the feed options have no effect; the feed code does read `posts_per_rss`).

Branch only (`feat/mc-seo-redirects`, not verified against code at `acfb496`): Atom (`/feed/atom/`, `application/atom+xml`), RDF (`/feed/rdf/`, `application/rdf+xml`) and RSS 0.92 are written as WordPress's `feed-atom.php`, `feed-rdf.php` and `feed-rss.php` write them; `?feed=nothing` is 404; link tags for RSS 2.0, comments, Atom and RDF are printed by `mc_head` at priority 2; and after the follow-up, **RSS 0.9x redirects**: `?feed=rss`, `/feed/rss/`, `/feed/rss` and `/post/feed/rss/` answer 301 to the same address with `feed/` (plain permalinks: `?feed=rss2`), other query variables kept. Atom, RDF and `rss2` stay served; `/comments/feed/rss/` still answers 404 there.

Source: `front/feed.rs`, `front/route.rs` (`split_feed`), `front/render.rs`; `docs/mc-t16c-permalink-fixes.md`, `docs/mc-t17b-seo-redirects.md` (sections 5 and follow-up 1).

## Redirects and their statuses

| Redirect | Status | Where |
| --- | --- | --- |
| Trailing slash: a found request that does not end as the structure's links do goes to the path that does (a slash when the structure ends with one, none otherwise); query kept. Front page, search, 404 and existing redirects are left alone. | 301 | `canonical_slash` |
| `/?p=<id>`, `/?page_id=<id>` to the pretty link | 301 | route |
| `?cat=`, `?category_name=`, `?tag=` to the term link (other variables kept) | 301 | route |
| `?author=<id>` to `/author/{nicename}/` (user must exist and have a published post) | 301 | route |
| An old slug (`wp_old_slug_redirect`) | 301 | route |
| A 404 that matches a post whose slug starts with the name (`redirect_guess_404_permalink`; published posts of the requested or any public type) | 301 | route |
| `mc_template_redirect` callback | 301, 302, 307 or 308 (any other: 302) | `TemplateRedirect::redirect` |
| Old extensionless admin addresses | GET and HEAD 301; POST 308 | routes (extensionless report) |
| Setup mode `/mc-admin/` to the installer | 302 | setup mode |
| The five removed `.php` admin addresses, signed out | 303 to `/mc-admin/login` | Ignite's 401 catcher |

Not yet made at `acfb496` (the comments of `front/route.rs` list them): `/page/1/`, `wp_old_date_redirect`, `<!--nextpage-->` pages, `?genre=` and `?taxonomy=&term=` to the term's pretty link (both still answer 200), `?p=ID&feed=rss2` to the comments feed link, and a custom taxonomy path with the wrong parents (`/genre/wrong/child/` shows the term instead of redirecting).

Branch only (not verified against code at `acfb496`): the redirect manager (rules with a source, a match type of exact, contains, starts with, ends with or regular expression, a target, a status of 301, 302, 307, 410 or 451, a category, hits; rules run on `mc_template_redirect` at priority 1 before the built-in canonical redirects; 410 and 451 render the theme's not-found template with that status); 404 monitoring (table `not_found_logs`, logged at priority 9; a Redirect row action turns an address into a 301 rule; an automatic redirect and an email through Ignite's `Mailer`); term redirects for `?genre=` and `?taxonomy=&term=` (301); a bug fix that made a 307 or 308 go out as a 301.

Source: `front/route.rs`, `front/helpers.rs`; `docs/mc-t16c-permalink-fixes.md`, `docs/routes-extensionless-report.md`, `docs/mc-t14-frontend-crawl.md`, `docs/mc-t17b-seo-redirects.md`.

## robots.txt, sitemaps and the `.htaccess` block

At `acfb496`, `/robots.txt` serves WordPress's default text only: `User-agent: *`, `Disallow: /mc-admin/`, `Allow: /mc-admin/admin-ajax`. There are no sitemaps and no `.htaccess` editor in this commit.

Branch only (`feat/mc-seo-redirects`, not verified against code at `acfb496`):

- **Sitemaps**: `/wp-sitemap.xml` (index), `/wp-sitemap-posts-{type}-{n}.xml`, `/wp-sitemap-taxonomies-{taxonomy}-{n}.xml`, plus video and news sitemaps and the stylesheets, 2,000 addresses a page; a non-public site (`blog_public` off) answers 404.
- **robots.txt**: the saved text is served as saved, else WordPress's default plus a `Sitemap:` line when the site is public and serves sitemaps. Saving the default or nothing returns to the default.
- **`.htaccess`**: the screen's field is the managed block, written between WordPress's markers (`# BEGIN WordPress` and `# END WordPress`; every other line kept) by `SiteFiles::write_rules`, **only** when `SERVER_SOFTWARE` names Apache or LiteSpeed, the file (or, for a missing file, its folder and a non-plain permalink structure) is writable, the file is not a symlink and the markers are whole. Otherwise nothing is touched and a status line says why. The path is `MC_SITE_ROOT/.htaccess` (a fixed name), so nothing is written outside the site's folder; a `.htaccess.mc-backup` copy is kept. The default block is WordPress's `mod_rewrite_rules`.
- **Known gap**: WordPress's rules end with `RewriteRule . /index.php [L]`. Mission Control has no `index.php`, so the generated default sends everything to a file that does not exist; the owner must edit it (for example to proxy to the app) before relying on it.

Source: `crates/mission-control/src/front.rs` (`robots_txt`); `docs/mc-t17b-seo-redirects.md` (sections 3 and 4, follow-up 2).
