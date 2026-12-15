//! The admin: Ignite's panel at `/mc-admin` (Rulings R114 to R122).
//!
//! # When it is mounted
//!
//! Ignite 0.7 runs its sign-in, session and user queries on MySQL, MariaDB, PostgreSQL and
//! SQLite, so the panel is mounted on whichever of them the site uses. Ignite reads
//! its database from `DATABASE_URL` in the environment (after loading `.env`), not from the
//! app's configuration, so the panel is mounted only when that is the configuration's database
//! too; a site's own binary that builds its [`Config`] in code must set `DATABASE_URL` to the
//! same URL. Otherwise `/mc-admin` and every path under it answer a plain 503 page saying why,
//! and the rest of the site and the REST API run as before.
//!
//! # What is mounted
//!
//! - Ignite's panel ([`Ignite`]), with its sign-in, dashboard and profile. Its signing key is
//!   `IGNITE_SECRET_KEY`, which Ignite also reads from the environment. Its brand is Mission
//!   Control's, through Ignite's brand options (as Filament's panel `brandName`, `brandLogo`,
//!   `brandLogoHeight`, `darkModeBrandLogo` and `favicon`): the logo shows in place of the name,
//!   which is its alternative text, with its light-on-dark variant in dark mode, and the favicon
//!   replaces Ignite's; the images are served under
//!   `/mc-includes/images/` (see [`crate::editor`]). The options are compiled into Ignite's
//!   views, so they hold in a release build too.
//! - The sidebar in WordPress's admin menu order: the dashboard, then the
//!   `Content` group (Posts, Media, Pages, then the custom post types), then the `Site` group
//!   (Menus, then the settings screens), each entry at its WordPress `menu_position` and with
//!   its Ignite icon name (see `mission_control_core::admin::navigation`). Each admin theme maps
//!   the name to its own icon: the Ignite theme (the default) to Tabler, and the WordPress theme
//!   ([`wordpress_theme`]) to Dashicons. WordPress's Dashicons stylesheet is served at
//!   `/mc-includes/css/dashicons.css` with its fonts (see [`crate::editor`]), and only the
//!   WordPress theme loads it.
//! - Every post type the admin shows, `post` and `page` included, as an Ignite runtime resource
//!   at `/mc-admin/<post type>` ([`PostTypeResources`], Ruling R114), with the active theme's page
//!   templates in the page form. The pages `install`, `admin-ajax` and `async-upload` are reserved (Ruling R120).
//! - Each post type's Ignite policy and user-aware queries (Task A1, see
//!   `mission_control_core::admin::posts`): the list and New need the type's `edit_posts`, a
//!   post's form and save `edit_post` (never on a post in the trash), the list's trash row
//!   actions (Trash, Restore, Delete Permanently) and Ignite's Delete (in the trash only)
//!   `delete_post`; authors and contributors see and edit their own posts, as WordPress lets
//!   them. Ignite answers a refusal with 403 and a post outside the user's list with 404.
//! - A fairing before Ignite's routes (Ruling R115, narrowed by Task A1): on a post type it
//!   checks the New screen and its save (Ignite's create) with the type's `edit_posts`, with
//!   WordPress's 403 messages ([`authorize_post_screen`]), and answers the form and the save of
//!   a post in the trash with `post`'s 409 message; on the media library it checks every
//!   screen (`upload_files`, then `edit_post` or `delete_post` on the attachment), and refuses
//!   Ignite's create, as files are uploaded. A visitor is let through, and Ignite sends
//!   them to its sign-in page. Ignite's own pages are not touched.
//!   It fails closed: a post type whose Ignite resource this app did not register (another app
//!   in the process holds it, or code took the slug first) answers 503, logged; and when this
//!   app cannot register `post` or `page`, it serves no post type screens at all.
//! - The New screen of a post type: a new post gets no id until it is saved (the owner's rule;
//!   WordPress's `post-new` creates an `auto-draft` with an id when the screen opens).
//!   `GET /mc-admin/<post type>/new` is Ignite's create form, with no record, and creates
//!   nothing. It posts to `POST /mc-admin/<post type>` (Ignite's create), whose save creates the
//!   post; Ignite then sends the browser (303) to the new post's edit form,
//!   `/mc-admin/<post type>/<id>/edit`, as WordPress does after the first save (every screen
//!   sets Ignite's `RedirectAfter::Edit`, see `mission_control_core::admin::stay_on_edit`).
//!   Auto-drafts made by the earlier New screen are deleted after
//!   7 days by a daily scheduler event (Ruling R125).
//!
//! - The classic editor for the rich text fields (Task 6.3): the editor script at
//!   [`editor_script_url`] is registered with Ignite, whose forms then load it.
//! - The media library (Task 6.4, Rulings R127 to R129, see the `media` submodule): the screen of
//!   `attachment` at `/mc-admin/attachment`, authorized by the same fairing with
//!   `upload_files` (`upload`, `media-new`), and `edit_post` or `delete_post` on the
//!   attachment (`map_meta_cap`: an author edits and deletes their own files); its upload
//!   page at `/mc-admin/attachment/new`; the picker's endpoints `/mc-admin/async-upload`
//!   and `/mc-admin/admin-ajax`; and the
//!   media library of Ignite's Image, File and Gallery fields.
//!
//! - The settings screens (Task 6.5, Ruling R132): General, Writing, Reading, Discussion, Media,
//!   Permalinks and Privacy at `/mc-admin/options-general` and the others, each an Ignite runtime
//!   resource with one record ([`SettingsScreen`]). The list address answers with a redirect
//!   (303) to the record's edit form, `/mc-admin/<screen>/1/edit`. The fairing checks
//!   `manage_options` (`manage_privacy_options` for Privacy) and refuses New, Ignite's create
//!   and Delete with WordPress's message for a page it does not have.
//! - The Menus screen (Task 6.5, Ruling R133) at `/mc-admin/nav-menus`: the `nav_menu` terms,
//!   their theme locations and their items; the fairing checks `edit_theme_options`. Its forms
//!   get WordPress's menu builder (the `menus` submodule).
//! - The Categories and Tags screens (WordPress's Posts > Categories and Posts > Tags) at
//!   `/mc-admin/category` and `/mc-admin/post_tag` (see `mission_control_core::admin::terms`):
//!   their policy checks the taxonomy's `manage_terms`, `edit_terms`, `edit_term` and
//!   `delete_term`, so the default category is never deleted. A term slug another registration
//!   holds answers 503 (fail closed).
//!
//! - The Users screens (`users`, `user-new`, `user-edit`) and the Roles screen, in
//!   the Site group (see the `users` submodule), built on Ignite's. In the WordPress admin theme,
//!   the profile page is WordPress's `profile` with all its fields (the `profile`
//!   submodule); the Ignite theme keeps Ignite's.
//! - The dashboard's widgets (see `mission_control_core::admin::dashboard`): the At a Glance
//!   cards, then WordPress's At a Glance, Activity and Quick Draft boxes as Ignite's list and
//!   form widgets, in every admin theme. Quick Draft keeps its answer in its box ("Draft
//!   saved.", or the refusal with the values typed) and lists "Your Recent Drafts" (the
//!   `quick_draft` submodule).
//! - The pages' chrome (the `chrome` submodule): the top bar shows the user's display name, and
//!   a refused profile picture's message is an error notice.
//! - An address under the admin that nothing answers is Ignite's 404 page ([`NotFound`]) in the
//!   panel's layout of the user's admin theme (the menu and the top bar for a signed-in user),
//!   with "The page you are looking for could not be found." and a link to the dashboard.
//!
//! # Roles and capabilities
//!
//! WordPress's capabilities are Ignite abilities, and its five roles Ignite roles
//! (`Ignite::abilities` and `Ignite::role`, as `populate_roles` adds them, once, with
//! `mission_control_core::users`' capability lists): a role keeps the capabilities the Roles
//! screen gives it, and a user's capabilities are read from the stored roles on each request
//! (`IgniteUserRoles`). Each screen's Ignite abilities are the capabilities WordPress checks for
//! it (`ScreenCaps`): a post type's `edit_posts` and `delete_posts`, the media library's
//! `upload_files`, the Categories and Tags screens' `manage_categories`, the Menus screen's
//! `edit_theme_options`, the settings screens' `manage_options`, the Users screens' `list_users`,
//! `create_users`, `edit_users` and `delete_users`, and the Roles screen's `promote_users`. A user
//! without one sees neither the sidebar entry nor the screen (403); the fairing and each screen's
//! policy then check the finer capabilities (`edit_others_posts`, `edit_post`, ...). A role made
//! before its capabilities were stored (by the installer, or an earlier version) is given
//! WordPress's defaults at start. Errors are logged, and the site starts anyway.
//!
//! - The managers of post types, taxonomies and field groups (Task 5.7, see
//!   `mission_control_core::admin::managers`) at `/mc-admin/post-types` and the others, in the
//!   Site group above Settings, for users with `manage_options`. A save there registers the post
//!   type screens again, so a new type is in the sidebar under Content on the next page load,
//!   and grants a new type's capabilities to Administrator ([`IgniteGrants`]).
//!
//! A post type, taxonomy or field group a plugin registers or removes after the start reaches
//! the admin's screens at the next start, or at the next save in a manager. The Menus screen
//! reads its object types at start (gap M8).

