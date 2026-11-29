//! Tests for the `mc_*` actions and filters, the admin collectors and the theme contract.

use std::path::Path;
use std::sync::{Arc, Mutex};

use mission_control_core::hooks::admin::{
    BoxContext, FieldKind, MetaField, collect_admin_menu, collect_meta_boxes,
};
use mission_control_core::hooks::names::{MC_ADD_META_BOXES, MC_ADMIN_MENU};
use mission_control_core::hooks::{Hooks, Owner};
use mission_control_core::theme::{check_contract, load_theme};

type Log = Arc<Mutex<Vec<String>>>;

fn log() -> Log {
    Arc::default()
}

#[tokio::test]
async fn an_action_runs_its_callbacks_in_priority_order() {
    let hooks = Hooks::new();
    let seen = log();
    for (name, priority) in [("late", 20), ("early", 1), ("mid", 10), ("mid2", 10)] {
        let seen = Arc::clone(&seen);
        hooks.mc_add_action(
            "mc_test",
            move |_: Arc<u8>| {
                let seen = Arc::clone(&seen);
                async move { seen.lock().unwrap().push(name.to_owned()) }
            },
            priority,
        );
    }
    hooks.mc_do_action("mc_test", 0u8).await;
    assert_eq!(*seen.lock().unwrap(), ["early", "mid", "mid2", "late"]);
    assert_eq!(hooks.mc_did_action("mc_test"), 1);
}

#[tokio::test]
async fn a_filter_passes_the_value_through_each_callback_in_order() {
    let hooks = Hooks::new();
    // Registered out of order: priority 5 then 10 (append "b"), then 20 (append "c").
    for (suffix, priority) in [("c", 20), ("a", 5), ("b", 10)] {
        hooks.mc_add_filter(
            "mc_test",
            move |value: String, _: Arc<()>| async move { format!("{value}{suffix}") },
            priority,
        );
    }
    assert_eq!(
        hooks.mc_apply_filter("mc_test", String::new(), ()).await,
        "abc"
    );
    // Nobody hooked: the value is unchanged.
    assert_eq!(hooks.mc_apply_filter("mc_other", 7u32, ()).await, 7);
}

#[tokio::test]
async fn a_filter_gets_its_args_and_may_await() {
    let hooks = Hooks::new();
    hooks.mc_add_filter(
        "mc_test",
        |value: u32, args: Arc<u32>| async move {
            tokio::task::yield_now().await;
            value + *args
        },
        10,
    );
    assert_eq!(hooks.mc_apply_filter("mc_test", 1u32, 41u32).await, 42);
}

#[tokio::test]
async fn a_callback_can_be_removed_by_its_id_or_its_owner() {
    let hooks = Hooks::new();
    let id = hooks.mc_add_filter("mc_test", |v: u32, _: Arc<()>| async move { v + 1 }, 10);
    hooks.mc_add_filter_as(
        Owner::Plugin("seo".into()),
        "mc_test",
        |v: u32, _: Arc<()>| async move { v + 10 },
        10,
    );
    assert!(hooks.mc_has_filter("mc_test"));
    assert_eq!(hooks.mc_apply_filter("mc_test", 0u32, ()).await, 11);
    assert!(hooks.mc_remove_filter("mc_test", id));
    assert!(!hooks.mc_remove_filter("mc_test", id));
    assert_eq!(hooks.mc_apply_filter("mc_test", 0u32, ()).await, 10);
    hooks.remove_plugin("seo");
    assert!(!hooks.mc_has_filter("mc_test"));
}

#[tokio::test]
async fn a_callback_with_other_types_is_skipped() {
    let hooks = Hooks::new();
    hooks.mc_add_filter(
        "mc_test",
        |v: String, _: Arc<()>| async move { v + "!" },
        10,
    );
    // Fired with a number: the string callback does not run, and nothing panics.
    assert_eq!(hooks.mc_apply_filter("mc_test", 5u32, ()).await, 5);
}

#[tokio::test]
async fn the_admin_collectors_gather_what_callbacks_add() {
    let hooks = Hooks::new();
    hooks.mc_add_action(
        MC_ADMIN_MENU,
        |menu: Arc<mission_control_core::hooks::admin::AdminMenu>| async move {
            menu.add_menu_page("SEO", "SEO", "manage_options", "seo");
            menu.add_submenu_page("seo", "Titles", "Titles", "manage_options", "seo-titles");
        },
        10,
    );
    let pages = collect_admin_menu(&hooks).await;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[1].parent.as_deref(), Some("seo"));

    hooks.mc_add_action(
        MC_ADD_META_BOXES,
        |boxes: Arc<mission_control_core::hooks::admin::MetaBoxes>| async move {
            if boxes.post_type == "post" {
                boxes.add_meta_box(
                    "seo",
                    "SEO",
                    vec![MetaField {
                        key: "_seo_title".into(),
                        label: "Title".into(),
                        kind: FieldKind::Text,
                        help: String::new(),
                    }],
                    BoxContext::Normal,
                    10,
                );
            }
        },
        10,
    );
    assert_eq!(collect_meta_boxes(&hooks, "post", Some(1)).await.len(), 1);
    assert!(collect_meta_boxes(&hooks, "book", None).await.is_empty());
}

fn write(dir: &Path, relative: &str, text: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn theme_in(dir: &Path, layout: &str) -> mission_control_core::theme::Theme {
    write(dir, "theme.toml", "name = \"T\"\n");
    write(dir, "index.propel", "@extends('layouts.app')\n");
    write(dir, "layouts/app.propel", layout);
    load_theme(dir).expect("the theme loads")
}

#[test]
fn a_theme_that_prints_head_and_footer_passes_the_check() {
    let dir = tempfile_dir("pass");
    let theme = theme_in(
        &dir,
        "<head>{!! $head !!}</head><body>@include('partials.end')</body>",
    );
    // The footer is printed by an included partial.
    write(&dir, "partials/end.propel", "{!! $footer !!}");
    assert_eq!(check_contract(&theme), []);
}

#[test]
fn a_layout_without_head_or_footer_is_reported() {
    let dir = tempfile_dir("fail");
    let theme = theme_in(&dir, "<head></head><body></body>");
    let missing: Vec<_> = check_contract(&theme).iter().map(|v| v.missing).collect();
    assert_eq!(missing, ["head", "footer"]);
}

#[test]
fn an_escaped_head_does_not_count() {
    let dir = tempfile_dir("escaped");
    let theme = theme_in(&dir, "<head>{{ $head }}</head><body>{!! $footer !!}</body>");
    let violations = check_contract(&theme);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].missing, "head");
    assert!(violations[0].to_string().contains("mc_head"));
}

#[test]
fn the_shipped_themes_follow_the_contract() {
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
    for slug in ["twentytwentysix", "default"] {
        let theme = load_theme(&themes.join(slug)).expect("the theme loads");
        assert_eq!(check_contract(&theme), [], "{slug}");
    }
}

/// A fresh theme folder named `theme`, inside a folder of its own under the system temp dir.
fn tempfile_dir(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("mc-contract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("theme");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
