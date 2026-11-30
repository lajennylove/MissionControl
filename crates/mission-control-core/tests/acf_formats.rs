//! Tests for the formats ACF applies when a field is read (MC-T09, gap 2): a wysiwyg field through
//! the `the_content` filters, a textarea's `wpautop`, a post object's and a relationship's posts, a
//! taxonomy's terms, a user, a file, and a gallery. Each is formatted as `get_field` formats it by
//! default, and its stored value is the one a save writes. They run on the database in
//! `MC_TEST_DATABASE_URL`, or on a fresh SQLite file when it is unset.

mod common;

use std::borrow::Cow;
use std::sync::Arc;

use common::{post_type, setup};
use ignite_core::FieldKindDef;
use mission_control_core::content::{
    NewPost, NewTerm, Post, PostStatus, Shortcodes, Taxonomy, Term, get_post_meta, set_post_meta,
};
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::types::FieldOptions;
use mission_control_core::types::{
    FieldDef, FieldGroupDef, LocationOperator, LocationParam, LocationRule, Origin, Registry,
    create_auto_draft, get_field, get_field_with, update_field,
};
use mission_control_testing::database;
use orbit_orm::Database;
use serde_json::{Value, json};

/// A field of `kind` whose settings are `settings` (each as a `(key, value)` pair).
fn field(key: &str, name: &str, kind: FieldKindDef, settings: &[(&str, Value)]) -> FieldDef {
    let mut field = FieldDef::new(key, name, name, kind);
    for (setting, value) in settings {
        field.settings.insert((*setting).to_owned(), value.clone());
    }
    field
}

/// The group on `slug` with one field per format under test.
fn register_fields(registry: &Registry, slug: &str) {
    let fields = vec![
        field("field_body", "body", FieldKindDef::Wysiwyg, &[]),
        field(
            "field_lines",
            "lines",
            FieldKindDef::Textarea,
            &[("new_lines", json!("wpautop"))],
        ),
        field("field_book", "book", FieldKindDef::PostObject, &[]),
        field(
            "field_book_id",
            "book_id",
            FieldKindDef::PostObject,
            &[("return_format", json!("id"))],
        ),
        field("field_related", "related", FieldKindDef::Relationship, &[]),
        field(
            "field_related_ids",
            "related_ids",
            FieldKindDef::Relationship,
            &[("return_format", json!("id"))],
        ),
        field(
            "field_genre",
            "genre",
            FieldKindDef::Taxonomy,
            &[("taxonomy", json!("genre"))],
        ),
        field(
            "field_genre_obj",
            "genre_obj",
            FieldKindDef::Taxonomy,
            &[
                ("taxonomy", json!("genre")),
                ("return_format", json!("object")),
            ],
        ),
        field("field_reader", "reader", FieldKindDef::User, &[]),
        field("field_guide", "guide", FieldKindDef::File, &[]),
        field(
            "field_guide_url",
            "guide_url",
            FieldKindDef::File,
            &[("return_format", json!("url"))],
        ),
        field("field_pictures", "pictures", FieldKindDef::Gallery, &[]),
        field(
            "field_picture_urls",
            "picture_urls",
            FieldKindDef::Gallery,
            &[("return_format", json!("url"))],
        ),
    ];
    registry
        .register(FieldGroupDef {
            origin: Origin::Code,
            fields,
            location: vec![vec![LocationRule {
                param: LocationParam::PostType,
                operator: LocationOperator::Is,
                value: slug.into(),
            }]],
            ..FieldGroupDef::new("group_formats", "Formats")
        })
        .unwrap();
}

/// A post of `post_type` titled `title`, written by `author`.
async fn post(db: &Database, author: i64, post_type: &str, title: &str) -> Post {
    Post::create(
        db,
        NewPost {
            title: title.into(),
            ..NewPost::new(author, post_type)
        },
    )
    .await
    .unwrap()
}

/// A file attached to a post (`attachment`), with its MIME type and storage path.
async fn attachment(db: &Database, author: i64, title: &str, mime: &str, file: &str) -> Post {
    let attached = Post::create(
        db,
        NewPost {
            status: PostStatus::Inherit,
            title: title.into(),
            mime_type: mime.into(),
            ..NewPost::new(author, "attachment")
        },
    )
    .await
    .unwrap();
    set_post_meta(db, attached.id, "_wp_attached_file", &json!(file))
        .await
        .unwrap();
    attached
}

#[tokio::test]
async fn a_wysiwyg_field_is_formatted_as_the_the_content_filters_format_it() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let hooks = Arc::new(Hooks::new());
    let shortcodes = Arc::new(Shortcodes::new());
    shortcodes.register_the_content(&hooks);
    shortcodes
        .add_shortcode("hello", Owner::Plugin("p".into()), |_, _| "HELLO".into())
        .unwrap();
    let registry = Registry::default().with_hooks(Arc::clone(&hooks));
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "body", &json!("One\n\n[hello]"))
        .await
        .unwrap();

    // acf_the_content: wpautop, then shortcodes (the_content's default filters). A shortcode alone
    // in its paragraph is taken out of it, as shortcode_unautop does.
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "body")
            .await
            .unwrap()
            .unwrap(),
        "<p>One</p>\nHELLO\n"
    );
    // format_value off gives the stored HTML.
    assert_eq!(
        get_field_with(
            db,
            &registry,
            draft.id,
            "body",
            FieldOptions {
                format: false,
                escape: false
            }
        )
        .await
        .unwrap()
        .unwrap(),
        json!("One\n\n[hello]")
    );
}

