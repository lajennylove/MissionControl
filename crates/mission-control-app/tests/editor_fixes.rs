//! The fixes after the browser E2E pass on the post and page editors, one section per item of
//! `docs/editor-fixes-report.md`.
//!
//! The panel runs on MySQL and MariaDB only (Ruling R119), so what the panel serves is checked
//! here through the files and functions it is made of, which run on SQLite: the editor's
//! scripts, the installer's views, and the core functions the routes call.

mod admin_support;

use std::path::{Path, PathBuf};

use admin_support::{get, location, new_post, post, run, sign_in, sign_out, token, user};
use ignite_panel::ignite_core::{ListQuery, Row};
use mission_control::{AppOptions, rocket_with_options};
use mission_control_core::admin::managers::field_groups::PHASE_ONE_TYPES;
use mission_control_core::admin::post_tools::{
    SiteLinks, new_post_defaults, preview_link, revision_view, revisions, sample_permalink,
    sample_permalink_html, view_link,
};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::{NewPost, Post, PostStatus};
use mission_control_core::content::{save_revision, set_option};
use mission_control_core::front::{Frontend, Response};
use mission_control_core::hooks::Hooks;
use mission_control_core::migrations::migrator;
use mission_control_core::theme::load_theme;
use mission_control_core::types::Definition;
use mission_control_core::types::code::PostType;
use mission_control_testing::TestDatabase;
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, Model, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;

/// A file of the repository, read as text.
fn repository_file(relative: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// Item 11: the installer's Log In button keeps its text on one line.

#[test]
fn the_install_buttons_keep_their_text_on_one_line() {
    let layout = repository_file("crates/mission-control-app/views/install/layout.propel");
    let button = layout
        .lines()
        .find(|line| line.trim_start().starts_with(".button {"))
        .expect("the layout styles .button");
    assert!(button.contains("white-space: nowrap"), "{button}");
    // The wording is unchanged.
    let finished = repository_file("crates/mission-control-app/views/install/finished.propel");
    assert!(
        finished.contains("<a href=\"{{ $login }}\" class=\"button\">Log In</a>"),
        "{finished}"
    );
}

// Item 7: a custom taxonomy's box uses the taxonomy's own labels.

use ignite_panel::ignite_core::RuntimeResource;
use mission_control_core::types::{
    Origin, PostTypeDef, Registry, Support, TaxonomyDef, post_type_resource,
};

/// A public Books type with a hierarchical Genre taxonomy attached to it.
fn books_with_genres() -> (PostTypeDef, Registry) {
    let def = PostTypeDef {
        public: true,
        supports: vec![Support::Title, Support::Editor],
        ..PostTypeDef::new("book", "Books", "Book")
    };
    let genre = TaxonomyDef {
        hierarchical: true,
        origin: Origin::Code,
        ..TaxonomyDef::new("genre", &["book"], "Genres", "Genre")
    };
    let registry = Registry::default();
    registry.register(genre).unwrap();
    (def, registry)
}

fn label_of<'a>(resource: &'a RuntimeResource, name: &str) -> &'a str {
    &resource
        .fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the form has a `{name}` field"))
        .label
}

#[test]
fn the_genre_box_is_labelled_with_the_taxonomys_singular_name() {
    let (def, registry) = books_with_genres();
    let resource = post_type_resource(&def, &registry);
    assert_eq!(label_of(&resource, "tax_genre"), "Genres");
    // The text field of the new terms carries `add_new_item`: the box's link and button.
    assert_eq!(label_of(&resource, "new_genre"), "Add New Genre");

    // The script reads that label instead of a fixed "Category".
    let script = repository_file("assets/editor/terms.js");
    assert!(
        script.contains("newWrap.querySelector('label')"),
        "{script}"
    );
    assert!(script.contains("button('+ ' + addNew,"), "{script}");
    assert!(!script.contains("button('+ Add New Category'"), "{script}");
    assert!(!script.contains("setAttribute('aria-label', 'New Category Name')"));
}