use std::sync::{Arc, OnceLock};

use ignite_panel::authz::{self, AuthzError};
use ignite_panel::{AdminUser, Ignite, NavigationItem, NotFound, Role, ignite_core};
use mission_control_core::admin::managers::{CapabilityGrants, Managers};
use mission_control_core::admin::menus::{MenuObjectType, default_menu_object_types};
use mission_control_core::admin::{
    NAV_MENUS, PostScreen, Refusal, SEO_RECORD, SETTINGS_RECORD, SeoScreen, SeoServices,
    SettingsScreen, SettingsServices, TERM_SCREENS, TaxonomyScreens, attachment_post_type,
    authorize_menus_screen, authorize_post_screen, authorize_seo_screen, authorize_settings_screen,
    authorize_term_screen, may_upload, register_appearance_resources, register_nav_menus_resource,
    register_seo_resources, register_settings_resources, register_term_resources,
};
use mission_control_core::admin::{dashboard, navigation};
use mission_control_core::config::Config;
use mission_control_core::media::ImageSizes;
use mission_control_core::rest::KsesLimiter;
use mission_control_core::theme::Theme;
use mission_control_core::types::{Access, PostTypeResources, Registry};
use mission_control_core::users::{all_capabilities, default_roles, is_capability_name};
use orbit_orm::Database;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::uri::Origin;
use rocket::http::{Method, Status};
use rocket::request::{FromRequest, Outcome};
use rocket::response::Redirect;
use rocket::response::content::RawHtml;
use rocket::route::{self, Handler, Route};
use rocket::{Build, Data, Request, Rocket};

pub(crate) use locks::App;
pub(crate) use post_tools::may_preview;
pub use users::user_lifecycle;

use crate::editor::editor_script_url;
use crate::rest::auth::AuthSettings;

mod avatars;
mod chrome;
mod forms;
mod location_boxes;
mod locks;
mod mail_screen;
mod media;
mod menus;
mod plugin_surfaces;
mod plugins_screen;
mod post_tools;
mod profile;
mod quick_draft;
mod seo;
mod settings_effects;
mod theme_browser;
mod users;
mod wordpress_theme;

/// Where the admin is mounted (Ruling R120).
pub const ADMIN_PATH: &str = "/mc-admin";

/// The admin's brand name: the sidebar logo's alternative text and the end of each page title.
pub(crate) const BRAND_NAME: &str = "RocketBoost Mission Control";

/// The admin's logo, served from `assets/brand/` (see [`crate::editor`]).
pub(crate) const BRAND_LOGO: &str = "/mc-includes/images/mission-control-logo.webp";

/// The logo's light-on-dark variant, which the panel shows in dark mode (Ignite's
/// `dark_mode_brand_logo`, as Filament's `darkModeBrandLogo`), served beside the logo.
pub(crate) const BRAND_LOGO_DARK: &str = "/mc-includes/images/mission-control-logo-dark.webp";

/// The logo's height. The logo is 661x571 px; 4.3rem (69px) shows it about 80px wide, half the
/// 160 x 138 px the sidebar showed before, as the owner asked for the sign-in and the sidebar.
pub(crate) const BRAND_LOGO_HEIGHT: &str = "4.3rem";

/// The admin's favicon, served from `assets/brand/` (see [`crate::editor`]).
pub(crate) const FAVICON: &str = "/mc-includes/images/favicon-32.png";

/// The first path segment of [`ADMIN_PATH`].
const ADMIN_SEGMENT: &str = "mc-admin";

/// The pages under the admin path that are not a resource's: the installer
/// (`/mc-admin/install`, Ruling R120), the media endpoints (`/mc-admin/admin-ajax` and
/// `/mc-admin/async-upload`) and WordPress's `options.php` links (`/mc-admin/options`, the admin
/// email confirmation, Task A9). No resource may take one, so each address stays its own.
const RESERVED_SLUGS: [&str; 4] = ["install", "admin-ajax", "async-upload", "options"];

/// The internal path a refused admin request is sent to. Only answers a request the fairing
/// sent.
const REFUSED_PATH: &str = "/__mission-control/admin-refused";

/// The rank of the settings screens' list route: before Ignite's `/<slug>`, whose default rank
/// is between -12 and -1. It forwards every slug that is not a settings screen's, so Ignite's
/// routes still answer.
const SETTINGS_RANK: isize = -20;

/// The rank of the routes that answer under the admin path when the panel is not mounted:
/// before the public site's catch-all.
const UNAVAILABLE_RANK: isize = -20;

