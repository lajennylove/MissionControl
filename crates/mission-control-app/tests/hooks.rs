//! The `mc_*` hooks on the front end: `mc_head()` and `mc_footer()` in the head and footer of a
//! page of the 2026 theme and of a minimal fixture theme, the document title filters, the theme
//! contract check, and `mc_template_redirect`.
//!
//! They run on the database in `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is
//! unset.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mission_control::{AppOptions, rocket_with_options};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::hooks::admin::AdminInit;
use mission_control_core::hooks::names::{MC_ADMIN_INIT, MC_REST_API_INIT, MC_SAVE_POST};
use mission_control_core::hooks::payloads::{RestApiInit, SavePost};
use mission_control_core::users::app_password;
use mission_control_core::users::{ADMINISTRATOR, InMemoryUserRoles, RoleAssignment, UserRoles};
use rocket::http::{ContentType, Header};
use rocket::local::asynchronous::Client;

use mission_control_core::content::{NewPost, Post, PostStatus, set_option};
use mission_control_core::front::{Frontend, HeadArgs, Response, TemplateRedirect, TitleParts};
use mission_control_core::hooks::Hooks;
use mission_control_core::hooks::names::{
    MC_BODY_CLASS, MC_DOCUMENT_TITLE, MC_DOCUMENT_TITLE_PARTS, MC_FOOTER, MC_GET_TITLE_RSS,
    MC_HEAD, MC_PRE_DOCUMENT_TITLE, MC_TEMPLATE_REDIRECT, MC_THE_CONTENT, MC_THE_TITLE,
    MC_TITLE_RSS,
};
use mission_control_core::migrations::migrator;
use mission_control_core::theme::{check_contract, load_theme};
use mission_control_testing::{TestDatabase, create_users_table, database, unique_email};
use orbit_orm::raw;
use serde_json::json;

fn themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

struct Site {
    test: TestDatabase,
    author: i64,
}

impl Site {
    async fn new() -> Self {
        let test = database().await;
        let db = test.db();
        create_users_table(db).await;
        migrator()
            .unwrap()
            .run(db)
            .await
            .expect("runs the migrations");
        raw::execute(
            db,
            "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
            &["hooks".into(), unique_email("hooks").into(), "hash".into()],
        )
        .await
        .expect("inserts the author");
        let author = raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
            .await
            .expect("reads the author id");
        set_option(db, "blogname", &json!("Hooks Site"))
            .await
            .unwrap();
        set_option(db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        Self { test, author }
    }

    async fn post(&self, title: &str, slug: &str) -> Post {
        Post::create(
            self.test.db(),
            NewPost {
                status: PostStatus::Publish,
                title: title.to_owned(),
                slug: slug.to_owned(),
                content: "<p>Body.</p>".to_owned(),
                ..NewPost::new(self.author, "post")
            },
        )
        .await
        .expect("creates the post")
    }

    fn frontend(&self, hooks: &Arc<Hooks>, theme: &Path) -> Frontend {
        Frontend::new(
            self.test.shared(),
            Arc::clone(hooks),
            load_theme(theme).expect("the theme loads"),
        )
    }
}

async fn page(frontend: &Frontend, path: &str) -> String {
    match frontend.respond(path, "").await.expect("renders") {
        Response::Page { html, .. } => html,
        Response::Redirect { location, .. } => panic!("a redirect to {location}"),
        Response::Feed { .. } | Response::Document { .. } => panic!("a feed"),
    }
}

/// The text between `<head>` and `</head>`.
fn head_of(html: &str) -> &str {
    let start = html.find("<head").expect("a head");
    let end = html.find("</head>").expect("a head end");
    &html[start..end]
}

fn hooks_with_head_and_footer() -> Arc<Hooks> {
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_action(
        MC_HEAD,
        |args: Arc<HeadArgs>| async move {
            args.out.print("<meta name=\"seo\" content=\"head\">\n");
        },
        10,
    );
    hooks.mc_add_action(
        MC_FOOTER,
        |args: Arc<HeadArgs>| async move {
            args.out.print("<script id=\"added-by-footer\"></script>\n");
        },
        10,
    );
    hooks
}

#[rocket::async_test]
async fn mc_head_prints_what_a_callback_adds_in_the_2026_theme() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = hooks_with_head_and_footer();
    let frontend = site.frontend(&hooks, &themes().join("twentytwentysix"));
    let html = page(&frontend, "/hello/").await;
    assert!(
        head_of(&html).contains("<meta name=\"seo\" content=\"head\">"),
        "{}",
        head_of(&html)
    );
    // The core output stays: the robots tag (priority 1) comes before the callback at 10.
    let head = head_of(&html);
    let robots = head.find("name='robots'").expect("the robots tag");
    assert!(robots < head.find("name=\"seo\"").unwrap());
    // The footer callback prints before the closing body tag.
    let footer = html.find("added-by-footer").expect("the footer output");
    assert!(footer < html.find("</body>").unwrap());
    assert!(footer > html.find("wp-site-blocks").unwrap());
}