#[tokio::test]
async fn a_wysiwyg_field_without_hooks_gets_paragraphs_only() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "body", &json!("One\n\nTwo"))
        .await
        .unwrap();
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "body")
            .await
            .unwrap()
            .unwrap(),
        "<p>One</p>\n<p>Two</p>\n"
    );
    // Block markup is left to its blocks, as `do_blocks` removes wpautop.
    let blocks = "<!-- wp:paragraph -->\n<p>Hi</p>\n<!-- /wp:paragraph -->";
    set_post_meta(db, draft.id, "body", &json!(blocks))
        .await
        .unwrap();
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "body")
            .await
            .unwrap()
            .unwrap(),
        blocks
    );
}

#[tokio::test]
async fn a_textarea_with_new_lines_wpautop_makes_paragraphs() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "lines", &json!("One\n\nTwo\nlines"))
        .await
        .unwrap();
    assert_eq!(
        get_field::<String>(db, &registry, draft.id, "lines")
            .await
            .unwrap()
            .unwrap(),
        "<p>One</p>\n<p>Two<br />\nlines</p>\n"
    );
}

#[tokio::test]
async fn a_post_object_is_the_post_by_default_and_its_id_on_request() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let book = post(db, author, "rs_fmt", "Dune").await;
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "book", &json!(book.id))
        .await
        .unwrap();
    set_post_meta(db, draft.id, "book_id", &json!(book.id))
        .await
        .unwrap();

    let object = get_field::<Value>(db, &registry, draft.id, "book")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object["ID"], json!(book.id));
    assert_eq!(object["post_title"], json!("Dune"));
    assert_eq!(object["post_type"], json!("rs_fmt"));
    assert_eq!(object["post_name"], json!(book.slug));
    assert_eq!(
        get_field::<i64>(db, &registry, draft.id, "book_id")
            .await
            .unwrap(),
        Some(book.id)
    );

    // A post that no longer exists gives no value.
    set_post_meta(db, draft.id, "book", &json!(987_654))
        .await
        .unwrap();
    assert_eq!(
        get_field::<Value>(db, &registry, draft.id, "book")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_relationship_is_its_posts_by_default_and_their_ids_on_request() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let dune = post(db, author, "rs_fmt", "Dune").await;
    let emma = post(db, author, "rs_fmt", "Emma").await;
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    // The third id is a post that was deleted: it is left out.
    let stored = json!([dune.id, emma.id, 987_654]);
    set_post_meta(db, draft.id, "related", &stored)
        .await
        .unwrap();
    set_post_meta(db, draft.id, "related_ids", &stored)
        .await
        .unwrap();

    let posts = get_field::<Value>(db, &registry, draft.id, "related")
        .await
        .unwrap()
        .unwrap();
    let titles: Vec<&str> = posts
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["post_title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Dune", "Emma"]);
    assert_eq!(
        get_field::<Vec<i64>>(db, &registry, draft.id, "related_ids")
            .await
            .unwrap()
            .unwrap(),
        vec![dune.id, emma.id]
    );
    // The stored value is the ids, as a save writes them.
    assert_eq!(
        get_field_with(
            db,
            &registry,
            draft.id,
            "related",
            FieldOptions {
                format: false,
                escape: false
            }
        )
        .await
        .unwrap()
        .unwrap(),
        stored
    );
}

#[tokio::test]
async fn a_taxonomy_is_its_term_id_by_default_and_the_term_on_request() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let genre = Taxonomy {
        name: Cow::Borrowed("genre"),
        hierarchical: false,
        object_types: Cow::Borrowed(&[]),
    };
    let sf = Term::create(db, &genre, NewTerm::new("Science Fiction"))
        .await
        .unwrap();
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "genre", &json!(sf.term_id))
        .await
        .unwrap();
    set_post_meta(db, draft.id, "genre_obj", &json!(sf.term_id))
        .await
        .unwrap();

    assert_eq!(
        get_field::<i64>(db, &registry, draft.id, "genre")
            .await
            .unwrap(),
        Some(sf.term_id)
    );
    let object = get_field::<Value>(db, &registry, draft.id, "genre_obj")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(object["term_id"], json!(sf.term_id));
    assert_eq!(object["name"], json!("Science Fiction"));
    assert_eq!(object["slug"], json!("science-fiction"));
    assert_eq!(object["taxonomy"], json!("genre"));
}

#[tokio::test]
async fn a_user_field_is_the_user_as_an_array_by_default() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "reader", &json!(author))
        .await
        .unwrap();

    let user = get_field::<Value>(db, &registry, draft.id, "reader")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(user["ID"], json!(author));
    assert!(
        user["user_login"]
            .as_str()
            .is_some_and(|login| !login.is_empty())
    );
    assert_eq!(user["display_name"], user["user_login"]);
    assert!(user["user_email"].is_string());
}