/// The settings screens and the Menus screen this app registered with Ignite, so the fairing
/// refuses (fails closed) those another registration holds.
#[derive(Debug, Default)]
pub(crate) struct AdminScreens {
    /// The slugs of the settings screens registered.
    settings: Vec<&'static str>,
    /// Whether the Menus screen is registered.
    menus: bool,
    /// The slugs of the Categories and Tags screens registered.
    terms: Vec<&'static str>,
    /// The slugs of the SEO screens registered.
    seo: Vec<&'static str>,
}

/// Whether the admin can be mounted for this site, and why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdminMode {
    /// Mount Ignite's panel.
    Panel,
    /// Answer the admin path with a 503 page.
    Unavailable(Unavailable),
}

/// Why the admin is not mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// `DATABASE_URL` in the environment, which Ignite reads, is not the configuration's
    /// database (or is not set).
    OtherDatabase,
}

impl Unavailable {
    /// What the 503 page says.
    fn message(self) -> &'static str {
        match self {
            Self::OtherDatabase => {
                "The admin could not start: its database setting (DATABASE_URL) is not the \
                 site's database. The site's owner can find the details in the server log."
            }
        }
    }
}

/// Decides whether the admin is mounted on `db`, the site's database. On every driver it
/// loads `.env` into the environment as Ignite does (variables already set win), and compares
/// `DATABASE_URL` with the configuration's.
pub(crate) fn admin_mode(config: &Config, _db: &Database) -> AdminMode {
    ignite_panel::load_env();
    match std::env::var("DATABASE_URL") {
        Ok(url) if url == config.database_url => AdminMode::Panel,
        Ok(_) => {
            log::error!(
                "The admin is not mounted: DATABASE_URL in the environment (which Ignite reads) \
                 is not the database in the configuration. Set both to the same URL."
            );
            AdminMode::Unavailable(Unavailable::OtherDatabase)
        }
        Err(_) => {
            log::error!(
                "The admin is not mounted: Ignite reads its database from DATABASE_URL, which is \
                 not set in the environment or in .env."
            );
            AdminMode::Unavailable(Unavailable::OtherDatabase)
        }
    }
}

