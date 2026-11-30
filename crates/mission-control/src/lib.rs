//! The Mission Control library entry point.
//!
//! Builds the Rocket application. The prebuilt binary and a site's own binary
//! both call it, so they run the same app.
//!
//! ```ignore
//! #[rocket::launch]
//! fn launch() -> _ {
//!     let config = mission_control_core::config::load().expect("reads the configuration");
//!     mission_control::rocket(config)
//! }
//! ```
//!
//! At ignition the app opens the database (`DATABASE_URL`), loads the active theme from the
//! themes folder (`MC_THEMES_DIR`, default `themes`; the theme is the `stylesheet` option, or
//! `default`), mounts the public site and serves each theme's built assets at
//! `/themes/{slug}/build/`. The database must already be installed: the app does not run
//! migrations. Switching the theme takes effect at the next start. The post types, taxonomies
//! and field groups made in the admin are read from the database at ignition
//! ([`Registry::load_from_db`]) and served; when their tables cannot be read (a database
//! installed before them), the error is logged and the site starts without them.
//!
//! Then the installed plugins in the plugins folder (`MC_PLUGINS_DIR`, default `plugins`) that
//! the `active_plugins` option lists are loaded and started ([`Plugins::boot`]), after the
//! stored definitions so a plugin's types override the admin's; a plugin that fails is
//! deactivated with a notice for the owner, and the site starts anyway. A missing plugins folder
//! means no plugins. A task writes the failures of plugins at run time
//! ([`Plugins::spawn_recovery`]).
//!
//! The app manages, for code that extends it: the database (`Arc<Database>`), the hook registry
//! (`Arc<Hooks>`), the shortcode registry (`Arc<Shortcodes>`, run on `the_content`, with
//! WordPress's `[caption]`), the scheduler (`Arc<Scheduler>`), the REST route registry (`Arc<RestRoutes>`), the post types the
//! REST API serves (`Arc<PostTypes>`), the taxonomies it serves (`Arc<Taxonomies>`), the
//! registry of custom post types, taxonomies and field groups (`Arc<Registry>`, which feeds
//! those two), the registered meta keys shown under `meta` (`Arc<MetaKeys>`, empty at start), the settings the
//! REST API reads and writes (`Arc<Settings>`, WordPress's core settings at start), the kses
//! limiter (`Arc<KsesLimiter>`), the uploads' storage (`Arc<dyn Storage>`, on the local disk in
//! the uploads folder, `MC_UPLOADS_DIR`), the image size registry (`Arc<ImageSizes>`, WordPress's
//! default sizes), the plugins (`Arc<Plugins>`) and the front end (`Arc<Frontend>`). The scheduler's loop starts at liftoff,
//! once the server listens, and runs due events every minute: scheduled posts, and the daily
//! deletion of auto-drafts older than 7 days.
//!
//! The REST API serves discovery at `/mc-json/` and `/?rest_route=/`, posts, pages and every
//! post type in [`PostTypes`] at `/mc-json/mc/v2/{rest_base}`, categories, tags and every
//! taxonomy in [`Taxonomies`] the same way, users at `/mc-json/mc/v2/users` (reads only),
//! media at `/mc-json/mc/v2/media`, the content model at `/mc-json/mc/v2/types`, `/taxonomies`
//! and `/statuses`, search at `/mc-json/mc/v2/search`, and the settings (administrators only) at
//! `/mc-json/mc/v2/settings`. Code that registers a post type, taxonomy or setting after the app
//! is built registers the routes again (`register_routes`), so discovery lists them. Uploads are served at `/mc-content/uploads/`, as data
//! (`nosniff`, a sandbox policy, the stored type). REST clients sign in with
//! application passwords; routes take the [`RestAuth`] or [`RestUser`] guard for the current
//! user, whose roles come from the [`UserRoles`] provider given in [`AppOptions`], by default
//! Ignite's roles ([`IgniteUserRoles`], Ruling R121).
//!
//! The admin is Ignite's panel at [`ADMIN_PATH`] (`/mc-admin`), with the screens of every post
//! type the admin shows, on MySQL, MariaDB, PostgreSQL and SQLite. Ignite reads `DATABASE_URL` and `IGNITE_SECRET_KEY` from the
//! environment (and `.env`), so they must be the configuration's. The media library is the
//! `attachment` screen at `/mc-admin/attachment`, with an upload page, and the editor's Add Media
//! picker uploads and lists through `/mc-admin/async-upload` and `/mc-admin/admin-ajax`
//! with the admin session. WordPress's settings screens are at `/mc-admin/options-general` and
//! the others, and the menus at `/mc-admin/nav-menus` (administrators only). The Media settings'
//! image sizes are read into the size registry at ignition, on every database. See the `admin`
//! module's documentation in the source for what is mounted and who may use it.
//!
//! The admin's rich text fields, the post content included, use WordPress's classic editor:
//! TinyMCE 7 (GPL-2.0-or-later), with the Visual and Text tabs and the Add Media button. Its
//! files are compiled into the binary and served at [`INCLUDES_PATH`]
//! (`/mc-includes/js/editor.js`, the picker `/mc-includes/js/media.js`,
//! `/mc-includes/js/tinymce/...`), with the version [`editor_version`] in each URL. The
//! Mission Control favicon is also served at `/favicon.ico`.
//!
//! On an installed site (the `siteurl` option is set), the installer's path
//! `/mc-admin/install` answers WordPress's "Already Installed" page, ahead of the admin.