#[test]
fn the_category_box_keeps_wordpresss_words() {
    let def = mission_control_core::types::builtin_post_types()
        .into_iter()
        .find(|def| def.slug == "post")
        .unwrap();
    let resource = post_type_resource(&def, &Registry::default());
    assert_eq!(label_of(&resource, "new_category"), "Add New Category");
}

// Item 5: the Field Groups manager offers Ignite's Repeater kind.

#[test]
fn the_field_type_list_has_the_repeater() {
    assert!(PHASE_ONE_TYPES.contains(&("repeater", "Repeater")));
}

/// MySQL and MariaDB only: a field group with a repeater of two sub-fields is stored as ACF
/// stores it, and the editor shows the sub-fields again.
#[test]
fn a_repeater_with_two_sub_fields_is_saved_and_shown_again() {
    run("editor_fixes_repeater", |client, db| async move {
        let (_, admin) = user(&db, "ada", "administrator").await;
        sign_in(&client, &admin).await;
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/field-groups",
            &[
                ("_token", csrf.as_str()),
                ("title", "Tracks"),
                ("fields[0][label]", "Tracks"),
                ("fields[0][name]", "tracks"),
                ("fields[0][type]", "repeater"),
                ("fields[0][key]", "field_tracks00001"),
                ("fields[0][sub_fields][0][label]", "Title"),
                ("fields[0][sub_fields][0][name]", "title"),
                ("fields[0][sub_fields][0][type]", "text"),
                ("fields[0][sub_fields][1][label]", "Length"),
                ("fields[0][sub_fields][1][name]", "length"),
                ("fields[0][sub_fields][1][type]", "number"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let to = location(&response);
        let rows: Vec<(String,)> = raw::fetch_all(
            &*db,
            "SELECT definition FROM field_groups WHERE title = ?",
            &["Tracks".into()],
        )
        .await
        .unwrap();
        let stored: Value = serde_json::from_str(&rows.first().expect("stored").0).unwrap();
        assert_eq!(stored["fields"][0]["type"], "repeater", "{stored}");
        assert_eq!(stored["fields"][0]["sub_fields"][1]["name"], "length");
        let (status, html) = get(&client, &to).await;
        assert_eq!(status, Status::Ok);
        assert!(html.contains("fields[0][sub_fields][1][name]"), "{html}");
    });
}

// Item 3: a hierarchical type's list shows each child under its parent behind a dash.

/// The installer's migrations on `db`, and a user: its id.
async fn site(db: &Database) -> i64 {
    create_users_table(db).await;
    migrator()
        .unwrap()
        .run(db)
        .await
        .expect("runs the migrations");
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &["ann".into(), unique_email("ann").into(), "hash".into()],
    )
    .await
    .expect("inserts the user");
    raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the user id")
}

fn first_page(search: Option<&str>) -> ListQuery {
    ListQuery {
        page: 1,
        per_page: 20,
        search: search.map(str::to_owned),
        sort: None,
        filter: Default::default(),
    }
}

fn titles(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| r["col_title"].as_str().unwrap().to_owned())
        .collect()
}

#[rocket::async_test]
async fn the_page_list_indents_child_pages_with_a_dash_per_level() {
    let test = database().await;
    let db = test.db();
    let author = site(db).await;
    let [_, page] = mission_control_core::types::builtin_post_types();
    let resource = post_type_resource(&page, &Registry::default());
    let make = async |title: &str, parent: Option<i64>| -> i64 {
        Post::create(
            db,
            NewPost {
                status: PostStatus::Publish,
                title: title.to_owned(),
                slug: title.to_lowercase().replace(' ', "-"),
                parent_id: parent,
                ..NewPost::new(author, "page")
            },
        )
        .await
        .unwrap()
        .id
    };
    let parent = make("Parent Page", None).await;
    let child = make("Child Page", Some(parent)).await;
    make("Grandchild", Some(child)).await;
    make("Other", None).await;

    let list = resource.data.list(db, &first_page(None)).await.unwrap();
    let shown = titles(&list.rows);
    let at = |name: &str| shown.iter().position(|t| t.ends_with(name)).unwrap();
    assert_eq!(shown[at("Parent Page")], "Parent Page");
    assert_eq!(shown[at("Child Page")], "\u{2014} Child Page");
    assert_eq!(shown[at("Grandchild")], "\u{2014} \u{2014} Grandchild");
    assert_eq!(at("Child Page"), at("Parent Page") + 1);
    assert_eq!(at("Grandchild"), at("Child Page") + 1);

    // Searching lists the matches flat.
    let found = resource
        .data
        .list(db, &first_page(Some("child")))
        .await
        .unwrap();
    let found = titles(&found.rows);
    assert!(
        found.iter().all(|t| !t.starts_with('\u{2014}')),
        "{found:?}"
    );
}