#[rocket::async_test]
async fn mc_head_prints_what_a_callback_adds_in_a_minimal_theme() {
    let site = Site::new().await;
    let hooks = hooks_with_head_and_footer();
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    let html = page(&frontend, "/").await;
    assert!(head_of(&html).contains("name=\"seo\""), "{html}");
    assert!(html.contains("added-by-footer"), "{html}");
    assert!(html.contains("<main>minimal</main>"), "{html}");
}

#[rocket::async_test]
async fn callbacks_run_by_priority_in_the_head() {
    let site = Site::new().await;
    let hooks = Arc::new(Hooks::new());
    for (text, priority) in [("c", 30), ("a", 2), ("b", 10)] {
        hooks.mc_add_action(
            MC_HEAD,
            move |args: Arc<HeadArgs>| async move { args.out.print(format!("<!--{text}-->")) },
            priority,
        );
    }
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    let html = page(&frontend, "/").await;
    let a = html.find("<!--a-->").unwrap();
    let b = html.find("<!--b-->").unwrap();
    let c = html.find("<!--c-->").unwrap();
    assert!(a < b && b < c, "{html}");
}

#[rocket::async_test]
async fn a_callback_sees_the_page_it_prints_for() {
    let site = Site::new().await;
    let post = site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_action(
        MC_HEAD,
        |args: Arc<HeadArgs>| async move {
            args.out.print(format!(
                "<!--post={:?} single={}-->",
                args.page.post_id, args.page.is.single
            ));
        },
        10,
    );
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    let html = page(&frontend, "/hello/").await;
    assert!(
        html.contains(&format!("<!--post=Some({}) single=true-->", post.id)),
        "{html}"
    );
}

#[rocket::async_test]
async fn mc_document_title_applies_the_title_filters() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    assert!(
        page(&frontend, "/hello/")
            .await
            .contains("<title>Hello – Hooks Site</title>")
    );

    hooks.mc_add_filter(
        MC_DOCUMENT_TITLE_PARTS,
        |mut parts: TitleParts, _: Arc<mission_control_core::front::PageInfo>| async move {
            parts.title = format!("{} (SEO)", parts.title);
            parts
        },
        10,
    );
    hooks.mc_add_filter(
        MC_DOCUMENT_TITLE,
        |title: String, _: Arc<mission_control_core::front::PageInfo>| async move {
            format!("{title}!")
        },
        10,
    );
    assert!(
        page(&frontend, "/hello/")
            .await
            .contains("<title>Hello (SEO) – Hooks Site!</title>")
    );

    // A non-empty pre filter replaces the whole title.
    hooks.mc_add_filter(
        MC_PRE_DOCUMENT_TITLE,
        |_: String, _: Arc<mission_control_core::front::PageInfo>| async move {
            "Replaced".to_owned()
        },
        10,
    );
    assert!(
        page(&frontend, "/hello/")
            .await
            .contains("<title>Replaced</title>")
    );
}

/// The feed's channel title: the first `<title>` of the RSS document.
async fn feed_title(frontend: &Frontend, path: &str) -> String {
    match frontend.respond(path, "").await.expect("renders") {
        Response::Feed { body, .. } => {
            let start = body.find("<title>").expect("a title") + "<title>".len();
            let end = body[start..].find("</title>").expect("a title end");
            body[start..start + end].to_owned()
        }
        _ => panic!("not a feed"),
    }
}