mod admin;
mod editor;
mod front;
mod hooks;
mod installed;
pub mod mail;
mod notices;
mod rest;
mod uploads;

pub use admin::ADMIN_PATH;
pub use editor::{INCLUDES_PATH, TINYMCE_VERSION, editor_script_url, editor_version};
pub use rest::auth::{RestAuth, RestUser};

use std::sync::Arc;
use std::time::Duration;

use admin::AdminMode;
use mission_control_core::admin::apply_media_sizes;
use mission_control_core::bundle::{self, Bundle};
use mission_control_core::config::Config;
use mission_control_core::content::{
    Shortcodes, register_delete_auto_drafts, register_publish_future_post,
    schedule_auto_draft_deletion,
};
use mission_control_core::front::{Frontend, load_active_theme};
use mission_control_core::hooks::Hooks;
use mission_control_core::media::{ImageSizes, LocalStorage, Storage};
use mission_control_core::plugins::{PluginLimits, Plugins};
use mission_control_core::rest::meta::MetaKeys;
use mission_control_core::rest::posts::PostTypes;
use mission_control_core::rest::settings::Settings;
use mission_control_core::rest::terms::Taxonomies;
use mission_control_core::rest::{KsesLimiter, RestRoutes};
use mission_control_core::scheduler::Scheduler;
use mission_control_core::seo::robots::SiteFiles;
use mission_control_core::types::{Definition, Origin, Registry};
use mission_control_core::users::{IgniteUserRoles, UserRoles};
use orbit_orm::Database;
use rocket::fairing::AdHoc;
use rocket::fs::{FileServer, Options};
use rocket::{Build, Rocket};

/// How often the scheduler looks for due events, as Laravel's scheduler and WP-Cron's minimum.
const SCHEDULER_INTERVAL: Duration = Duration::from_secs(60);

/// The smallest `file` and `data-form` body limits the app runs with, so the profile picture
/// form (Ignite's `POST /mc-admin/profile/avatar`, a multipart form) reaches Ignite with a
/// picture larger than the 1 MB it keeps, and Ignite answers on the profile with its message
/// ("Choose a PNG, JPEG or WebP picture of up to 1 MB."), where Rocket's default 1 MiB `file`
/// limit answered a bare 413. A larger limit set in Rocket's configuration (`ROCKET_LIMITS`,
/// `Rocket.toml`) is kept; a body above the limit gets the admin's 413 page with the message.
pub const PROFILE_PICTURE_BODY_LIMIT: u64 = 10 * 1024 * 1024;

