# 1. Getting started

Install Mission Control, run the installer, configure `.env`, run the site locally, and find the admin and the front end.

Source commit: `acfb496`. Each section names the file it was taken from. A claim that could not be checked is marked "not verified".

Which rules apply: developer-facing names follow Laravel and Filament conventions (the `.env` file, `artisan`-style console, `Restart=always`); user-facing behaviour (the installer's steps, roles, screens) follows WordPress.

## What Mission Control is

A WordPress-compatible CMS written in Rust, on Rocket, with Propel (templates), Ignite (admin panel) and Orbit (ORM). Crates:

| Crate | Role |
| --- | --- |
| `mission-control` | The library entry point; builds the Rocket application for the prebuilt binary and for a site's own binary. |
| `mission-control-core` | Content, users, hooks, REST, themes, plugins and configuration, with no Rocket types. |
| `mission-control-app` | The prebuilt binary `mission-control-app`: adds setup mode and restart. |
| `mission-control-testing` | Test helpers (SQLite and MariaDB test databases). |

Source: `README.md` (Crates).

## Install

There are two supported ways to run the prebuilt binary. Both start in setup mode when there is no `.env`.

| Way | Steps |
| --- | --- |
| systemd | Install `mission-control-app` root-owned at `/usr/local/bin/`, copy `themes/` into the install folder, install `deploy/mission-control.service` (`Restart=always`, `RestartSec=2`, runs as the `mission-control` user). The steps are in the unit file's header. |
| Docker | `docker build -t mission-control .`, then `docker run -d --restart unless-stopped -p 8000:8000 -v mission-control-data:/data mission-control`, or `docker compose -f deploy/docker-compose.yml up -d`. `/data` is the install folder (`.env`, `database.sqlite`, `uploads/`, `themes/`); the default theme is copied there on first start. |

Notes from the README:

- Setup mode is open to the first visitor. Finish setup right after the first start, or publish the port on loopback only until then (`-p 127.0.0.1:8000:8000`).
- The restart after setup needs a policy that covers a clean exit: `Restart=always` for systemd, `--restart unless-stopped` or `always` for Docker.
- Started by hand, the binary replaces itself (`exec`). Under systemd or a container it exits with status 0 so the supervisor starts it again. `MC_RESTART=exec` or `MC_RESTART=exit` chooses explicitly.
- If `.env` is broken after setup, the restarted process stops with an error; under `Restart=always` that is a crash loop. Read the log, fix `.env`.

Source: `README.md` (Restart after setup, Deploy); `deploy/mission-control.service` (header); `crates/mission-control-app/src/main.rs`.

## The installer

A site with no `.env` (and no `DATABASE_URL` or `IGNITE_SECRET_KEY` in the environment) starts in setup mode, which serves only the installer at `/mc-admin/install` and opens no database. The steps follow WordPress's installer (WordPress's language step is not built; English only).

| Step | Address | What it does |
| --- | --- | --- |
| 1. Database | `/mc-admin/install?step=1` | SQLite (default, the file `database.sqlite` beside `.env`), MySQL, MariaDB or PostgreSQL (name, user, password, host, port). MySQL and MariaDB also take a Unix socket path (not PostgreSQL). The connection is tested before the wizard moves on. A database that already holds a site is refused ("Already Installed"). |
| 2. Site and administrator | `?step=2` | Site title, administrator username, password (typed twice), email, search engine visibility. |
| 3. Finished | | Runs Ignite's panel migrations and the core migrations, stores WordPress's installer options, creates the five roles and the administrator, creates the default category "Uncategorized" (`default_category`), stores `siteurl` last, writes `.env` (owner-only, never over an existing file), then asks for the restart into normal mode. |

Behaviour worth knowing:

- `.env` is written last. A failure before it leaves no `.env`, so the binary stays in setup mode and the wizard can be run again.
- Every form carries a random token made when the process starts (field `mc_nonce`); a POST without it is refused.
- The password is never kept in wizard state, stored in an option, logged or echoed. The email is also stored as the `admin_email` option, as WordPress does.
- Preflight checks (`mission_control_core::install::preflight`): the install folder must be writable and a folder, the port must be free, and at least 100 MiB (`MIN_FREE_BYTES`) must be free.

Source: `crates/mission-control-app/src/install/wizard.rs` (module docs), `crates/mission-control-core/src/install/preflight.rs`, `crates/mission-control-core/src/install/env_file.rs`, `docs/installer-socket-report.md`.

### The first administrator after install (console)

`mission-control-app ignite <command>` runs Ignite's command line with the site's settings, as Laravel's `artisan` does. Run it in the install folder.

```sh
mission-control-app ignite user create --email owner@example.com --name "Site Owner"
mission-control-app ignite user role add owner@example.com administrator
```