/// Mounts Ignite's panel at [`ADMIN_PATH`] with the post types of `registry` and the active
/// theme's `page_templates`, and the admin's authorization; see the [module](self).
///
/// # Panics
///
/// As [`Ignite::new`] does on a configuration error: an `IGNITE_TRUSTED_PROXIES` or
/// `IGNITE_APP_URL` that is not valid, or no valid `IGNITE_SECRET_KEY` in a release build.
pub(crate) async fn mount_panel(
    rocket: Rocket<Build>,
    db: &Arc<Database>,
    registry: Arc<Registry>,
    theme: &Theme,
    themes_dir: &std::path::Path,
    image_sizes: Option<Arc<ImageSizes>>,
    plugins: Arc<mission_control_core::plugins::Plugins>,
) -> Rocket<Build> {
    // The WordPress theme is registered before the panel is built, so a user can choose it.
    wordpress_theme::register();
    // Users' pictures are images of the media library (the `avatars` submodule).
    let user_roles = rocket.state::<AuthSettings>().map_or_else(
        || Arc::new(mission_control_core::users::IgniteUserRoles) as Arc<_>,
        |auth| Arc::clone(&auth.user_roles),
    );
    match (
        rocket.state::<Arc<dyn mission_control_core::media::Storage>>(),
        rocket.state::<Arc<ImageSizes>>(),
        rocket.state::<crate::rest::media::UploadSettings>(),
    ) {
        (Some(storage), Some(sizes), Some(uploads)) => avatars::install(avatars::AvatarStore {
            storage: Arc::clone(storage),
            sizes: Arc::clone(sizes),
            max_bytes: uploads.max_bytes,
            user_roles: Arc::clone(&user_roles),
        }),
        _ => log::error!("Users' pictures are off: the uploads' storage is missing"),
    }
    // `mc_user_register` and `mc_profile_update` run from the Users screen and the profile.
    let user_hooks = rocket
        .state::<Arc<mission_control_core::hooks::Hooks>>()
        .cloned();
    // Ignite first: it reserves its own pages' slugs (`login`, `profile`, ...) before a post type
    // can take one; such a type is then refused below instead of stopping the panel.
    let mut panel = users::user_lifecycle(Ignite::new())
        .mount(ADMIN_PATH)
        .brand_name(BRAND_NAME)
        // The panel's mail (the password reset) goes through the app's one mail function.
        .mailer(crate::mail::MailerBridge::new(
            rocket
                .state::<Arc<mission_control_core::hooks::Hooks>>()
                .cloned()
                .unwrap_or_default(),
            Arc::clone(db),
        ))
        .brand_logo(BRAND_LOGO)
        .dark_mode_brand_logo(BRAND_LOGO_DARK)
        .brand_logo_height(BRAND_LOGO_HEIGHT)
        .favicon(FAVICON)
        // The admin's 404 page, in the panel's layout in each admin theme (Laravel's
        // `errors/404.blade`), for an address under the admin that nothing answers.
        .not_found(
            NotFound::make()
                .message(chrome::NOT_FOUND_MESSAGE)
                .link_label(chrome::NOT_FOUND_LINK),
        )
        .navigation_groups(navigation::GROUPS)
        // WordPress's Settings menu: a label-only entry in Site, after Menus, that opens its
        // first screen (General) and lists the seven settings screens under it.
        .navigation_items([
            // WordPress's Appearance menu: a label-only entry in Site that opens its first
            // screen (Themes) and lists Themes, Widgets and Menus under it, in that order.
            NavigationItem::make(navigation::APPEARANCE_PARENT)
                .group(navigation::SITE)
                .sort(navigation::APPEARANCE)
                .icon(navigation::APPEARANCE_ICON),
            NavigationItem::make(navigation::SETTINGS_PARENT)
                .group(navigation::SITE)
                .sort(navigation::SETTINGS)
                .icon(navigation::SETTINGS_ICON),
            // The SEO entry: label-only, after Settings, with the SEO screens under it.
            NavigationItem::make(navigation::SEO_PARENT)
                .group(navigation::SITE)
                .sort(navigation::SEO)
                .icon(navigation::SEO_ICON),
        ])
        // WordPress's dashboard: the At a Glance cards, then its At a Glance, Activity and
        // Quick Draft boxes.
        .widget(dashboard::AtAGlance)
        .list_widget(dashboard::at_a_glance_widget(ADMIN_PATH))
        .list_widget(dashboard::activity_widget(ADMIN_PATH))
        .form_widget(dashboard::quick_draft_widget())
        // WordPress's profile fields (Task 8.5), kept in the user's meta as `profile` keeps
        // them, and the picture, an image of the media library.
        .profile_fields(profile::profile_fields(user_hooks.clone()))
        .profile_picture(avatars::profile_picture())
        // WordPress's Users screens and the Roles screen, in Site.
        .runtime_resource(users::profile_entry())
        .runtime_resource(users::roles_screen())
        // WordPress's capabilities as abilities, and its five roles with their capabilities.
        .abilities(all_capabilities())
        // Ask before a changed form is left unsaved (posts, pages, settings, menus).
        .unsaved_changes_alerts();
    for role in default_roles() {
        let caps: Vec<String> = role.granted().map(str::to_owned).collect();
        panel = panel.role(
            Role::make(role.name.as_str())
                .label(role.display_name.as_str())
                .abilities(caps),
        );
    }
    ignite_core::register_editor(editor_script_url());
    if let Err(e) = ignite_core::reserve_slugs(&RESERVED_SLUGS) {
        log::error!("The admin could not reserve `{RESERVED_SLUGS:?}`: {e}");
    }
    // The settings screens and the Menus screen (Task 6.5), before the post types, so a post type
    // cannot take their slugs.
    // `sanitize_option`'s kses work runs under the app's limiter, as the REST API's does.
    let kses = rocket
        .state::<Arc<KsesLimiter>>()
        .map(|kses| KsesLimiter::clone(kses));
    let (settings, refused_settings) = register_settings_resources(SettingsServices {
        image_sizes,
        kses: kses.clone(),
        // The General screen mails the admin email confirmation (Task A9).
        hooks: rocket
            .state::<Arc<mission_control_core::hooks::Hooks>>()
            .map(Arc::clone),
    });
    for e in refused_settings {
        log::error!("A settings screen is not served by this app: {e}");
    }
    // The SEO screens (schemas, breadcrumbs, local SEO), before the post types too.
    let services = SeoServices {
        files: rocket
            .state::<mission_control_core::seo::robots::SiteFiles>()
            .cloned()
            .unwrap_or_default(),
        admin_path: ADMIN_PATH.to_owned(),
        site_secret: std::env::var("IGNITE_SECRET_KEY").unwrap_or_default(),
        db: Some(std::sync::Arc::clone(db)),
    };
    let (seo, refused_seo) = register_seo_resources(&registry, &services);
    for e in refused_seo {
        log::error!("A SEO screen is not served by this app: {e}");
    }
    // The post type screens read the acting user's capabilities as the REST API does: the app's
    // roles provider and kses limiter (Task A1).
    let mut access = Access::new(Arc::clone(&user_roles), kses.clone().unwrap_or_default());
    // `mc_save_post` after a save from the post screens.
    if let Some(hooks) = rocket.state::<Arc<mission_control_core::hooks::Hooks>>() {
        access = access.with_hooks(Arc::clone(hooks));
    }
    // The Categories and Tags screens, before the post types, so a post type cannot take their
    // slugs.
    let (terms, refused_terms) = register_term_resources(&access, &registry);
    for e in refused_terms {
        log::error!("A term screen is not served by this app: {e}");
    }
    let resources = Arc::new(
        PostTypeResources::new(Arc::clone(&registry))
            .with_page_templates(theme.page_templates())
            .with_access(access.clone()),
    );
    // The managers of post types, taxonomies and field groups (Task 5.7), before the post
    // types, so a post type cannot take their slugs. A save there registers the screens again.
    let term_screens = Arc::new(TaxonomyScreens::new(Arc::clone(&registry), access.clone()));
    // The Users screen's fields follow the field groups of user roles, so it is registered here
    // and again after each save of a group (Ignite's panel reads the registered screens per
    // request, as it does the post types').
    let users_screen: Arc<dyn Fn() + Send + Sync> = Arc::new({
        let users_registry = Arc::clone(&registry);
        let users_hooks = user_hooks.clone();
        move || {
            let _ =
                ignite_panel::ignite_core::unregister_runtime(ignite_panel::screens::USERS_SLUG);
            let screen = users::users_screen(users_hooks.clone(), Arc::clone(&users_registry));
            if let Err(e) = ignite_panel::ignite_core::register_runtime(screen) {
                log::error!("The Users screen is not served by this app: {e}");
            }
        }
    });
    users_screen();
    // The options pages (code only, as ACF's `acf_add_options_page`), each with its own screen,
    // registered again after each save of a field group.
    let options_registry = Arc::clone(&registry);
    let options_sync: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        for e in
            mission_control_core::admin::options_pages::register_options_pages(&options_registry)
        {
            log::error!("An options page screen is not served by this app: {e}");
        }
    });
    options_sync();
    let managers = Managers {
        registry: Arc::clone(&registry),
        resources: Arc::clone(&resources),
        term_screens: Arc::clone(&term_screens),
        grants: Arc::new(IgniteGrants),
        screen_syncs: vec![users_screen, options_sync],
    };
    // Before each admin request, the plugins' post types, taxonomies and abilities follow their
    // plugins' active state (MC-T49).
    let plugin_surfaces =
        plugin_surfaces::PluginSurfaces::new(Arc::clone(&plugins), managers.clone());
    let (manager_screens, refused_managers) = managers.register();
    for e in refused_managers {
        log::error!("A manager screen is not served by this app: {e}");
    }
    let menu_types = menu_object_types(&resources, &registry);
    let menu_sources = menus::menu_sources(&menu_types, &resources, &registry);
    let menus = match register_nav_menus_resource(theme, menu_types.clone()) {
        Ok(()) => true,
        Err(e) => {
            log::error!("The Menus screen is not served by this app: {e}");
            false
        }
    };
    // The Themes and Widgets screens (Appearance), beside Menus.
    let updates = mission_control_core::admin::themes_with_updates(db, themes_dir)
        .await
        .unwrap_or_else(|e| {
            log::error!("The themes' updates could not be counted: {e}");
            0
        });
    let (appearance, refused_appearance) = register_appearance_resources(themes_dir, updates);
    for e in refused_appearance {
        log::error!("An Appearance screen is not served by this app: {e}");
    }
    // The Plugins screen (WordPress's `plugins.php`), in Site at position 65.
    let plugins_screen = match mission_control_core::admin::register_plugins_resource(
        plugins,
        Arc::clone(&user_roles),
    ) {
        Ok(slug) => Some(slug),
        Err(e) => {
            log::error!("The Plugins screen is not served by this app: {e}");
            None
        }
    };
    let refused = resources.sync();
    for refused in &refused {
        log::warn!("{refused}");
    }
    // The term screens of the custom taxonomies (Task 5.7), after the post types: a post type
    // keeps its address when a taxonomy has the same name.
    for refused in term_screens.sync() {
        log::warn!("A taxonomy has no term screen: {refused}");
    }
    // Fail closed: without `post` and `page` of its own, this app serves no post type screens.
    // The fairing then refuses the slugs another registration holds.
    if refused
        .iter()
        .any(|r| matches!(r.post_type.as_str(), "post" | "page"))
    {
        log::error!(
            "THE ADMIN'S POST SCREENS ARE OFF: Ignite already has a resource at `post` or \
             `page` that this app did not register (a second app in the process, or code that \
             took the slug). Every post type screen answers 503 until the app starts alone."
        );
        for slug in resources.registered() {
            resources.remove(&slug);
        }
    }
    // The media library (Task 6.4): its screen, upload page and endpoints, and Ignite's media
    // fields' library.
    let (rocket, media_screen) = media::mount_media(rocket, access);
    // Each screen's abilities are WordPress capabilities (a custom post type's `edit_books`,
    // ...): registered as permissions, so the Roles screen offers them.
    let mut slugs: Vec<String> = resources.registered();
    if media_screen.registered {
        slugs.push(media::ATTACHMENT.to_owned());
    }
    slugs.extend(terms.iter().map(|slug| (*slug).to_owned()));
    slugs.extend(settings.iter().map(|slug| (*slug).to_owned()));
    slugs.extend(seo.iter().map(|slug| (*slug).to_owned()));
    slugs.extend(manager_screens.iter().map(|slug| (*slug).to_owned()));
    slugs.extend(appearance.iter().map(|slug| (*slug).to_owned()));
    slugs.extend(plugins_screen.map(str::to_owned));
    // The Mail screen (MC-T49): an Ignite resource under Settings; its sections are drawn into it.
    let mail_screen = match mission_control_core::admin::mail::register_mail_resource() {
        Ok(slug) => Some(slug),
        Err(e) => {
            log::error!("The Mail screen is not served by this app: {e}");
            None
        }
    };
    slugs.extend(mail_screen.map(str::to_owned));
    slugs.extend(term_screens.registered());
    if menus {
        slugs.push(NAV_MENUS.to_owned());
    }
    provision(db, &slugs).await;
    rocket
        .attach(panel.fairing())
        .attach(AdminAuthFairing)
        .attach(quick_draft::QuickDraft)
        .attach(ThemesLabel {
            themes_dir: themes_dir.to_path_buf(),
        })
        .attach(NavMenusTheme {
            themes_dir: themes_dir.to_path_buf(),
            types: menu_types,
        })
        .manage(quick_draft::QuickDraftNotices::default())
        .attach(menus::MenuBuilderViews)
        .attach(theme_browser::ThemeBrowserViews)
        .attach(plugins_screen::PluginsViews)
        .attach(mail_screen::MailViews)
        .attach(mail_screen::MailScreenShown)
        .attach(plugin_surfaces)
        .attach(forms::FormViews)
        .attach(location_boxes::LocationBoxes)
        .attach(users::UserFormViews)
        .attach(profile::ProfileView)
        .attach(profile::IgniteProfileView)
        .attach(chrome::ChromeViews)
        .attach(seo::SeoViews)
        .attach(settings_effects::SettingsEffects)
        .manage(profile::ProfileNotices::default())
        .register(
            format!("{ADMIN_PATH}/profile"),
            rocket::catchers![picture_too_large],
        )
        .mount(ADMIN_PATH, locks::routes())
        .mount(ADMIN_PATH, post_tools::routes())
        .mount(ADMIN_PATH, seo::routes())
        .mount(ADMIN_PATH, menus::routes())
        .mount(ADMIN_PATH, theme_browser::routes())
        .mount(ADMIN_PATH, plugins_screen::routes())
        .mount(ADMIN_PATH, mail_screen::routes())
        .mount(ADMIN_PATH, settings_effects::routes())
        .mount("/", menus::include_routes())
        .manage(menu_sources)
        .mount(ADMIN_PATH, settings_routes())
        .mount(ADMIN_PATH, seo_list_routes())
        .mount(ADMIN_PATH, users::routes())
        .mount(ADMIN_PATH, profile::routes())
        .mount(ADMIN_PATH, chrome::routes())
        .mount("/", refused_routes())
        .manage(resources)
        .manage(AdminScreens {
            settings,
            menus,
            terms,
            seo,
        })
}