/// Rocket's configuration, with the `file` and `data-form` limits raised to at least
/// [`PROFILE_PICTURE_BODY_LIMIT`].
fn figment() -> rocket::figment::Figment {
    use rocket::data::{Limits, ToByteUnit};
    let figment = rocket::Config::figment();
    let limits: Limits = figment.extract_inner("limits").unwrap_or_default();
    let at_least = |name: &str, default: u64| {
        let current = limits.get(name).map_or(default, |limit| limit.as_u64());
        current.max(PROFILE_PICTURE_BODY_LIMIT).bytes()
    };
    let file = at_least("file", Limits::FILE.as_u64());
    let data_form = at_least("data-form", Limits::DATA_FORM.as_u64());
    figment.merge((
        "limits",
        limits.limit("file", file).limit("data-form", data_form),
    ))
}

/// The rank of the public site's catch-all route. Higher than [`ASSET_RANK`], so a theme's
/// built file is served before the site looks the path up.
const FRONT_RANK: isize = 20;

/// The rank of the REST routes that answer a family of paths (`/mc-json/<path..>`, the
/// `rest_route` query). Below [`FRONT_RANK`], above every route with a path of its own.
const REST_RANK: isize = 5;

/// The rank of a theme's built assets. A missing file forwards to the public site, which
/// answers with the theme's 404.
const ASSET_RANK: isize = 10;

/// What a site's own binary, or a test, can give the app besides its configuration.
#[derive(Default, Clone)]
pub struct AppOptions {
    /// A database the caller has opened already, such as a test database. `None` opens the one
    /// at `config.database_url`.
    ///
    /// The admin's panel (Ignite) opens its own connection from `DATABASE_URL` in the
    /// environment (or `.env`), not from this value: it is mounted only when that is
    /// `config.database_url`, which must then name this same database. Otherwise `/mc-admin`
    /// answers a 503 page and the log says why.
    pub database: Option<Arc<Database>>,
    /// Where signed-in users' roles come from, for the REST API and the admin. `None` reads
    /// them from Ignite's role tables ([`IgniteUserRoles`], Ruling R121).
    pub user_roles: Option<Arc<dyn UserRoles>>,
    /// How many kses filters the REST API runs at once, each on a blocking thread. `None` is
    /// [`KsesLimiter::DEFAULT_CONCURRENCY`].
    pub kses_concurrency: Option<usize>,
    /// Post types, taxonomies and field groups defined in the site's code, as Poet and ACF
    /// Composer define them in a theme (design 5.3): made with the builders of
    /// `mission_control_core::types::code`, whose `build` marks them [`Origin::Code`]. They are
    /// registered at every start, after the admin's stored ones, which they override (ACF's
    /// local JSON rule), and the admin's managers list them locked, as "Defined in code".
    pub definitions: Vec<Definition>,
    /// Sends the email of a new 404 address (SEO > Redirect tools). `None` uses Emailit when
    /// `EMAILIT_API_KEY` and `IGNITE_MAIL_FROM` are set, and sends nothing otherwise.
    pub mailer: Option<Arc<dyn ignite_panel::Mailer>>,
    /// The site's folder and web server, for the `.htaccess` editor (SEO > robots.txt and
    /// .htaccess). `None` is the folder named by `MC_SITE_ROOT` (else the working directory) and
    /// the web server named by `SERVER_SOFTWARE`.
    pub site_files: Option<SiteFiles>,
    /// The bundled themes and plugins (the binary's own folders), restored at start-up when the
    /// install is missing them, except those the owner deleted (see `mission_control_core::bundle`).
    /// `None` restores nothing.
    pub bundled: Option<Bundle>,
}