// `get_wp_title_rss()` is `wp_get_document_title()`: the feed title goes through the same
// title filters as the `<title>`.
#[rocket::async_test]
async fn the_feed_title_goes_through_the_document_title_filters() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    // The default stays as it was.
    assert_eq!(feed_title(&frontend, "/feed/").await, "Hooks Site");

    hooks.mc_add_filter(
        MC_DOCUMENT_TITLE_PARTS,
        |mut parts: TitleParts, _: Arc<mission_control_core::front::PageInfo>| async move {
            parts.title = "Feed (SEO)".to_owned();
            parts
        },
        10,
    );
    hooks.mc_add_filter(
        mission_control_core::hooks::names::MC_DOCUMENT_TITLE_SEPARATOR,
        |_: String, _: Arc<mission_control_core::front::PageInfo>| async move { "|".to_owned() },
        10,
    );
    assert_eq!(
        feed_title(&frontend, "/feed/").await,
        "Feed (SEO) | Hooks Site"
    );
    hooks.mc_add_filter(
        MC_DOCUMENT_TITLE,
        |title: String, _: Arc<mission_control_core::front::PageInfo>| async move {
            format!("{title}!")
        },
        10,
    );
    assert_eq!(
        feed_title(&frontend, "/feed/").await,
        "Feed (SEO) | Hooks Site!"
    );
    // The comments feed of the site is "Comments for" the same title.
    assert_eq!(
        feed_title(&frontend, "/comments/feed/").await,
        "Comments for Feed (SEO) | Hooks Site!"
    );
}

// `get_wp_title_rss()` filters the document title; `wp_title_rss()` filters that result, last.
#[rocket::async_test]
async fn the_feed_title_rss_filters_run_in_order() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    assert_eq!(feed_title(&frontend, "/feed/").await, "Hooks Site");

    hooks.mc_add_filter(
        MC_GET_TITLE_RSS,
        |title: String, _: Arc<mission_control_core::front::PageInfo>| async move {
            format!("{title} [get]")
        },
        10,
    );
    assert_eq!(feed_title(&frontend, "/feed/").await, "Hooks Site [get]");

    hooks.mc_add_filter(
        MC_TITLE_RSS,
        |title: String, _: Arc<mission_control_core::front::PageInfo>| async move {
            format!("{title} [title]")
        },
        10,
    );
    // `mc_title_rss` runs last, on the result of `mc_get_title_rss`.
    assert_eq!(
        feed_title(&frontend, "/feed/").await,
        "Hooks Site [get] [title]"
    );
    // The comments feed of the site uses `get_wp_title_rss()` only, as WordPress does.
    assert_eq!(
        feed_title(&frontend, "/comments/feed/").await,
        "Comments for Hooks Site [get]"
    );
}

#[rocket::async_test]
async fn the_class_title_and_content_filters_run() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_filter(
        MC_BODY_CLASS,
        |mut classes: Vec<String>, _: Arc<mission_control_core::front::PageInfo>| async move {
            classes.push("added-class".to_owned());
            classes
        },
        10,
    );
    hooks.mc_add_filter(
        MC_THE_TITLE,
        |title: String, _: Arc<i64>| async move { title.to_uppercase() },
        10,
    );
    hooks.mc_add_filter(
        MC_THE_CONTENT,
        |content: String, _: Arc<i64>| async move { format!("{content}<p>appended</p>") },
        10,
    );
    let frontend = site.frontend(&hooks, &themes().join("twentytwentysix"));
    let html = page(&frontend, "/hello/").await;
    assert!(html.contains("added-class"), "{html}");
    assert!(html.contains("HELLO"), "{html}");
    assert!(html.contains("<p>appended</p>"), "{html}");
}

#[test]
fn a_theme_whose_layout_does_not_call_mc_head_is_reported() {
    let theme = load_theme(&fixtures().join("no-head-theme")).expect("the theme loads");
    let violations = check_contract(&theme);
    let missing: Vec<_> = violations
        .iter()
        .map(|v| (v.template.as_str(), v.missing))
        .collect();
    assert_eq!(missing, [("index", "head"), ("index", "footer")]);
    // The shipped themes and the minimal fixture follow the contract.
    for dir in [
        themes().join("twentytwentysix"),
        themes().join("default"),
        fixtures().join("minimal-theme"),
    ] {
        let theme = load_theme(&dir).expect("the theme loads");
        assert_eq!(check_contract(&theme), [], "{}", dir.display());
    }
}