/// Keeps the Themes entry's label current (the number of themes with an update, WordPress's
/// `Themes %s`): before each request under the admin it counts them again and, when the number
/// changed, registers the Themes screen with the new label. Ignite's navigation label is text
/// fixed at registration, so this is how the sidebar is live.
struct ThemesLabel {
    themes_dir: std::path::PathBuf,
}

#[rocket::async_trait]
impl Fairing for ThemesLabel {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control Themes label",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut Data<'_>) {
        if request.uri().path().segments().next() != Some(ADMIN_SEGMENT) {
            return;
        }
        let Some(db) = request.rocket().state::<Arc<Database>>() else {
            return;
        };
        if let Err(e) =
            mission_control_core::admin::refresh_themes_label(db, &self.themes_dir).await
        {
            log::error!("The Themes label could not be refreshed: {e}");
        }
    }
}

/// Keeps the Menus screen on the active theme: before each request under the admin, when the
/// active theme changed, the screen is registered again with that theme's locations, so a
/// location saved after an activation goes under the theme shown now (WordPress's Menus screen
/// does the same at once).
struct NavMenusTheme {
    themes_dir: std::path::PathBuf,
    types: Vec<(MenuObjectType, String)>,
}

#[rocket::async_trait]
impl Fairing for NavMenusTheme {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control Menus theme",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut Data<'_>) {
        if request.uri().path().segments().next() != Some(ADMIN_SEGMENT) {
            return;
        }
        let Some(db) = request.rocket().state::<Arc<Database>>() else {
            return;
        };
        mission_control_core::admin::refresh_nav_menus(db, &self.themes_dir, &self.types).await;
    }
}

/// Grants a post type's capabilities to a role with Ignite's permissions (Task 5.7): each is
/// registered as a permission first, so the Roles screen lists it, then granted.
struct IgniteGrants;

impl CapabilityGrants for IgniteGrants {
    fn grant<'a>(
        &'a self,
        db: &'a Database,
        role: &'a str,
        caps: Vec<String>,
    ) -> ignite_core::RuntimeFuture<'a, ()> {
        Box::pin(async move {
            let failed = |e: AuthzError| match e {
                AuthzError::Database(e) => e,
                other => orbit_orm::Error::Database(orbit_orm::__sqlx::Error::Protocol(
                    other.to_string(),
                )),
            };
            ignite_panel::register_abilities(db, caps.iter().cloned())
                .await
                .map_err(failed)?;
            for cap in &caps {
                authz::grant_permission(db, role, cap)
                    .await
                    .map_err(failed)?;
            }
            Ok(())
        })
    }
}

