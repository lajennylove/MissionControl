//! Posts and pages (plan section 6, pass 5): statuses, slugs, dates, authors, parents backfilled
//! after every post exists, terms, post meta, and a second run that adds nothing.

use std::collections::HashMap;

use mission_control_core::content::{NewTerm, Post, PostStatus, Taxonomy, Term, get_post_meta};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::posts::{Authors, import_posts};
use mission_control_import::wxr::{Author, Item, ItemTerm, Meta, Wxr};
use mission_control_testing::{create_users_table, database, unique_email};
use orbit_orm::{Database, Value, raw};
use serde_json::json;

const SITE: &str = "https://blog.example.com";

/// A database with the core migrations applied and two users: the importing admin and `ann`.
/// Returns the test database and the author map for the import.
async fn ready() -> (mission_control_testing::TestDatabase, Authors) {
    let test = database().await;
    let db = test.db();
    create_users_table(db).await;
    migrator()
        .expect("the core migrations are valid")
        .run(db)
        .await
        .expect("the core migrations run");
    let admin = user(db, "admin").await;
    let ann = user(db, "ann").await;
    let authors = Authors {
        by_login: HashMap::from([("ann".to_owned(), ann)]),
        admin,
    };
    (test, authors)
}

async fn user(db: &Database, login: &str) -> i64 {
    raw::execute(
        db,
        "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
        &[login.into(), unique_email(login).into(), "hash".into()],
    )
    .await
    .expect("inserts a user");
    raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
        .await
        .expect("reads the user id")
}

/// A WXR item of type `post`, published, by nobody in particular.
fn item(post_id: i64, title: &str) -> Item {
    Item {
        post_id,
        title: title.into(),
        status: "publish".into(),
        post_type: "post".into(),
        post_date_gmt: "2026-05-01 10:00:00".into(),
        post_modified_gmt: "2026-05-02 11:00:00".into(),
        ..Item::default()
    }
}

fn file(items: Vec<Item>) -> Wxr {
    Wxr {
        items,
        ..Wxr::default()
    }
}

async fn count(db: &Database, sql: &str, params: &[Value]) -> i64 {
    let row: Option<(i64,)> = raw::fetch_optional(db, sql, params)
        .await
        .expect("reads a count");
    row.expect("a count row").0
}

/// The stored post with this title and type, the only one with it.
async fn stored(db: &Database, post_type: &str, title: &str) -> Post {
    let posts = Post::of_type(post_type).get(db).await.expect("lists posts");
    let mut found: Vec<Post> = posts.into_iter().filter(|p| p.title == title).collect();
    assert_eq!(found.len(), 1, "one {post_type} titled {title:?}");
    found.remove(0)
}

#[tokio::test]
async fn statuses_map_one_to_one_and_auto_drafts_are_skipped() {
    let (test, authors) = ready().await;
    let db = test.db();
    let mut items = Vec::new();
    for (i, status) in [
        "publish", "draft", "pending", "private", "future", "trash", "inherit",
    ]
    .iter()
    .enumerate()
    {
        items.push(Item {
            status: (*status).into(),
            ..item(100 + i as i64, &format!("status {status}"))
        });
    }
    items.push(Item {
        status: "auto-draft".into(),
        ..item(200, "never saved")
    });

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 7);
    assert_eq!(pass.skipped.len(), 1);
    assert_eq!(pass.skipped[0].source_id, 200);
    assert!(pass.skipped[0].reason.contains("auto-draft"));
    assert_eq!(
        stored(db, "post", "status publish").await.status,
        PostStatus::Publish
    );
    assert_eq!(
        stored(db, "post", "status draft").await.status,
        PostStatus::Draft
    );
    assert_eq!(
        stored(db, "post", "status pending").await.status,
        PostStatus::Pending
    );
    assert_eq!(
        stored(db, "post", "status private").await.status,
        PostStatus::Private
    );
    assert_eq!(
        stored(db, "post", "status future").await.status,
        PostStatus::Future
    );
    assert_eq!(
        stored(db, "post", "status trash").await.status,
        PostStatus::Trash
    );
    assert_eq!(
        stored(db, "post", "status inherit").await.status,
        PostStatus::Inherit
    );
}