/// The Mission Control app for `config`. The database at `config.database_url` is opened at
/// ignition; ignition fails when it cannot be reached or no theme can be loaded.
pub fn rocket(config: Config) -> Rocket<Build> {
    rocket_with_options(config, AppOptions::default())
}

/// The Mission Control app on a database the caller has opened already, such as a test
/// database. `config.database_url` is not read.
pub fn rocket_with_database(config: Config, db: Arc<Database>) -> Rocket<Build> {
    rocket_with_options(
        config,
        AppOptions {
            database: Some(db),
            ..AppOptions::default()
        },
    )
}

/// The Mission Control app for `config` with `options`: a database opened already, a provider
/// of users' roles.
pub fn rocket_with_options(config: Config, options: AppOptions) -> Rocket<Build> {
    let AppOptions {
        database: db,
        user_roles,
        kses_concurrency,
        definitions,
        mailer,
        site_files,
        bundled,
    } = options;
    // Design 5.7: theme templates are capped in size and render work. Propel's defaults: a
    // template of at most 1 MiB, and a budget of 100,000 loop iterations and template entries
    // per render. Set once for the process, before any theme renders.
    propel_runtime::set_limits(propel_runtime::Limits::default());

    let hooks = Arc::new(Hooks::new());
    let shortcodes = Arc::new(Shortcodes::new());
    shortcodes.register_the_content(&hooks);
    // WordPress's default `[caption]` (Ruling R134).
    shortcodes.register_core_shortcodes();
    let rest_routes = Arc::new(RestRoutes::new());
    let post_types = Arc::new(PostTypes::new());
    post_types.register_routes(&rest_routes);
    let meta_keys = Arc::new(MetaKeys::new());
    let taxonomies = Arc::new(Taxonomies::new());
    taxonomies.register_routes(&rest_routes);
    mission_control_core::rest::users::register_routes(&rest_routes);
    mission_control_core::rest::media::register_routes(&rest_routes);
    mission_control_core::rest::meta_routes::register_routes(&rest_routes);
    mission_control_core::rest::search::register_routes(&rest_routes, &post_types, &taxonomies);
    let registry = Arc::new(Registry::new(
        Arc::clone(&post_types),
        Arc::clone(&taxonomies),
    ));
    let settings = Arc::new(Settings::new());
    settings.register_routes(&rest_routes);
    let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(config.uploads_dir.clone()));
    let image_sizes = Arc::new(ImageSizes::new());
    let upload_settings = rest::media::UploadSettings {
        max_bytes: config.upload_max_bytes,
    };
    let kses = Arc::new(KsesLimiter::new(
        kses_concurrency.unwrap_or(KsesLimiter::DEFAULT_CONCURRENCY),
    ));
    let auth = rest::auth::AuthSettings {
        environment: config.environment,
        trusted_proxies: config.trusted_proxies.clone(),
        user_roles: user_roles.unwrap_or_else(|| Arc::new(IgniteUserRoles)),
    };

    let types = Types {
        registry: Arc::clone(&registry),
        rest_routes: Arc::clone(&rest_routes),
        code: definitions,
    };
    rocket::custom(figment())
        .manage(Arc::clone(&hooks))
        .manage(site_files.unwrap_or_else(SiteFiles::from_environment))
        .manage(shortcodes)
        .manage(rest_routes)
        .manage(post_types)
        .manage(taxonomies)
        .manage(registry)
        .manage(meta_keys)
        .manage(settings)
        .manage(kses)
        .manage(auth)
        .manage(storage)
        .manage(image_sizes)
        .manage(upload_settings)
        .mount("/", rest::routes(REST_RANK))
        .mount("/", uploads::routes())
        .mount("/", editor::routes())
        .mount("/", rest::auth::refused_routes())
        .register("/mc-json", rest::auth::catchers(&rest::auth::CATCHER_CODES))
        .register("/", rest::auth::catchers(&[403]))
        .attach(rest::auth::RestAuthFairing)
        .attach(hooks::RequestHooks::default())
        .attach(AdHoc::try_on_ignite("Mission Control", move |rocket| {
            ignite(rocket, config, db, hooks, types, mailer, bundled)
        }))
        .attach(AdHoc::on_liftoff("Mission Control scheduler", |rocket| {
            Box::pin(async move {
                if let Some(scheduler) = rocket.state::<Arc<Scheduler>>() {
                    let scheduler = Arc::clone(scheduler);
                    rocket::tokio::spawn(async move { scheduler.run(SCHEDULER_INTERVAL).await });
                }
            })
        }))
}