/// What a menu item can link to (Ruling R133): a custom link, a page, a post, a category and a
/// tag, then the other post types the admin shows and the taxonomies, each when it can be added
/// to menus (`show_in_nav_menus`, which defaults to `public`).
fn menu_object_types(
    resources: &PostTypeResources,
    registry: &Registry,
) -> Vec<(MenuObjectType, String)> {
    let mut types = default_menu_object_types();
    let taken = |types: &Vec<(MenuObjectType, String)>, name: &str| {
        types.iter().any(|(t, _)| t.value() == name)
    };
    for def in resources.post_types() {
        if def.show_in_nav_menus.unwrap_or(def.public) && !taken(&types, &def.slug) {
            let label = def.labels.singular_name.clone();
            types.push((MenuObjectType::PostType(def.slug.clone()), label));
        }
    }
    for def in registry.all_taxonomies() {
        if def.show_in_nav_menus.unwrap_or(def.public) && !taken(&types, &def.slug) {
            let label = def.labels.singular_name.clone();
            types.push((MenuObjectType::Taxonomy(def.slug.clone()), label));
        }
    }
    types
}

/// The routes that answer the admin path with a 503 page when the panel is not mounted:
/// `/mc-admin` and every path under it, for every method a form or client sends.
pub(crate) fn unavailable_routes(reason: Unavailable) -> Vec<Route> {
    let handler = UnavailablePage(reason);
    [
        Method::Get,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
    ]
    .into_iter()
    .map(|method| {
        Route::ranked(
            UNAVAILABLE_RANK,
            method,
            &format!("{ADMIN_PATH}/<_..>"),
            handler,
        )
    })
    .collect()
}

/// WordPress's capabilities registered as Ignite permissions, the five roles made before their
/// capabilities were stored given WordPress's defaults (a role Ignite has not made yet is made
/// by `Ignite::role` when the panel starts, with them), and each screen of `slugs` given its
/// abilities as permissions. Logs what fails.
async fn provision(db: &Database, slugs: &[String]) {
    if let Err(e) = ignite_panel::register_abilities(db, all_capabilities()).await {
        log::error!("The admin could not register WordPress's capabilities: {e}");
    }
    for role in default_roles() {
        match authz::role_permissions(db, &role.name).await {
            Ok(stored) if !stored.iter().any(|name| is_capability_name(name)) => {
                let caps: Vec<String> = role.granted().map(str::to_owned).collect();
                if let Err(e) = authz::sync_role_permissions(db, &role.name, &caps).await {
                    log::error!(
                        "The admin could not give the role `{}` its capabilities: {e}",
                        role.name
                    );
                }
            }
            Ok(_) | Err(AuthzError::NotFound(_)) => {}
            Err(e) => log::error!("The admin could not read the role `{}`: {e}", role.name),
        }
    }
    for slug in slugs {
        if let Err(e) = ignite_panel::register_runtime_permissions(db, slug).await {
            log::error!("The admin could not register the permissions of `{slug}`: {e}");
        }
    }
}

/// Answers a request under the admin path while the panel is not mounted.
#[derive(Debug, Clone, Copy)]
struct UnavailablePage(Unavailable);

#[rocket::async_trait]
impl Handler for UnavailablePage {
    async fn handle<'r>(&self, request: &'r Request<'_>, _: Data<'r>) -> route::Outcome<'r> {
        let page = error_page("The admin is not available", None, self.0.message());
        route::Outcome::from(request, (Status::ServiceUnavailable, page))
    }
}

/// A plain error page, as WordPress's `wp_die` shows one: an optional heading and a message.
/// The text is the admin's own, never the request's, so it is not escaped.
fn error_page(title: &str, heading: Option<&str>, message: &str) -> RawHtml<String> {
    let heading = heading.map_or_else(String::new, |h| format!("<h1>{h}</h1>\n"));
    RawHtml(format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>{title}</title>
</head>
<body>
<main>
{heading}<p>{message}</p>
</main>
</body>
</html>"#
    ))
}

/// Ignite's refusal of a profile picture it does not keep, under the picture field.
pub const PICTURE_REFUSED: &str = "Choose a PNG, JPEG or WebP picture of up to 1 MB.";

/// A profile request whose body is larger than Rocket lets through
/// ([`crate::PROFILE_PICTURE_BODY_LIMIT`]): Ignite's message for a picture it does not keep,
/// with the way back to the profile, in place of Rocket's bare "413: Payload Too Large". A
/// picture up to the limit reaches Ignite, which answers the same message on the profile.
#[rocket::catch(413)]
fn picture_too_large() -> (Status, RawHtml<String>) {
    let page = error_page("Error", None, PICTURE_REFUSED);
    let back = format!("<p><a href=\"{ADMIN_PATH}/profile\">Back to your profile</a></p></body>");
    (
        Status::PayloadTooLarge,
        RawHtml(page.0.replacen("</body>", &back, 1)),
    )
}

/// Why the fairing ended an admin request.
#[derive(Debug, Clone, Copy)]
enum AdminRefusal {
    /// Refused by the post type screens' rules.
    Refused(Refusal),
    /// The user's roles or the post could not be read.
    Failed,
    /// The slug is a post type whose Ignite resource this app did not register: its rules are
    /// not this app's to check, so the screens are refused (fail closed).
    NotServed,
}

/// The refusal the fairing ended the request with.
#[derive(Default)]
struct PendingRefusal(OnceLock<AdminRefusal>);

/// Authorizes the post type screens before Ignite's routes run (Ruling R115); see the
/// [module](self).
struct AdminAuthFairing;

#[rocket::async_trait]
impl Fairing for AdminAuthFairing {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control admin authorization",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut Data<'_>) {
        let Some(refusal) = refusal(request).await else {
            return;
        };
        let _ = request.local_cache(PendingRefusal::default).0.set(refusal);
        // HEAD stays HEAD: Rocket answers it with the GET route and drops the body.
        if request.method() != Method::Head {
            request.set_method(Method::Get);
        }
        request.set_uri(Origin::parse(REFUSED_PATH).expect("a valid path"));
    }
}

