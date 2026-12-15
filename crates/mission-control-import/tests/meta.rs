//! Term meta (plan sections 3 and 3.1): WordPress's serialised values become JSON, and each
//! row is written. Keys repeat as WordPress's `add_term_meta` allows.

use mission_control_core::content::{NewTerm, Taxonomy, Term, get_term_meta};
use mission_control_core::migrations::migrator;
use mission_control_import::wp2mc::meta::{add_term_meta, decode_meta};
use mission_control_import::wxr::Meta;
use mission_control_testing::{create_users_table, database};
use orbit_orm::raw;
use serde_json::json;

fn row(key: &str, value: &str) -> Meta {
    Meta {
        key: key.into(),
        value: value.into(),
    }
}

#[test]
fn serialised_scalars_and_arrays_become_json() {
    let (decoded, dropped) = decode_meta(&[
        row("label", "s:5:\"hello\";"),
        row("count", "i:-4;"),
        row("flag", "b:1;"),
        row("nothing", "N;"),
        row("list", "a:2:{s:1:\"a\";i:1;s:1:\"b\";b:1;}"),
    ]);

    assert!(dropped.is_empty(), "{dropped:?}");
    let values: Vec<_> = decoded
        .iter()
        .map(|d| (d.key.as_str(), d.value.clone()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("label", json!("hello")),
            ("count", json!(-4)),
            ("flag", json!(true)),
            ("nothing", json!(null)),
            ("list", json!({"a": 1, "b": true})),
        ]
    );
}

#[test]
fn plain_text_and_malformed_serialised_text_are_kept_as_text_as_wordpress_does() {
    let (decoded, dropped) = decode_meta(&[row("plain", "hello world"), row("broken", "a:2:{")]);

    assert!(dropped.is_empty(), "{dropped:?}");
    assert_eq!(decoded[0].value, json!("hello world"));
    assert_eq!(decoded[1].value, json!("a:2:{"));
}

#[test]
fn objects_are_dropped_with_a_reason_and_the_rest_is_kept() {
    let (decoded, dropped) = decode_meta(&[
        row("object", "O:8:\"stdClass\":0:{}"),
        row("kept", "s:2:\"ok\";"),
    ]);

    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].key, "kept");
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].key, "object");
    assert!(!dropped[0].reason.is_empty());
}

#[test]
fn a_row_with_no_key_is_ignored_silently_as_wordpress_does() {
    let (decoded, dropped) = decode_meta(&[row("", "s:1:\"x\";")]);

    assert!(decoded.is_empty());
    assert!(dropped.is_empty());
}

#[test]
fn a_key_longer_than_the_column_is_dropped() {
    let long = "k".repeat(256);
    let (decoded, dropped) = decode_meta(&[row(&long, "s:1:\"x\";")]);

    assert!(decoded.is_empty());
    assert_eq!(dropped.len(), 1);
}

#[tokio::test]
async fn a_repeated_key_is_written_once_per_row_and_the_first_is_read_back() {
    let test = database().await;
    create_users_table(test.db()).await;
    migrator().unwrap().run(test.db()).await.unwrap();
    let db = test.db();
    let term = Term::create(db, &Taxonomy::CATEGORY, NewTerm::new("Notes"))
        .await
        .unwrap();
    let (decoded, _) = decode_meta(&[row("tag", "s:1:\"a\";"), row("tag", "s:1:\"b\";")]);

    for item in &decoded {
        add_term_meta(db, term.term_id, &item.key, &item.json)
            .await
            .unwrap();
    }

    let rows: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT COUNT(*) FROM term_meta WHERE term_id = ? AND meta_key = ?",
        &[
            orbit_orm::Value::Int(term.term_id),
            orbit_orm::Value::from("tag"),
        ],
    )
    .await
    .unwrap();
    assert_eq!(rows.map(|r| r.0), Some(2));
    assert_eq!(
        get_term_meta(db, term.term_id, "tag").await.unwrap(),
        Some(json!("a"))
    );
}