/// The type registry, the route registry it registers the stored types' routes on, and the
/// definitions of the site's code.
struct Types {
    registry: Arc<Registry>,
    rest_routes: Arc<RestRoutes>,
    code: Vec<Definition>,
}

impl Types {
    /// Loads the admin's post types, taxonomies and field groups from `db` into the registry,
    /// which registers them on the REST registries, and lists their routes in discovery. A
    /// table that cannot be read is logged, and the site starts without them; a stored
    /// definition that does not read is logged and skipped by the registry.
    async fn load(&self, db: &Database) {
        match self.registry.load_from_db(db).await {
            Ok(loaded) => log::debug!("Loaded {loaded} stored type definitions"),
            Err(e) => {
                log::error!(
                    "The stored post types, taxonomies and field groups were not loaded: {e}"
                );
                return;
            }
        }
        self.register_routes();
    }

    /// Registers the definitions of the site's code ([`AppOptions::definitions`]); one the
    /// registry refuses (invalid, or not marked [`Origin::Code`]) is logged and left out.
    fn register_code(&self) {
        for def in &self.code {
            if !matches!(def.origin(), Origin::Code) {
                log::error!(
                    "The definition `{}` given in the site's code is not marked as code (build it \
                     with `mission_control_core::types::code`): it was not registered",
                    def.key()
                );
                continue;
            }
            if let Err(e) = self.registry.register(def.clone()) {
                log::error!(
                    "The definition `{}` of the site's code was not registered: {e}",
                    def.key()
                );
            }
        }
    }

    /// Lists the routes of every registered post type and taxonomy in discovery: after the
    /// stored definitions load, and again after the plugins have registered theirs.
    fn register_routes(&self) {
        let (post_types, taxonomies) = (self.registry.post_types(), self.registry.taxonomies());
        post_types.register_routes(&self.rest_routes);
        taxonomies.register_routes(&self.rest_routes);
        mission_control_core::rest::search::register_routes(
            &self.rest_routes,
            post_types,
            taxonomies,
        );
    }
}

/// Keeps the saved front theme (the `stylesheet` option) in step with the theme that loaded.
///
/// When the saved theme could not be loaded, [`load_active_theme`] serves the default theme. As
/// WordPress's `validate_current_theme` does, the saved theme is then switched to the default, so
/// the Themes screen and the front end agree. A saved theme that loads is never changed.
async fn keep_saved_theme_usable(db: &Database, theme: &mission_control_core::theme::Theme) {
    let saved = match mission_control_core::admin::active_theme_slug(db).await {
        Ok(saved) => saved,
        Err(e) => {
            log::error!("The saved theme could not be read: {e}");
            return;
        }
    };
    if saved == theme.slug() {
        return;
    }
    log::warn!(
        "The saved theme `{saved}` is not usable, so the `{}` theme is used and saved as the \
         site's theme.",
        theme.slug()
    );
    if let Err(e) = mission_control_core::content::set_option(
        db,
        "stylesheet",
        &serde_json::json!(theme.slug()),
    )
    .await
    {
        log::error!(
            "The site's theme could not be saved as `{}`: {e}",
            theme.slug()
        );
    }
}