/// Why the request must not reach the post type screens, or `None`: it is not for a post type's
/// screens, nobody is signed in (Ignite sends the visitor to its sign-in page), or it is
/// allowed.
async fn refusal(request: &Request<'_>) -> Option<AdminRefusal> {
    let mut segments = request.uri().path().segments();
    if segments.next()? != ADMIN_SEGMENT {
        return None;
    }
    let slug = segments.next()?;
    // A screen has at most two segments after the post type; more is no screen (404).
    let rest: Vec<&str> = segments.take(3).collect();
    let rocket = request.rocket();
    if let Some(refusal) = theme_or_settings_refusal(request, slug, &rest).await {
        return refusal;
    }
    if let Some(screen) = SeoScreen::from_slug(slug) {
        return seo_screen_refusal(request, screen, &rest).await;
    }
    if TERM_SCREENS.contains(&slug) {
        return term_screen_refusal(request, slug, &rest).await;
    }
    let resources = rocket.state::<Arc<PostTypeResources>>()?;
    let def = if slug == media::ATTACHMENT {
        // The media library's screen (Ruling R127), when this app registered it; otherwise,
        // when another registration holds the slug, it is refused (fail closed).
        match rocket.state::<media::MediaScreen>() {
            Some(screen) if screen.registered => Some(attachment_post_type()),
            _ if ignite_core::runtime_resource(slug).is_some() => {
                log::error!(
                    "Refused `{}`: Ignite's resource `{slug}` was not registered by this app.",
                    request.uri().path()
                );
                return Some(AdminRefusal::NotServed);
            }
            _ => None,
        }
    } else {
        resources.post_type(slug)
    };
    let Some(def) = def else {
        if resources.is_unowned(slug) {
            log::error!(
                "Refused `{}`: Ignite's resource `{slug}` was not registered by this app.",
                request.uri().path()
            );
            return Some(AdminRefusal::NotServed);
        }
        return None;
    };
    let screen = PostScreen::parse(request.method().as_str(), &rest);
    // A post type's list, forms and Delete are decided by the type's policy and its user-aware
    // queries (Task A1). The fairing also checks the New screen and its save (Ignite's create),
    // so a refusal there has WordPress's message, and the edit form and its save of a post in
    // the trash, which `post` refuses with 409 and its own message.
    let edit = matches!(screen, PostScreen::Edit(_) | PostScreen::Update(_));
    // The list's row actions on a post: Trash, Restore and Delete Permanently
    // (`/<id>/actions/<name>`). A user without `delete_post` on the post is refused with the
    // message `post` gives for that action (403), not answered 404 as a post outside their list.
    let row_action = match (request.method(), rest.as_slice()) {
        (Method::Post, [id, "actions", name]) => id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .and_then(|id| match *name {
                "trash" => Some((id, Refusal::TrashPost)),
                "untrash" => Some((id, Refusal::RestorePost)),
                "delete" => Some((id, Refusal::DeletePost)),
                _ => None,
            }),
        _ => None,
    };
    if slug != media::ATTACHMENT
        && !edit
        && row_action.is_none()
        && !matches!(screen, PostScreen::New | PostScreen::Create)
    {
        return None;
    }
    let (db, caps) = match signed_in_caps(request).await? {
        Ok(found) => found,
        Err(failed) => return Some(failed),
    };
    // A file is added by uploading it (Ruling R129): the media library has no create form.
    if slug == media::ATTACHMENT && screen == PostScreen::Create {
        return Some(AdminRefusal::Refused(Refusal::NoSuchPage));
    }
    // The media library's upload page is `media-new`: its refusal is WordPress's for it.
    let upload_page = slug == media::ATTACHMENT && rest == ["new"];
    // The media library (`upload`, `media-new`) needs `upload_files`; an attachment's
    // edit form, save and Delete need `edit_post` or `delete_post` on it, as for any post (an
    // author's own files).
    if slug == media::ATTACHMENT && !may_upload(&caps) {
        let refusal = match screen {
            _ if upload_page => Refusal::UploadFiles,
            PostScreen::New => Refusal::NewScreen,
            _ => Refusal::Screen,
        };
        return Some(AdminRefusal::Refused(refusal));
    }
    if slug == media::ATTACHMENT
        && matches!(
            screen,
            PostScreen::List | PostScreen::New | PostScreen::Other
        )
    {
        return None;
    }
    if let Some((id, message)) = row_action {
        return match authorize_post_screen(&db, &caps, &def, PostScreen::Delete(id)).await {
            Ok(refused) => refused.map(|_| AdminRefusal::Refused(message)),
            Err(e) => {
                log::error!("Could not check the admin request {screen:?} on `{slug}`: {e}");
                Some(AdminRefusal::Failed)
            }
        };
    }
    match authorize_post_screen(&db, &caps, &def, screen).await {
        // The other refusals of a post type's form are the policy's (403, or 404 for a post
        // outside the user's list).
        Ok(Some(refused)) if edit && slug != media::ATTACHMENT => {
            (refused == Refusal::InTrash).then_some(AdminRefusal::Refused(Refusal::InTrash))
        }
        Ok(refused) => refused.map(AdminRefusal::Refused),
        Err(e) => {
            log::error!("Could not check the admin request {screen:?} on `{slug}`: {e}");
            Some(AdminRefusal::Failed)
        }
    }
}

/// The signed-in user's database and capabilities: `None` for a visitor (Ignite sends them to
/// its sign-in page), or the refusal when they cannot be read.
async fn signed_in_caps(
    request: &Request<'_>,
) -> Option<Result<(Arc<Database>, mission_control_core::users::UserCaps), AdminRefusal>> {
    let Outcome::Success(user) = request.guard::<AdminUser>().await else {
        return None;
    };
    let rocket = request.rocket();
    let (Some(db), Some(settings)) = (
        rocket.state::<Arc<Database>>(),
        rocket.state::<AuthSettings>(),
    ) else {
        log::error!("The admin's authorization ran before the app was ready");
        return Some(Err(AdminRefusal::Failed));
    };
    Some(match settings.user_roles.roles(db, user.user_id()).await {
        Ok(assignment) => Ok((Arc::clone(db), assignment.user_caps(user.user_id()))),
        Err(e) => {
            log::error!("Could not read the roles of user {}: {e}", user.user_id());
            Err(AdminRefusal::Failed)
        }
    })
}

/// The fairing's answer for the settings screens and the Menus screen (Rulings R132 and R133):
/// `None` when `slug` is neither (the post type screens' rules decide), `Some(None)` when the
/// request may go on, and `Some(Some(refusal))` when it is refused. A screen this app did not
/// register while Ignite has a resource at its slug answers 503 (fail closed).
async fn theme_or_settings_refusal(
    request: &Request<'_>,
    slug: &str,
    rest: &[&str],
) -> Option<Option<AdminRefusal>> {
    let settings = SettingsScreen::from_slug(slug);
    if settings.is_none() && slug != NAV_MENUS {
        return None;
    }
    let screens = request.rocket().state::<AdminScreens>();
    let ours = screens.is_some_and(|screens| match settings {
        Some(screen) => screens.settings.contains(&screen.slug()),
        None => screens.menus,
    });
    if !ours {
        if ignite_core::runtime_resource(slug).is_some() {
            log::error!(
                "Refused `{}`: Ignite's resource `{slug}` was not registered by this app.",
                request.uri().path()
            );
            return Some(Some(AdminRefusal::NotServed));
        }
        return Some(None);
    }
    let caps = match signed_in_caps(request).await {
        None => return Some(None),
        Some(Err(failed)) => return Some(Some(failed)),
        Some(Ok((_, caps))) => caps,
    };
    let screen = PostScreen::parse(request.method().as_str(), rest);
    let refusal = match settings {
        Some(settings) => authorize_settings_screen(&caps, settings, screen),
        None => authorize_menus_screen(&caps, screen),
    };
    Some(refusal.map(AdminRefusal::Refused))
}