// Items 1 and 9 serve pages of the public site.

const THEME: &str = "twentytwentysix";

fn themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

/// A site with Twenty Twenty-Six and `/%postname%/` links, and an author.
async fn themed_site() -> (TestDatabase, i64) {
    let test = database().await;
    let author = site(test.db()).await;
    for (name, value) in [
        ("blogname", json!("Test Site")),
        ("permalink_structure", json!("/%postname%/")),
        ("stylesheet", json!(THEME)),
    ] {
        set_option(test.db(), name, &value).await.unwrap();
    }
    (test, author)
}

async fn make(
    db: &Database,
    author: i64,
    post_type: &str,
    status: PostStatus,
    title: &str,
    slug: &str,
) -> Post {
    Post::create(
        db,
        NewPost {
            status,
            title: title.to_owned(),
            slug: slug.to_owned(),
            content: format!("<p>Body of {title}</p>"),
            published_at: Some(
                chrono::NaiveDate::from_ymd_opt(2026, 3, 7)
                    .unwrap()
                    .and_hms_opt(8, 5, 9)
                    .unwrap(),
            ),
            ..NewPost::new(author, post_type)
        },
    )
    .await
    .unwrap()
}

async fn client(test: &TestDatabase, definitions: Vec<Definition>) -> Client {
    let config = Config {
        database_url: "unused: the database is passed in".to_owned(),
        secret_key: "unused".to_owned(),
        debug: false,
        upload_max_bytes: 1024,
        themes_dir: themes(),
        uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
        plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
        environment: Environment::Production,
        trusted_proxies: TrustedProxies::None,
    };
    let options = AppOptions {
        database: Some(test.shared()),
        definitions,
        ..AppOptions::default()
    };
    Client::tracked(rocket_with_options(config, options))
        .await
        .expect("the app ignites")
}