#[tokio::test]
async fn an_unknown_status_is_skipped_and_listed() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![Item {
        status: "archived".into(),
        ..item(1, "odd status")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.skipped.len(), 1);
    assert!(pass.skipped[0].reason.contains("archived"));
    assert_eq!(count(db, "SELECT COUNT(*) FROM posts", &[]).await, 0);
}

#[tokio::test]
async fn slugs_are_made_from_the_name_or_the_title_and_are_unique() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        Item {
            post_name: "hello-world".into(),
            ..item(1, "Hello, world")
        },
        // The same slug, and a title that makes the same slug when the name is empty.
        Item {
            post_name: "hello-world".into(),
            ..item(2, "Hello again")
        },
        item(3, "Hello world"),
        Item {
            status: "draft".into(),
            post_name: "hello-world".into(),
            ..item(4, "Third draft")
        },
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 4);
    let mut slugs: Vec<String> = Post::of_type("post")
        .get(db)
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.slug)
        .collect();
    slugs.sort();
    assert_eq!(
        slugs,
        vec![
            "hello-world",
            "hello-world-2",
            "hello-world-3",
            "hello-world-4"
        ]
    );
}

#[tokio::test]
async fn a_child_is_linked_to_a_parent_listed_after_it() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        Item {
            post_type: "page".into(),
            post_parent: 10,
            post_name: "team-lead".into(),
            ..item(11, "Team lead")
        },
        Item {
            post_type: "page".into(),
            post_name: "team".into(),
            ..item(10, "Team")
        },
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 2);
    assert_eq!(pass.parents_backfilled, 1);
    assert!(pass.parent_missing.is_empty());
    let parent = stored(db, "page", "Team").await;
    let child = stored(db, "page", "Team lead").await;
    assert_eq!(child.parent_id, Some(parent.id));
    assert_eq!(child.slug, "team-lead");
}

#[tokio::test]
async fn a_parent_not_in_the_file_leaves_the_post_at_the_top_and_is_reported() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![Item {
        post_type: "page".into(),
        post_parent: 999,
        ..item(11, "Orphan")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 1);
    assert_eq!(pass.parent_missing.len(), 1);
    assert_eq!(pass.parent_missing[0].source_id, 11);
    assert_eq!(stored(db, "page", "Orphan").await.parent_id, None);
}

#[tokio::test]
async fn an_unknown_author_uses_the_importing_admin_and_is_reported() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        Item {
            creator: "ann".into(),
            ..item(1, "By ann")
        },
        Item {
            creator: "ghost".into(),
            ..item(2, "By ghost")
        },
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(
        stored(db, "post", "By ann").await.author_id,
        authors.by_login["ann"]
    );
    assert_eq!(
        stored(db, "post", "By ghost").await.author_id,
        authors.admin
    );
    assert_eq!(pass.author_fallback.len(), 1);
    assert_eq!(pass.author_fallback[0].source_id, 2);
    assert!(pass.author_fallback[0].reason.contains("ghost"));
}

#[tokio::test]
async fn attachments_are_left_to_the_media_pass_and_counted() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        Item {
            post_type: "attachment".into(),
            attachment_url: "https://blog.example.com/a.jpg".into(),
            ..item(5, "a")
        },
        item(6, "A post"),
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.attachments_left_to_media, 1);
    assert_eq!(pass.imported, 1);
    assert!(pass.skipped.is_empty());
    assert_eq!(count(db, "SELECT COUNT(*) FROM posts", &[]).await, 1);
}

#[tokio::test]
async fn an_unknown_post_type_and_menu_items_are_skipped_and_listed() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        Item {
            post_type: "product".into(),
            ..item(1, "A product")
        },
        Item {
            post_type: "nav_menu_item".into(),
            ..item(2, "A menu item")
        },
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.skipped.len(), 2);
    assert!(pass.skipped[0].reason.contains("product"));
    assert!(pass.skipped[1].reason.contains("menu"));
}

#[tokio::test]
async fn comments_and_sticky_are_dropped_and_counted() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![Item {
        comment_count: 3,
        is_sticky: true,
        ..item(1, "Chatty")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 1);
    assert_eq!(pass.comments_dropped, 3);
    assert_eq!(pass.sticky_dropped, 1);
}

