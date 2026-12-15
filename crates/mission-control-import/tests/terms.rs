//! Terms (plan section 6, pass 2): categories, tags and custom terms, parents first, with their
//! meta, and a second run that adds nothing.

use mission_control_core::content::{NewTerm, Taxonomy, Term, get_term_meta};
use mission_control_core::migrations::migrator;
use mission_control_import::ledger::{self, SourceKind};
use mission_control_import::wp2mc::terms::import_terms;
use mission_control_import::wxr::{Category, Meta, Tag, Term as WxrTerm, Wxr};
use mission_control_testing::{create_users_table, database};
use orbit_orm::raw;
use serde_json::json;

const SITE: &str = "https://blog.example.com";

/// A database with the core migrations applied, so the term tables and `wp2mc_import_map` exist.
async fn ready() -> mission_control_testing::TestDatabase {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator()
        .expect("the core migrations are valid")
        .run(test.db())
        .await
        .expect("the core migrations run");
    test
}

fn category(term_id: i64, nicename: &str, parent: &str, name: &str) -> Category {
    Category {
        term_id,
        nicename: nicename.into(),
        parent: parent.into(),
        name: name.into(),
        ..Category::default()
    }
}

fn file(categories: Vec<Category>, tags: Vec<Tag>, terms: Vec<WxrTerm>) -> Wxr {
    Wxr {
        categories,
        tags,
        terms,
        ..Wxr::default()
    }
}

async fn count(db: &orbit_orm::Database, sql: &str) -> i64 {
    let row: Option<(i64,)> = raw::fetch_optional(db, sql, &[]).await.unwrap();
    row.expect("a count row").0
}

#[tokio::test]
async fn a_child_category_keeps_its_parent_even_when_it_is_listed_first() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![
            category(12, "travel-tips-asia", "travel-tips", "Asia"),
            category(11, "travel-tips", "travel", "Travel tips"),
            category(10, "travel", "", "Travel"),
        ],
        vec![],
        vec![],
    );

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 3);
    assert!(pass.parent_missing.is_empty());
    let travel = Term::find_by_slug(db, &Taxonomy::CATEGORY, "travel")
        .await
        .unwrap()
        .expect("travel");
    let tips = Term::find_by_slug(db, &Taxonomy::CATEGORY, "travel-tips")
        .await
        .unwrap()
        .expect("travel tips");
    let asia = Term::find_by_slug(db, &Taxonomy::CATEGORY, "travel-tips-asia")
        .await
        .unwrap()
        .expect("asia");
    assert_eq!(travel.parent_id, None);
    assert_eq!(tips.parent_id, Some(travel.term_id));
    assert_eq!(asia.parent_id, Some(tips.term_id));
}

#[tokio::test]
async fn a_second_run_of_the_same_file_adds_no_terms_and_no_meta() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![
            category(11, "news-local", "news", "Local"),
            category(10, "news", "", "News"),
        ],
        vec![Tag {
            term_id: 30,
            slug: "rust".into(),
            name: "Rust".into(),
            description: String::new(),
            meta: vec![Meta {
                key: "color".into(),
                value: "s:3:\"red\";".into(),
            }],
        }],
        vec![],
    );
    import_terms(db, SITE, &wxr).await.unwrap();
    let terms_before = count(db, "SELECT COUNT(*) FROM terms").await;
    let meta_before = count(db, "SELECT COUNT(*) FROM term_meta").await;

    let second = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(second.imported, 0);
    assert_eq!(second.already_imported, 3);
    assert_eq!(second.mapped_existing, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM terms").await, terms_before);
    assert_eq!(
        count(db, "SELECT COUNT(*) FROM term_meta").await,
        meta_before
    );
}

#[tokio::test]
async fn a_category_already_present_by_slug_is_mapped_and_not_duplicated() {
    let test = ready().await;
    let db = test.db();
    let existing = Term::create(db, &Taxonomy::CATEGORY, NewTerm::new("News"))
        .await
        .unwrap();
    let wxr = file(vec![category(20, "news", "", "News")], vec![], vec![]);

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.mapped_existing, 1);
    assert_eq!(Term::all(db, &Taxonomy::CATEGORY).await.unwrap().len(), 1);
    assert_eq!(
        ledger::find(db, SourceKind::Term, SITE, 20).await.unwrap(),
        Some(existing.term_id)
    );
}