async fn fetch(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

// Item 1: Preview of a draft.

#[rocket::async_test]
async fn a_preview_shows_a_draft_in_the_themes_template() {
    let (test, author) = themed_site().await;
    let db = test.db();
    let draft = make(
        db,
        author,
        "post",
        PostStatus::Draft,
        "Secret Draft",
        "secret-draft",
    )
    .await;
    let pending = make(
        db,
        author,
        "page",
        PostStatus::Pending,
        "Pending Page",
        "pending-page",
    )
    .await;
    let trashed = make(db, author, "post", PostStatus::Trash, "Gone", "gone").await;
    let frontend = Frontend::new(
        test.shared(),
        Arc::new(Hooks::new()),
        load_theme(&themes().join(THEME)).expect("the theme loads"),
    );
    let page = |response: Response| match response {
        Response::Page { status, html } => (status, html),
        other => panic!("a page, got {other:?}"),
    };

    // The public URL of a draft is a 404; the preview of it is the post.
    let (status, html) = page(
        frontend
            .respond("/", &format!("p={}&preview=true", draft.id))
            .await
            .unwrap(),
    );
    assert_eq!(status, 404, "{html}");
    assert!(!html.contains("Secret Draft"));
    let (status, html) = page(
        frontend
            .respond_preview("/", &format!("p={}&preview=true", draft.id), draft.id)
            .await
            .unwrap(),
    );
    assert_eq!(status, 200, "{html}");
    assert!(html.contains("Secret Draft"), "{html}");
    assert!(html.contains("Body of Secret Draft"), "{html}");

    // A pending page too, with the page template.
    let (status, html) = page(
        frontend
            .respond_preview(
                "/",
                &format!("page_id={}&preview=true", pending.id),
                pending.id,
            )
            .await
            .unwrap(),
    );
    assert_eq!(status, 200, "{html}");
    assert!(html.contains("Pending Page"), "{html}");

    // A trashed post, and one that is not there, are 404s.
    for id in [trashed.id, 999_999] {
        let (status, _) = page(
            frontend
                .respond_preview("/", &format!("p={id}&preview=true"), id)
                .await
                .unwrap(),
        );
        assert_eq!(status, 404, "{id}");
    }
}

#[rocket::async_test]
async fn a_visitor_gets_no_preview_of_a_draft() {
    let (test, author) = themed_site().await;
    let draft = make(
        test.db(),
        author,
        "post",
        PostStatus::Draft,
        "Secret Draft",
        "secret-draft",
    )
    .await;
    let client = client(&test, Vec::new()).await;
    for uri in [
        format!("/?p={}&preview=true", draft.id),
        format!("/?p={}&preview=true&x=1", draft.id),
    ] {
        let (status, html) = fetch(&client, &uri).await;
        assert_eq!(status, Status::NotFound, "{uri}");
        assert!(!html.contains("Secret Draft"), "{uri}");
    }
}

// Item 9: the archive follows `has_archive`.

#[rocket::async_test]
async fn a_post_types_archive_follows_its_has_archive_option() {
    let (test, author) = themed_site().await;
    let db = test.db();
    for slug in ["with_archive", "without_archive"] {
        make(
            db,
            author,
            slug,
            PostStatus::Publish,
            &format!("A {slug} item"),
            &format!("{slug}-item"),
        )
        .await;
    }
    let types = vec![
        PostType::new("with_archive")
            .public(true)
            .has_archive(true)
            .build()
            .unwrap()
            .into(),
        PostType::new("without_archive")
            .public(true)
            .has_archive(false)
            .build()
            .unwrap()
            .into(),
    ];
    let client = client(&test, types).await;

    // On: the archive lists the posts, at the query and at its pretty path.
    for uri in ["/?post_type=with_archive", "/with_archive/"] {
        let (status, html) = fetch(&client, uri).await;
        assert_eq!(status, Status::Ok, "{uri}: {html}");
        assert!(html.contains("A with_archive item"), "{uri}: {html}");
    }
    // Off: no archive, by either address.
    for uri in ["/?post_type=without_archive", "/without_archive/"] {
        let (status, html) = fetch(&client, uri).await;
        assert_eq!(status, Status::NotFound, "{uri}: {html}");
        assert!(!html.contains("A without_archive item"), "{uri}");
    }
    // The single of a type with no archive is still served.
    let (status, html) = fetch(&client, "/without_archive/without_archive-item/").await;
    assert_eq!(status, Status::Ok, "{html}");
    assert!(html.contains("A without_archive item"));
}

#[rocket::async_test]
async fn a_type_the_registry_does_not_know_still_lists_its_posts() {
    let (test, author) = themed_site().await;
    make(
        test.db(),
        author,
        "stray",
        PostStatus::Publish,
        "A stray item",
        "stray-item",
    )
    .await;
    let client = client(&test, Vec::new()).await;
    let (status, html) = fetch(&client, "/?post_type=stray").await;
    assert_eq!(status, Status::Ok, "{html}");
    assert!(html.contains("A stray item"), "{html}");
}

#[test]
fn the_post_type_form_has_a_has_archive_box_after_public() {
    let source = repository_file("crates/mission-control-core/src/admin/managers/post_types.rs");
    assert!(
        source.contains("\"Has Archive\", FieldKindDef::Checkbox"),
        "{source}"
    );
    let public = source
        .find("            PUBLIC,\n            HAS_ARCHIVE,")
        .is_some();
    assert!(public, "Has Archive is in the basic card, after Public");
}

// Items 1, 2, 4 and 10: what the editor's script reads from the server.

#[rocket::async_test]
async fn a_drafts_permalink_line_links_to_its_preview_and_has_a_slug_to_edit() {
    let (test, author) = themed_site().await;
    let db = test.db();
    let draft = make(
        db,
        author,
        "post",
        PostStatus::Draft,
        "My Draft Post",
        "my-draft-post",
    )
    .await;
    let site = SiteLinks::load(db).await.unwrap();

    let sample = sample_permalink(db, &site, &draft, false, None, None)
        .await
        .unwrap();
    assert_eq!(
        sample.link, "/%postname%/",
        "no home option: links from the root"
    );
    assert_eq!(sample.slug, "my-draft-post");
    let link = view_link(db, &site, &draft, &sample).await.unwrap();
    assert!(link.preview);
    assert_eq!(link.url, format!("/?p={}&preview=true", draft.id));
    assert_eq!(preview_link(db, &site, &draft).await.unwrap(), link.url);
    let html = sample_permalink_html(&sample, Some(&link), draft.id, None);
    assert!(
        html.contains(&format!("target=\"wp-preview-{}\"", draft.id)),
        "{html}"
    );
    assert!(
        html.contains("<span id=\"editable-post-name\">my-draft-post</span>"),
        "{html}"
    );
    assert!(
        html.contains("class=\"edit-slug button button-small hide-if-no-js\""),
        "{html}"
    );

    // A new slug is sanitised and made unique, as the save will: nothing is saved here.
    make(db, author, "post", PostStatus::Publish, "Taken", "taken").await;
    let sample = sample_permalink(db, &site, &draft, false, Some("My title"), Some("Taken"))
        .await
        .unwrap();
    assert_eq!(sample.slug, "taken-2");
    let sample = sample_permalink(db, &site, &draft, false, Some("From The Title"), Some(""))
        .await
        .unwrap();
    assert_eq!(
        sample.slug, "from-the-title",
        "an empty slug is made from the title"
    );
    let stored = Post::query().find(db, draft.id).await.unwrap().unwrap();
    assert_eq!(
        stored.slug, "my-draft-post",
        "the slug endpoint does not save the post"
    );
}

#[rocket::async_test]
async fn a_published_posts_line_links_to_its_permalink_and_a_pages_keeps_its_path() {
    let (test, author) = themed_site().await;
    let db = test.db();
    set_option(db, "home", &json!("https://example.test"))
        .await
        .unwrap();
    let post = make(db, author, "post", PostStatus::Publish, "Hello", "hello").await;
    let parent = make(db, author, "page", PostStatus::Publish, "Parent", "parent").await;
    let child = Post::create(
        db,
        NewPost {
            status: PostStatus::Publish,
            title: "Kid".to_owned(),
            slug: "kid".to_owned(),
            parent_id: Some(parent.id),
            ..NewPost::new(author, "page")
        },
    )
    .await
    .unwrap();
    let site = SiteLinks::load(db).await.unwrap();

    let sample = sample_permalink(db, &site, &post, false, None, None)
        .await
        .unwrap();
    assert_eq!(sample.link, "https://example.test/%postname%/");
    let link = view_link(db, &site, &post, &sample).await.unwrap();
    assert!(!link.preview);
    assert_eq!(link.url, "https://example.test/hello/");

    let sample = sample_permalink(db, &site, &child, true, None, None)
        .await
        .unwrap();
    assert_eq!(sample.link, "https://example.test/parent/%postname%/");
    assert_eq!(sample.slug, "kid");
}

#[rocket::async_test]
async fn plain_permalinks_have_a_link_and_no_slug_to_edit() {
    let (test, author) = themed_site().await;
    let db = test.db();
    set_option(db, "permalink_structure", &json!(""))
        .await
        .unwrap();
    let post = make(db, author, "post", PostStatus::Publish, "Hello", "hello").await;
    let site = SiteLinks::load(db).await.unwrap();
    let sample = sample_permalink(db, &site, &post, false, None, None)
        .await
        .unwrap();
    let link = view_link(db, &site, &post, &sample).await.unwrap();
    let html = sample_permalink_html(
        &sample,
        Some(&link),
        post.id,
        Some("/mc-admin/options-permalink"),
    );
    assert!(!html.contains("edit-slug"), "{html}");
    assert!(html.contains("Change Permalink Structure"), "{html}");
}

#[rocket::async_test]
async fn the_revisions_list_has_each_saved_revision_with_its_author_and_a_read_only_view() {
    let (test, author) = themed_site().await;
    let db = test.db();
    let post = make(
        db,
        author,
        "post",
        PostStatus::Publish,
        "First title",
        "first",
    )
    .await;
    assert!(revisions(db, post.id).await.unwrap().is_empty());

    let mut edited = post.clone();
    edited.title = "Second title".to_owned();
    edited.content = "<p>Second body</p>".to_owned();
    let revision = save_revision(db, &edited, post.modified_at).await.unwrap();

    let list = revisions(db, post.id).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, revision.id);
    assert_eq!(list[0].author, "ann");
    assert!(list[0].ago.ends_with("min"), "{}", list[0].ago);
    assert!(list[0].date.contains(" at "), "{}", list[0].date);

    let view = revision_view(db, post.id, revision.id)
        .await
        .unwrap()
        .expect("a revision");
    assert_eq!(view["title"], "Second title");
    assert_eq!(view["content"], "<p>Second body</p>");
    assert_eq!(view["author"], "ann");
    // Another post's id, or the post itself, is not one of its revisions.
    assert!(
        revision_view(db, post.id + 1, revision.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(revision_view(db, post.id, post.id).await.unwrap().is_none());
}

#[test]
fn a_field_groups_default_value_is_offered_for_a_new_record_only() {
    use ignite_panel::ignite_core::FieldKindDef;
    use mission_control_core::types::{
        FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule,
    };

    let def = PostTypeDef {
        public: true,
        supports: vec![Support::Title],
        origin: Origin::Code,
        ..PostTypeDef::new("book", "Books", "Book")
    };
    let mut title = FieldDef::new(
        "field_ecfd8d4df1a35",
        "book_title",
        "Book title",
        FieldKindDef::Text,
    );
    title.default_value = json!("Untitled Book");
    let mut pages = FieldDef::new("field_pages", "pages", "Pages", FieldKindDef::Number);
    pages.default_value = json!(100);
    let mut featured = FieldDef::new(
        "field_featured",
        "featured",
        "Featured",
        FieldKindDef::Checkbox,
    );
    featured.default_value = json!(true);
    let none = FieldDef::new("field_none", "none", "None", FieldKindDef::Text);
    let registry = Registry::default();
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields: vec![title, pages, featured, none],
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: "book".into(),
            }]],
            ..FieldGroupDef::new("group_book", "Book details")
        })
        .unwrap();

    let defaults = new_post_defaults(&registry, &def);
    assert_eq!(
        defaults.get("field_ecfd8d4df1a35").map(String::as_str),
        Some("Untitled Book")
    );
    assert_eq!(defaults.get("field_pages").map(String::as_str), Some("100"));
    assert_eq!(
        defaults.get("field_featured").map(String::as_str),
        Some("1")
    );
    assert!(!defaults.contains_key("field_none"), "{defaults:?}");
    // A post type the group is not shown on has none.
    let other = PostTypeDef::new("film", "Films", "Film");
    assert!(new_post_defaults(&registry, &other).is_empty());

    // The script fills a field on the New screen only, and only while it is empty.
    let script = repository_file("assets/editor/post-tools.js");
    assert!(script.contains("if (where.isNew) {"), "{script}");
    assert!(
        script.contains("if (control.value !== '') {\n      return false;"),
        "{script}"
    );
}