#[tokio::test]
async fn a_file_field_is_the_attachment_as_an_array_by_default_and_its_url_on_request() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let guide = attachment(db, author, "Guide", "application/pdf", "2026/11/guide.pdf").await;
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "guide", &json!(guide.id))
        .await
        .unwrap();
    set_post_meta(db, draft.id, "guide_url", &json!(guide.id))
        .await
        .unwrap();

    let file = get_field::<Value>(db, &registry, draft.id, "guide")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(file["ID"], json!(guide.id));
    assert_eq!(file["title"], json!("Guide"));
    assert_eq!(file["mime_type"], json!("application/pdf"));
    assert_eq!(file["filename"], json!("guide.pdf"));
    assert!(file["url"].as_str().unwrap().ends_with("2026/11/guide.pdf"));
    let url = get_field::<String>(db, &registry, draft.id, "guide_url")
        .await
        .unwrap()
        .unwrap();
    assert!(url.ends_with("2026/11/guide.pdf"));
}

/// Gap 6: an image's array carries the keys ACF's attachment arrays do: `filesize`, `sizes` (each
/// registered size's URL, width, height and orientation), `author` (the author's id as text) and
/// `link` (the attachment's page, as WordPress's plain `?attachment_id=` link).
#[tokio::test]
async fn an_image_array_carries_filesize_sizes_author_and_link_as_acf_does() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let picture = attachment(db, author, "Rocket", "image/jpeg", "2026/11/rocket.jpg").await;
    set_post_meta(
        db,
        picture.id,
        "_wp_attachment_metadata",
        &json!({
            "width": 800,
            "height": 600,
            "file": "2026/11/rocket.jpg",
            "filesize": 12345,
            "sizes": {
                "thumbnail": {
                    "file": "rocket-150x150.jpg",
                    "width": 150,
                    "height": 150,
                    "mime-type": "image/jpeg",
                    "filesize": 900
                }
            }
        }),
    )
    .await
    .unwrap();
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    set_post_meta(db, draft.id, "guide", &json!(picture.id))
        .await
        .unwrap();

    let array = get_field::<Value>(db, &registry, draft.id, "guide")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(array["filesize"], json!(12345));
    assert_eq!(array["author"], json!(author.to_string()));
    assert!(
        array["link"]
            .as_str()
            .unwrap()
            .ends_with(&format!("?attachment_id={}", picture.id)),
        "{array}"
    );
    assert_eq!(array["sizes"]["thumbnail"]["width"], json!(150));
    assert_eq!(array["sizes"]["thumbnail"]["height"], json!(150));
    assert_eq!(
        array["sizes"]["thumbnail"]["orientation"],
        json!("landscape")
    );
    assert!(
        array["sizes"]["thumbnail"]["url"]
            .as_str()
            .unwrap()
            .ends_with("2026/11/rocket-150x150.jpg")
    );
    assert_eq!(array["sizes"]["full"]["width"], json!(800));
}

#[tokio::test]
async fn a_gallery_is_its_images_as_arrays_by_default_and_their_urls_on_request() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let first = attachment(db, author, "Rocket", "image/jpeg", "2026/11/rocket.jpg").await;
    let second = attachment(db, author, "Moon", "image/png", "2026/11/moon.png").await;
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();
    let stored = json!([first.id, second.id]);
    set_post_meta(db, draft.id, "pictures", &stored)
        .await
        .unwrap();
    set_post_meta(db, draft.id, "picture_urls", &stored)
        .await
        .unwrap();

    let pictures = get_field::<Value>(db, &registry, draft.id, "pictures")
        .await
        .unwrap()
        .unwrap();
    let titles: Vec<&str> = pictures
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Rocket", "Moon"]);
    assert_eq!(pictures[1]["mime_type"], json!("image/png"));
    let urls = get_field::<Vec<String>>(db, &registry, draft.id, "picture_urls")
        .await
        .unwrap()
        .unwrap();
    assert!(urls[0].ends_with("rocket.jpg") && urls[1].ends_with("moon.png"));
}

#[tokio::test]
async fn a_relationship_written_with_numeric_text_is_stored_as_ids() {
    let test = database().await;
    let db = test.db();
    let author = setup(db).await;
    let registry = Registry::default();
    registry.register(post_type("rs_fmt")).unwrap();
    register_fields(&registry, "rs_fmt");
    let dune = post(db, author, "rs_fmt", "Dune").await;
    let emma = post(db, author, "rs_fmt", "Emma").await;
    let draft = create_auto_draft(db, "rs_fmt", author).await.unwrap();

    // A form sends the ids as text; they are stored as numbers, as the field's readers expect.
    assert!(
        update_field(
            db,
            &registry,
            draft.id,
            "related_ids",
            json!([dune.id.to_string(), emma.id.to_string()]),
        )
        .await
        .unwrap()
    );
    assert_eq!(
        get_post_meta(db, draft.id, "related_ids").await.unwrap(),
        Some(json!([dune.id, emma.id]))
    );
}