#[tokio::test]
async fn dates_are_gmt_and_a_zero_date_is_no_date() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![
        item(1, "Dated"),
        Item {
            status: "draft".into(),
            post_date_gmt: "0000-00-00 00:00:00".into(),
            ..item(2, "Undated")
        },
        Item {
            post_date_gmt: "not a date".into(),
            ..item(3, "Bad date")
        },
    ];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    assert_eq!(pass.imported, 2);
    assert_eq!(pass.skipped.len(), 1);
    assert_eq!(pass.skipped[0].source_id, 3);
    let dated = stored(db, "post", "Dated").await;
    assert_eq!(
        dated.published_at.unwrap().to_string(),
        "2026-05-01 10:00:00"
    );
    assert_eq!(dated.modified_at.to_string(), "2026-05-02 11:00:00");
    assert_eq!(stored(db, "post", "Undated").await.published_at, None);
}

#[tokio::test]
async fn menu_order_and_password_are_copied() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![Item {
        menu_order: 4,
        post_password: "open sesame".into(),
        ..item(1, "Guarded")
    }];

    import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    let post = stored(db, "post", "Guarded").await;
    assert_eq!(post.menu_order, 4);
    assert_eq!(post.password.as_deref(), Some("open sesame"));
}

#[tokio::test]
async fn terms_the_item_is_filed_under_are_attached() {
    let (test, authors) = ready().await;
    let db = test.db();
    let travel = Term::create(db, &Taxonomy::CATEGORY, NewTerm::new("Travel"))
        .await
        .unwrap();
    let items = vec![Item {
        terms: vec![
            ItemTerm {
                domain: "category".into(),
                nicename: "travel".into(),
                name: "Travel".into(),
            },
            ItemTerm {
                domain: "post_tag".into(),
                nicename: "missing".into(),
                name: "Missing".into(),
            },
        ],
        ..item(1, "Trip")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    let post = stored(db, "post", "Trip").await;
    let linked = count(
        db,
        "SELECT COUNT(*) FROM term_relationships WHERE object_id = ? AND term_taxonomy_id = ?",
        &[Value::Int(post.id), Value::Int(travel.term_taxonomy_id)],
    )
    .await;
    assert_eq!(linked, 1);
    assert_eq!(pass.dropped_terms.len(), 1);
    assert!(pass.dropped_terms[0].reason.contains("missing"));
}

#[tokio::test]
async fn post_meta_is_copied_and_the_ids_in_it_are_remapped_or_dropped() {
    let (test, authors) = ready().await;
    let db = test.db();
    // An attachment this import already mapped, as the media pass would.
    let photo = Post::create(
        db,
        mission_control_core::content::NewPost {
            post_type: "attachment".into(),
            status: PostStatus::Inherit,
            title: "photo".into(),
            ..mission_control_core::content::NewPost::new(authors.admin, "attachment")
        },
    )
    .await
    .unwrap();
    ledger::record(db, SourceKind::Attachment, SITE, 55, photo.id)
        .await
        .unwrap();
    let items = vec![Item {
        meta: vec![
            Meta {
                key: "subtitle".into(),
                value: "s:5:\"Hello\";".into(),
            },
            Meta {
                key: "_thumbnail_id".into(),
                value: "55".into(),
            },
            Meta {
                key: "_edit_last".into(),
                value: "3".into(),
            },
            Meta {
                key: "_edit_lock".into(),
                value: "1700000000:3".into(),
            },
            Meta {
                key: "tags_seen".into(),
                value: "O:8:\"stdClass\":0:{}".into(),
            },
        ],
        ..item(1, "Meta")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    let post = stored(db, "post", "Meta").await;
    assert_eq!(
        get_post_meta(db, post.id, "subtitle").await.unwrap(),
        Some(json!("Hello"))
    );
    assert_eq!(
        get_post_meta(db, post.id, "_thumbnail_id").await.unwrap(),
        Some(json!(photo.id))
    );
    assert_eq!(
        get_post_meta(db, post.id, "_edit_lock").await.unwrap(),
        None
    );
    assert_eq!(
        get_post_meta(db, post.id, "_edit_last").await.unwrap(),
        None
    );
    assert_eq!(get_post_meta(db, post.id, "tags_seen").await.unwrap(), None);
    let keys: Vec<&str> = pass
        .dropped_meta
        .iter()
        .map(|m| m.reason.as_str())
        .collect();
    assert!(keys.iter().any(|r| r.contains("_edit_last")));
    assert!(keys.iter().any(|r| r.contains("tags_seen")));
}

#[tokio::test]
async fn a_thumbnail_whose_attachment_was_not_imported_is_dropped_and_reported() {
    let (test, authors) = ready().await;
    let db = test.db();
    let items = vec![Item {
        meta: vec![Meta {
            key: "_thumbnail_id".into(),
            value: "77".into(),
        }],
        ..item(1, "No photo")
    }];

    let pass = import_posts(db, SITE, &file(items), &authors)
        .await
        .unwrap();

    let post = stored(db, "post", "No photo").await;
    assert_eq!(
        get_post_meta(db, post.id, "_thumbnail_id").await.unwrap(),
        None
    );
    assert!(
        pass.dropped_meta
            .iter()
            .any(|m| m.reason.contains("featured image"))
    );
}

#[tokio::test]
async fn a_second_run_adds_nothing() {
    let (test, authors) = ready().await;
    let db = test.db();
    let wxr = file(vec![
        item(1, "One"),
        Item {
            post_type: "page".into(),
            post_name: "about".into(),
            ..item(2, "About")
        },
        Item {
            post_type: "page".into(),
            post_parent: 2,
            post_name: "team".into(),
            ..item(3, "Team")
        },
    ]);
    import_posts(db, SITE, &wxr, &authors).await.unwrap();
    let before = count(db, "SELECT COUNT(*) FROM posts", &[]).await;

    let again = import_posts(db, SITE, &wxr, &authors).await.unwrap();

    assert_eq!(again.imported, 0);
    assert_eq!(again.already_imported, 3);
    assert_eq!(again.reimported, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM posts", &[]).await, before);
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM wp2mc_import_map WHERE source_kind = 'post'",
            &[]
        )
        .await,
        3
    );
}

#[tokio::test]
async fn a_mapped_row_that_was_deleted_is_imported_again_and_the_map_moves() {
    let (test, authors) = ready().await;
    let db = test.db();
    let wxr = file(vec![item(1, "Gone")]);
    import_posts(db, SITE, &wxr, &authors).await.unwrap();
    let first = stored(db, "post", "Gone").await;
    assert!(first.delete(db).await.unwrap());

    let again = import_posts(db, SITE, &wxr, &authors).await.unwrap();

    assert_eq!(again.reimported, 1);
    assert_eq!(again.imported, 0);
    let second = stored(db, "post", "Gone").await;
    assert_ne!(second.id, first.id);
    let mapped = ledger::find(db, SourceKind::Post, SITE, 1).await.unwrap();
    assert_eq!(mapped, Some(second.id));
}

#[tokio::test]
async fn edit_last_is_the_new_id_of_the_user_its_author_id_names() {
    let (test, authors) = ready().await;
    let db = test.db();
    let wxr = Wxr {
        authors: vec![
            Author {
                author_id: 7,
                login: "ann".into(),
                email: unique_email("ann-wxr"),
                display_name: "Ann".into(),
                first_name: String::new(),
                last_name: String::new(),
            },
            Author {
                author_id: 9,
                login: "gone".into(),
                email: unique_email("gone-wxr"),
                display_name: "Gone".into(),
                first_name: String::new(),
                last_name: String::new(),
            },
        ],
        items: vec![
            Item {
                meta: vec![Meta {
                    key: "_edit_last".into(),
                    value: "7".into(),
                }],
                ..item(1, "Known")
            },
            Item {
                meta: vec![Meta {
                    key: "_edit_last".into(),
                    value: "9".into(),
                }],
                ..item(2, "Unknown")
            },
        ],
        ..Wxr::default()
    };

    let pass = import_posts(db, SITE, &wxr, &authors).await.unwrap();

    let known = stored(db, "post", "Known").await;
    assert_eq!(
        get_post_meta(db, known.id, "_edit_last").await.unwrap(),
        Some(json!(authors.by_login["ann"]))
    );
    let unknown = stored(db, "post", "Unknown").await;
    assert_eq!(
        get_post_meta(db, unknown.id, "_edit_last").await.unwrap(),
        None
    );
    assert!(
        pass.dropped_meta
            .iter()
            .any(|m| m.source_id == 2 && m.reason.contains("editing user")),
        "the dropped value is reported: {:?}",
        pass.dropped_meta
    );
}