#[test]
fn the_editor_script_does_what_wordpress_s_post_js_does() {
    let script = repository_file("assets/editor/post-tools.js");
    for expected in [
        // The Author select starts on the current user.
        "context.user.id",
        // Preview: a window of its own.
        "target: 'wp-preview-' + post.id",
        // The Permalink line: Edit, OK, Cancel, Enter, Escape, the slug endpoint.
        "action=sample-permalink",
        "'OK'",
        "'Cancel'",
        "event.key === 'Enter'",
        "event.key === 'Escape'",
        "if (wanted === full) {",
        "view.hidden = true",
        "realSlug.value = input.value",
        "new-post-slug",
        // Revisions.
        "action=get-revision",
        "sandbox: ''",
    ] {
        assert!(script.contains(expected), "{expected}");
    }
    // The bundle serves it, and the editor loads it on a post type's form.
    let editor = repository_file("assets/editor/editor.js");
    assert!(editor.contains("post-tools.js"), "{editor}");
    let bundle = repository_file("crates/mission-control/src/editor.rs");
    assert!(
        bundle.contains("\"js/post-tools.js\" => \"post-tools.js\""),
        "{bundle}"
    );
}

#[test]
fn an_image_field_gets_the_media_picker_with_a_preview() {
    let script = repository_file("assets/editor/featured.js");
    assert!(
        script.contains("input[data-ignite-media=\"image\"]"),
        "{script}"
    );
    assert!(script.contains("set: 'Add Image'"), "{script}");
    assert!(script.contains("title: 'Select Image'"), "{script}");
    // `editor.js` loads the picker when the form has an image field.
    let editor = repository_file("assets/editor/editor.js");
    assert!(
        editor.contains("input[data-ignite-media=\"image\"]"),
        "{editor}"
    );
    // Ignite's `Image` kind is the field the manager's "image" type makes.
    let manager = repository_file("crates/mission-control-core/src/admin/managers/field_groups.rs");
    assert!(
        manager.contains("\"image\" => FieldKindDef::Image"),
        "{manager}"
    );
}