#[rocket::async_test]
async fn mc_template_redirect_sends_a_visitor_elsewhere_before_the_page_is_chosen() {
    let site = Site::new().await;
    site.post("Hello", "hello").await;
    let hooks = Arc::new(Hooks::new());
    hooks.mc_add_action(
        MC_TEMPLATE_REDIRECT,
        |redirect: Arc<TemplateRedirect>| async move {
            if redirect.page.path == "/old/" {
                redirect.redirect("/hello/", 301);
            }
        },
        1,
    );
    let frontend = site.frontend(&hooks, &fixtures().join("minimal-theme"));
    // `/old/` is a 404 without the callback; with it the visitor never reaches the template.
    match frontend.respond("/old/", "").await.expect("responds") {
        Response::Redirect { location, status } => {
            assert_eq!((location.as_str(), status), ("/hello/", 301));
        }
        Response::Page { html, .. } => panic!("a page: {html}"),
        Response::Feed { .. } | Response::Document { .. } => panic!("a feed"),
    }
    // Another path renders as usual.
    assert!(
        page(&frontend, "/hello/")
            .await
            .contains("<main>minimal</main>")
    );
    // Unsafe targets are refused: the page renders.
    let unsafe_hooks = Arc::new(Hooks::new());
    unsafe_hooks.mc_add_action(
        MC_TEMPLATE_REDIRECT,
        |redirect: Arc<TemplateRedirect>| async move {
            redirect.redirect("javascript:alert(1)", 302);
            redirect.redirect("//evil.example/", 302);
        },
        1,
    );
    let frontend = site.frontend(&unsafe_hooks, &fixtures().join("minimal-theme"));
    assert!(
        page(&frontend, "/hello/")
            .await
            .contains("<main>minimal</main>")
    );
}

/// The app, with the hooks it fires from requests: `mc_admin_init`, `mc_rest_api_init` and
/// `mc_save_post`.
#[rocket::async_test]
async fn requests_fire_the_admin_rest_and_save_hooks() {
    let site = Site::new().await;
    let db = site.test.db();
    let email = unique_email("rest");
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["restadmin".into(), email.clone().into(), "hash".into()],
    )
    .await
    .unwrap();
    let id = raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .unwrap();
    let (password, _) = app_password::create(db, id, "Tests", None).await.unwrap();
    let roles = Arc::new(InMemoryUserRoles::new());
    roles.assign(id, RoleAssignment::new([ADMINISTRATOR], BTreeMap::new()));
    let config = Config {
        database_url: "unused: the database is passed in".to_owned(),
        secret_key: "unused".to_owned(),
        debug: false,
        upload_max_bytes: 1024,
        themes_dir: themes(),
        uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
        plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
        environment: Environment::Local,
        trusted_proxies: TrustedProxies::None,
    };
    let options = AppOptions {
        database: Some(site.test.shared()),
        user_roles: Some(Arc::clone(&roles) as Arc<dyn UserRoles>),
        ..AppOptions::default()
    };
    let client = Client::tracked(rocket_with_options(config, options))
        .await
        .expect("the app ignites");
    let hooks = client
        .rocket()
        .state::<Arc<Hooks>>()
        .expect("the hooks are managed")
        .clone();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            MC_REST_API_INIT,
            move |_: Arc<RestApiInit>| {
                let seen = Arc::clone(&seen);
                async move { seen.lock().unwrap().push("rest_api_init".into()) }
            },
            10,
        );
    }
    {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            MC_ADMIN_INIT,
            move |init: Arc<AdminInit>| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("admin_init {}", init.path))
                }
            },
            10,
        );
    }
    {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            MC_SAVE_POST,
            move |save: Arc<SavePost>| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("save_post {} {}", save.post_type, save.update));
                }
            },
            10,
        );
    }
    // REST: once, before the first request is answered.
    client.get("/mc-json/").dispatch().await;
    client.get("/mc-json/").dispatch().await;
    // The admin: on each request, whatever the answer.
    client.get("/mc-admin/login").dispatch().await;
    // A post saved through the REST API.
    let auth = Header::new(
        "Authorization",
        format!(
            "Basic {}",
            STANDARD.encode(format!("{email}:{}", password.as_str()))
        ),
    );
    let created = client
        .post("/mc-json/mc/v2/posts")
        .header(ContentType::JSON)
        .header(auth)
        .body(r#"{"title":"From REST","status":"draft"}"#)
        .dispatch()
        .await;
    assert_eq!(created.status().code, 201);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            "rest_api_init",
            "admin_init /mc-admin/login",
            "save_post post false"
        ],
        "{seen:?}"
    );
}