/// Opens the database, loads the stored type definitions and the active theme, and mounts the
/// public site. The result is what `AdHoc::try_on_ignite` takes: the app to go on with, or back
/// on failure.
#[allow(clippy::result_large_err)]
async fn ignite(
    rocket: Rocket<Build>,
    config: Config,
    db: Option<Arc<Database>>,
    hooks: Arc<Hooks>,
    types: Types,
    mailer: Option<Arc<dyn ignite_panel::Mailer>>,
    bundled: Option<Bundle>,
) -> Result<Rocket<Build>, Rocket<Build>> {
    let db = match db {
        Some(db) => db,
        None => match Database::connect(&config.database_url).await {
            Ok(db) => Arc::new(db),
            Err(e) => {
                // Orbit's error names the driver at most, never the URL, which holds the
                // password.
                log::error!("Could not open the database in DATABASE_URL: {e}");
                return Err(rocket);
            }
        },
    };
    // The bundled themes and plugins the install is missing, before the front end loads its
    // theme. A failure is logged; the front end then falls back, or stops with its own error.
    if let Some(bundle) = &bundled {
        match bundle::restore(&db, &config.themes_dir, &config.plugins_dir, bundle).await {
            Ok(restored) => {
                if !restored.is_empty() {
                    log::info!("Restored the bundled items: {}.", restored.join(", "));
                }
            }
            Err(e) => log::error!("The bundled themes and plugins could not be restored: {e}"),
        }
    }
    types.load(&db).await;
    // The site's own definitions, after the stored ones, which they override.
    types.register_code();
    types.register_routes();
    let plugins = match Plugins::new(
        Arc::clone(&hooks),
        Arc::clone(&db),
        Arc::clone(&types.registry),
        &config.plugins_dir,
        PluginLimits::default(),
    ) {
        Ok(plugins) => Arc::new(plugins),
        Err(e) => {
            log::error!("The plugin host could not start: {e}");
            return Err(rocket);
        }
    };
    match plugins.boot().await {
        Ok(failed) => {
            for (slug, e) in failed {
                log::error!("The plugin `{slug}` was deactivated at start: {e}");
            }
        }
        Err(e) => log::error!("The plugins did not all start: {e}"),
    }
    let rocket = rocket.manage(Arc::clone(&plugins));
    // Plugins register post types and taxonomies in `init`, so discovery lists them too.
    types.register_routes();
    plugins.spawn_recovery();
    let theme = match load_active_theme(&db, &config.themes_dir).await {
        Ok(theme) => theme,
        Err(e) => {
            log::error!(
                "No theme could be loaded from `{}`: {e}",
                config.themes_dir.display()
            );
            return Err(rocket);
        }
    };
    keep_saved_theme_usable(&db, &theme).await;
    // The admin, with the stored and the plugins' post types. Ignite registers its own 401 and
    // 500 catchers at `/`; without the panel, the REST catchers take those too.
    // The Media settings' sizes (Task 6.5), on every database: uploads are resized to them.
    let image_sizes = rocket.state::<Arc<ImageSizes>>().cloned();
    if let Some(sizes) = &image_sizes
        && let Err(e) = apply_media_sizes(&db, sizes).await
    {
        log::error!("The Media settings' image sizes could not be read: {e}");
    }
    let admin_mode = admin::admin_mode(&config, &db);
    // The installer's path on an installed site: WordPress's "Already Installed" page, ahead of
    // the admin's routes and its 503 page.
    let rocket = rocket.mount("/", installed::routes(admin_mode == AdminMode::Panel));
    let rocket = match admin_mode {
        AdminMode::Panel => {
            admin::mount_panel(
                rocket,
                &db,
                Arc::clone(&types.registry),
                &theme,
                &config.themes_dir,
                image_sizes,
                Arc::clone(&plugins),
            )
            .await
        }
        AdminMode::Unavailable(reason) => rocket
            .register("/", rest::auth::catchers(&[401, 500]))
            .mount("/", admin::unavailable_routes(reason)),
    };

    let scheduler = Arc::new(Scheduler::new(Arc::clone(&db), Arc::clone(&hooks)));
    register_publish_future_post(&scheduler);
    // WordPress's daily `wp_scheduled_auto_draft_delete` (Ruling R125).
    register_delete_auto_drafts(&scheduler);
    if let Err(e) = schedule_auto_draft_deletion(&scheduler).await {
        log::error!("The daily deletion of old auto-drafts was not scheduled: {e}");
    }
    // The daily PageSpeed re-tests (SEO > PageSpeed), when the setting is on.
    mission_control_core::seo::pagespeed::register(
        &scheduler,
        std::env::var("IGNITE_SECRET_KEY").unwrap_or_default(),
    );
    if let Err(e) = mission_control_core::seo::pagespeed::schedule(&scheduler).await {
        log::error!("The PageSpeed re-tests were not scheduled: {e}");
    }
    // The site audit's steps (SEO > Site audit): they run only while a scan runs.
    mission_control_core::seo::audit::register(&scheduler);
    mission_control_core::seo::alerts::register(
        std::sync::Arc::clone(scheduler.hooks()),
        std::sync::Arc::clone(scheduler.database()),
    );
    if let Err(e) = mission_control_core::seo::audit::schedule(&scheduler).await {
        log::error!("The site audit steps were not scheduled: {e}");
    }
    // The broken link checker's batches (SEO > Broken links): they run only while the setting is on.
    mission_control_core::seo::broken_links::register(&scheduler);
    if let Err(e) = mission_control_core::seo::broken_links::schedule(&scheduler).await {
        log::error!("The broken link check was not scheduled: {e}");
    }
    // The daily PRO licence check (SEO > PRO licence), while a key and an endpoint are saved.
    mission_control_core::seo::licence::register(
        &scheduler,
        std::env::var("IGNITE_SECRET_KEY").unwrap_or_default(),
    );
    if let Err(e) = mission_control_core::seo::licence::schedule(&scheduler).await {
        log::error!("The PRO licence check was not scheduled: {e}");
    }
    // The daily keyword rank check (SEO > Insights), while the licence is valid and the tracker is set up.
    mission_control_core::seo::insights::register(
        &scheduler,
        std::env::var("IGNITE_SECRET_KEY").unwrap_or_default(),
    );
    if let Err(e) = mission_control_core::seo::insights::schedule(&scheduler).await {
        log::error!("The SEO rank check was not scheduled: {e}");
    }

    let frontend =
        Frontend::new(Arc::clone(&db), hooks, theme).with_registry(Arc::clone(&types.registry));
    let frontend = match notices::notifier(mailer) {
        Some(notifier) => frontend.with_notifier(notifier),
        None => frontend,
    };
    let mut rocket = rocket.mount("/", front::routes(FRONT_RANK));
    // The built assets of every installed theme, not only the active one's: a theme preview
    // shows another theme, which needs its own styles and scripts.
    let mut asset_dirs: std::collections::BTreeMap<String, std::path::PathBuf> =
        frontend.asset_dirs().into_iter().collect();
    for installed in mission_control_core::admin::installed_themes(&config.themes_dir) {
        for (prefix, dir) in mission_control_core::front::theme_asset_dirs(&installed) {
            asset_dirs.entry(prefix).or_insert(dir);
        }
    }
    for (prefix, dir) in asset_dirs {
        // `Missing`: a theme that has not been built has no folder yet. Dot files and index
        // pages are not served.
        rocket = rocket.mount(
            prefix,
            FileServer::new(dir, Options::Missing).rank(ASSET_RANK),
        );
    }
    Ok(rocket
        .manage(front::ThemesDir(config.themes_dir.clone()))
        .manage(db)
        .manage(scheduler)
        .manage(Arc::new(frontend)))
}