/// The fairing's answer for a SEO screen: its capability, and no New or Delete. A screen this
/// app did not register while Ignite has a resource at its slug answers 503 (fail closed).
async fn seo_screen_refusal(
    request: &Request<'_>,
    screen: SeoScreen,
    rest: &[&str],
) -> Option<AdminRefusal> {
    let ours = request
        .rocket()
        .state::<AdminScreens>()
        .is_some_and(|screens| screens.seo.contains(&screen.slug()));
    if !ours {
        if ignite_core::runtime_resource(screen.slug()).is_some() {
            log::error!(
                "Refused `{}`: Ignite's resource `{}` was not registered by this app.",
                request.uri().path(),
                screen.slug()
            );
            return Some(AdminRefusal::NotServed);
        }
        return None;
    }
    let (_, caps) = match signed_in_caps(request).await? {
        Ok(found) => found,
        Err(failed) => return Some(failed),
    };
    let action = PostScreen::parse(request.method().as_str(), rest);
    authorize_seo_screen(&caps, screen, action).map(AdminRefusal::Refused)
}

/// The fairing's answer for the Categories and Tags screens: their policy decides each action,
/// unless this app did not register the screen while Ignite has a resource at its slug, which
/// answers 503 (fail closed). Delete on the default category is refused here, before anything
/// changes, with its own message ([`authorize_term_screen`]).
async fn term_screen_refusal(
    request: &Request<'_>,
    slug: &str,
    rest: &[&str],
) -> Option<AdminRefusal> {
    let ours = request
        .rocket()
        .state::<AdminScreens>()
        .is_some_and(|screens| screens.terms.contains(&slug));
    if !ours && ignite_core::runtime_resource(slug).is_some() {
        log::error!(
            "Refused `{}`: Ignite's resource `{slug}` was not registered by this app.",
            request.uri().path()
        );
        return Some(AdminRefusal::NotServed);
    }
    let screen = PostScreen::parse(request.method().as_str(), rest);
    if !matches!(screen, PostScreen::Delete(_)) {
        return None;
    }
    // A visitor is sent to the sign-in page by Ignite.
    request.guard::<AdminUser>().await.succeeded()?;
    let Some(db) = request.rocket().state::<Arc<Database>>() else {
        log::error!("The admin's authorization ran before the app was ready");
        return Some(AdminRefusal::Failed);
    };
    match authorize_term_screen(db, slug, screen).await {
        Ok(refused) => refused.map(AdminRefusal::Refused),
        Err(e) => {
            log::error!("Could not check the admin request {screen:?} on `{slug}`: {e}");
            Some(AdminRefusal::Failed)
        }
    }
}

#[rocket::async_trait]
impl<'r> FromRequest<'r> for AdminRefusal {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        match request.local_cache(PendingRefusal::default).0.get() {
            Some(refusal) => Outcome::Success(*refusal),
            None => Outcome::Forward(Status::NotFound),
        }
    }
}

/// The route that answers a request the fairing refused, at the lowest rank Rocket has, so no
/// other route answers it first.
fn refused_routes() -> Vec<Route> {
    let mut routes = rocket::routes![refused];
    for route in &mut routes {
        route.rank = isize::MIN;
    }
    routes
}

/// Answers a refused admin request: WordPress's message with its status (403, or 409 for a post
/// in the trash), or a 500 page when the check could not be made.
#[rocket::get("/__mission-control/admin-refused")]
fn refused(refusal: AdminRefusal) -> (Status, RawHtml<String>) {
    match refusal {
        AdminRefusal::Refused(refusal) => (
            Status::from_code(refusal.status()).unwrap_or(Status::Forbidden),
            error_page("Error", refusal.heading(), refusal.message()),
        ),
        AdminRefusal::NotServed => (
            Status::ServiceUnavailable,
            error_page(
                "The admin is not available",
                None,
                "These screens are not available: the admin could not take charge of them. The \
                 site's owner can find the details in the server log.",
            ),
        ),
        AdminRefusal::Failed => (
            Status::InternalServerError,
            error_page(
                "Error",
                None,
                "Something went wrong. Try again in a moment.",
            ),
        ),
    }
}

/// The settings screen a request is for: the first segment after the admin path, when it is a
/// settings screen this app registered. Any other slug forwards, to Ignite's own routes.
struct SettingsSlug(SettingsScreen);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for SettingsSlug {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let screen = request
            .routed_segment(0)
            .and_then(SettingsScreen::from_slug)
            .filter(|screen| {
                request
                    .rocket()
                    .state::<AdminScreens>()
                    .is_some_and(|screens| screens.settings.contains(&screen.slug()))
            });
        match screen {
            Some(screen) => Outcome::Success(Self(screen)),
            None => Outcome::Forward(Status::NotFound),
        }
    }
}

/// The settings screens' list address, at [`SETTINGS_RANK`], before Ignite's list.
fn settings_routes() -> Vec<Route> {
    let mut routes = rocket::routes![settings_list];
    for route in &mut routes {
        route.rank = SETTINGS_RANK;
    }
    routes
}

/// A settings screen's list address (Ruling R132): a redirect (303) to its one record's edit
/// form, as WordPress's Settings menu opens the screen. Ignite's save lands here too, so its
/// "Changes saved." message shows on the form. The fairing has checked the user's capability;
/// a visitor fails [`AdminUser`] with 401, which Ignite sends to its sign-in page.
#[rocket::get("/<_>")]
fn settings_list(screen: SettingsSlug, _user: AdminUser) -> Redirect {
    Redirect::to(format!(
        "{ADMIN_PATH}/{}/{SETTINGS_RECORD}/edit",
        screen.0.slug()
    ))
}

/// The SEO screen a request is for: the first segment after the admin path, when it is a SEO
/// screen this app registered. Any other slug forwards.
struct SeoSlug(SeoScreen);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for SeoSlug {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, ()> {
        let screen = request
            .routed_segment(0)
            .and_then(SeoScreen::from_slug)
            // A table screen's list is Ignite's own.
            .filter(|screen| !screen.is_table())
            .filter(|screen| {
                request
                    .rocket()
                    .state::<AdminScreens>()
                    .is_some_and(|screens| screens.seo.contains(&screen.slug()))
            });
        match screen {
            Some(screen) => Outcome::Success(Self(screen)),
            None => Outcome::Forward(Status::NotFound),
        }
    }
}

/// The SEO screens' list address, just after the settings screens'.
fn seo_list_routes() -> Vec<Route> {
    let mut routes = rocket::routes![seo_list];
    for route in &mut routes {
        // After the settings screens' (the same address), before Ignite's list.
        route.rank = SETTINGS_RANK + 1;
    }
    routes
}

/// A SEO screen's list address: a redirect (303) to its one record's edit form, as the settings
/// screens do.
#[rocket::get("/<_>")]
fn seo_list(screen: SeoSlug, _user: AdminUser) -> Redirect {
    Redirect::to(format!(
        "{ADMIN_PATH}/{}/{SEO_RECORD}/edit",
        screen.0.slug()
    ))
}