`user create` asks for the password twice without echo (or `--password-stdin`). `mission-control-app ignite` with no command lists the others. The installer already ran Ignite's migrations.

Source: `README.md` (The first administrator); `crates/mission-control-app/src/main.rs`.

## Configuration (`.env`)

Mission Control reads `.env` in the working directory and the process environment. A variable in the process environment overrides the file. Keep `DATABASE_URL` and `IGNITE_SECRET_KEY` only in git-ignored `.env` files; never commit them.

| Variable | Required | Default | Meaning |
| --- | --- | --- | --- |
| `DATABASE_URL` | yes | none | The database connection URL. A secret. Ignite reads it from the environment too, and it must be the site's database, or `/mc-admin` answers a 503 page. |
| `IGNITE_SECRET_KEY` | yes | none | Signs sessions and cookies. A secret. Base64 of at least 32 bytes (`openssl rand -base64 32`); the console checks this in release builds. |
| `MC_ENV` | no | `production` | `local`, `development`, `staging` or `production` (case-insensitive), as WordPress's `wp_get_environment_type`. Only `local` changes behaviour now: application passwords work over plain HTTP. |
| `MC_DEBUG` | no | `false` | `true`/`1` or `false`/`0`. |
| `MC_UPLOAD_MAX_BYTES` | no | `67108864` (64 MiB) | Largest accepted upload. The same limit for the admin and the REST API. |
| `MC_THEMES_DIR` | no | `themes` | Folder of installed themes, one folder per theme (WordPress's `wp-content/themes`). |
| `MC_UPLOADS_DIR` | no | `uploads` | Uploads, in `YYYY/MM` folders; served at `/mc-content/uploads/`. |
| `MC_PLUGINS_DIR` | no | `plugins` | Plugins, one folder per slug. Never served; may not be, lie inside or hold the uploads or themes folder. |
| `MC_TRUSTED_PROXIES` | no | none | Proxies whose `X-Forwarded-Proto` is believed (as Laravel's `TrustProxies`): empty, `*`, or IP addresses separated by commas. |
| `MC_RESTART` | no | detected | `exec` or `exit`: how the binary restarts after setup. |

An empty or whitespace-only `DATABASE_URL` or `IGNITE_SECRET_KEY` counts as missing. A variable set to a value that is not valid UTF-8 is an error.

Source: `crates/mission-control-core/src/config.rs` (`VARIABLES`, `load_from`), `crates/mission-control-app/src/main.rs`, `crates/mission-control-app/src/restart.rs`.

## Running locally

1. Build or run the binary in a folder that has `themes/` (the repository's `themes/` folder works). With no `.env` it starts in setup mode.
2. Open `/mc-admin/install`, finish the wizard (SQLite needs nothing else).
3. The binary restarts into normal mode.
4. To use application passwords over plain HTTP in development, add `MC_ENV=local` to `.env` and restart (see [REST API](06-rest-api.md)).

Rocket's listen address and port come from Rocket's own configuration (`ROCKET_ADDRESS`, `ROCKET_PORT`); the Docker image listens on `0.0.0.0:8000`.

Source: `README.md` (Deploy). The exact `cargo` command for a development run is not documented in the repository: not verified.

## Addresses

| Address | What |
| --- | --- |
| `/` | The front end, rendered with the active theme. |
| `/mc-admin` | The admin (Ignite's panel). Sign in at `/mc-admin/login`. |
| `/mc-admin/install` | The installer (setup mode only). |
| `/mc-json/` | The REST API root (there is no `/wp-json`). See [REST API](06-rest-api.md). |
| `/up` | Ignite's health check. |
| `/robots.txt` | The default WordPress text: `Disallow: /mc-admin/` and `Allow: /mc-admin/admin-ajax`. |
| `/mc-content/uploads/` | Uploaded files. |
| `/mc-includes/` | Files compiled into the binary (the editor script and TinyMCE under `/mc-includes/js/`, Dashicons under `/mc-includes/css/`, images). |
| `/themes/<slug>/build/` | A theme's built assets (`public/build`). |

Old `.php` admin addresses were removed; the five removed addresses answer 303 to the login page when signed out.

Source: `README.md` (Admin), `crates/mission-control/src/front.rs`, `crates/mission-control/src/editor.rs`, `docs/mc-t14-frontend-crawl.md`, `docs/routes-extensionless-report.md`.

## The front end

The front end resolves a URL as WordPress's rewrite rules and `WP_Query` do, picks a template from the theme by the template hierarchy, and renders it with Propel. Only published content resolves for a visitor. See [Themes](02-themes.md), [Template tags](03-template-tags.md) and [Permalinks](09-permalinks-and-feeds.md).

Source: `crates/mission-control-core/src/front/route.rs`, `front/render.rs`.