/// MySQL and MariaDB only: the routes the editor's script calls, as a signed-in administrator
/// and as a visitor, and the preview of a draft on the public site.
#[test]
fn the_editor_routes_answer_the_user_who_may_edit_the_post() {
    run("editor_fixes_routes", |client, db| async move {
        let (admin_id, admin) = user(&db, "ada", "administrator").await;
        set_option(&db, "permalink_structure", &json!("/%postname%/"))
            .await
            .unwrap();
        sign_in(&client, &admin).await;
        let id = new_post(
            &client,
            "post",
            &[("title", "Route Draft"), ("status", "draft")],
        )
        .await;

        // The context of a new post: the user, and (here) no defaults.
        let (status, body) = get(
            &client,
            "/mc-admin/admin-ajax.php?action=mc-editor-context&post_type=post",
        )
        .await;
        assert_eq!(status, Status::Ok, "{body}");
        let context: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(context["user"]["id"], admin_id);
        assert!(context.get("post").is_none(), "{body}");

        // The context of the draft: its preview, the Permalink line, and its revisions.
        let (status, body) = get(
            &client,
            &format!("/mc-admin/admin-ajax.php?action=mc-editor-context&post_type=post&post={id}"),
        )
        .await;
        assert_eq!(status, Status::Ok, "{body}");
        let context: Value = serde_json::from_str(&body).unwrap();
        let details = &context["post"];
        assert_eq!(details["status"], "draft");
        assert_eq!(details["preview_url"], format!("/?p={id}&preview=true"));
        let html = details["permalink_html"].as_str().unwrap();
        assert!(html.contains("edit-slug"), "{html}");
        assert!(details["revisions"].is_array(), "{body}");

        // The slug endpoint answers the line for the new slug, and saves nothing.
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/admin-ajax.php?action=sample-permalink",
            &[
                ("_token", &csrf),
                ("post_id", &id.to_string()),
                ("new_slug", "A New Slug"),
                ("new_title", "Route Draft"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::Ok);
        let line = response.into_string().await.unwrap_or_default();
        assert!(
            line.contains("<span id=\"editable-post-name-full\">a-new-slug</span>"),
            "{line}"
        );
        let stored = Post::query().find(&*db, id).await.unwrap().unwrap();
        assert_ne!(stored.slug, "a-new-slug");

        // The preview: the draft for the user who may edit it, a 404 for a visitor.
        let (status, html) = get(&client, &format!("/?p={id}&preview=true")).await;
        assert_eq!(status, Status::Ok, "{html}");
        assert!(html.contains("Route Draft"), "{html}");
        sign_out(&client).await;
        let (status, html) = get(&client, &format!("/?p={id}&preview=true")).await;
        assert_eq!(status, Status::NotFound, "{html}");
        let (status, _) = get(
            &client,
            &format!("/mc-admin/admin-ajax.php?action=mc-editor-context&post_type=post&post={id}"),
        )
        .await;
        assert_ne!(status, Status::Ok);
    });
}