#[tokio::test]
async fn a_term_whose_local_row_was_deleted_is_imported_again_and_counted() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(vec![category(10, "news", "", "News")], vec![], vec![]);
    import_terms(db, SITE, &wxr).await.unwrap();
    let first = Term::find_by_slug(db, &Taxonomy::CATEGORY, "news")
        .await
        .unwrap()
        .expect("news");
    first.delete(db).await.unwrap();

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.reimported, 1);
    assert_eq!(pass.imported, 0);
    let again = Term::find_by_slug(db, &Taxonomy::CATEGORY, "news")
        .await
        .unwrap()
        .expect("news again");
    assert_eq!(
        ledger::find(db, SourceKind::Term, SITE, 10).await.unwrap(),
        Some(again.term_id)
    );
}

#[tokio::test]
async fn tags_and_custom_terms_keep_their_description_parent_and_meta() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![],
        vec![Tag {
            term_id: 30,
            slug: "rust".into(),
            name: "Rust".into(),
            description: "The language".into(),
            meta: vec![Meta {
                key: "color".into(),
                value: "s:3:\"red\";".into(),
            }],
        }],
        vec![
            WxrTerm {
                term_id: 41,
                taxonomy: "genre".into(),
                slug: "bebop".into(),
                parent: "jazz".into(),
                name: "Bebop".into(),
                ..WxrTerm::default()
            },
            WxrTerm {
                term_id: 40,
                taxonomy: "genre".into(),
                slug: "jazz".into(),
                name: "Jazz".into(),
                meta: vec![Meta {
                    key: "rank".into(),
                    value: "i:2;".into(),
                }],
                ..WxrTerm::default()
            },
        ],
    );

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 3);
    let rust = Term::find_by_slug(db, &Taxonomy::POST_TAG, "rust")
        .await
        .unwrap()
        .expect("rust");
    assert_eq!(rust.description, "The language");
    assert_eq!(
        get_term_meta(db, rust.term_id, "color").await.unwrap(),
        Some(json!("red"))
    );
    let genre = Taxonomy::new("genre", true, vec!["post".to_owned()]);
    let jazz = Term::find_by_slug(db, &genre, "jazz")
        .await
        .unwrap()
        .expect("jazz");
    let bebop = Term::find_by_slug(db, &genre, "bebop")
        .await
        .unwrap()
        .expect("bebop");
    assert_eq!(bebop.parent_id, Some(jazz.term_id));
    assert_eq!(
        get_term_meta(db, jazz.term_id, "rank").await.unwrap(),
        Some(json!(2))
    );
}

#[tokio::test]
async fn a_menu_term_is_skipped_and_reported_until_menus_exist() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![],
        vec![],
        vec![WxrTerm {
            term_id: 50,
            taxonomy: "nav_menu".into(),
            slug: "main".into(),
            name: "Main".into(),
            ..WxrTerm::default()
        }],
    );

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 0);
    assert_eq!(pass.skipped.len(), 1);
    assert_eq!(pass.skipped[0].source_id, 50);
    assert!(
        pass.skipped[0].reason.contains("menu"),
        "{:?}",
        pass.skipped[0]
    );
}

#[tokio::test]
async fn a_parent_missing_from_the_file_leaves_the_term_top_level_and_is_reported() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![category(60, "orphan", "ghost", "Orphan")],
        vec![],
        vec![],
    );

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 1);
    assert_eq!(pass.parent_missing.len(), 1);
    assert_eq!(pass.parent_missing[0].source_id, 60);
    let orphan = Term::find_by_slug(db, &Taxonomy::CATEGORY, "orphan")
        .await
        .unwrap()
        .expect("orphan");
    assert_eq!(orphan.parent_id, None);
}

#[tokio::test]
async fn a_parent_cycle_in_the_file_ends_and_both_terms_are_imported() {
    let test = ready().await;
    let db = test.db();
    let wxr = file(
        vec![category(70, "a", "b", "A"), category(71, "b", "a", "B")],
        vec![],
        vec![],
    );

    let pass = import_terms(db, SITE, &wxr).await.unwrap();

    assert_eq!(pass.imported, 2);
    assert_eq!(pass.parent_missing.len(), 1);
}
