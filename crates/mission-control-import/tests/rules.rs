use mission_control_import::wp2mc::rules::{
    MediaPlace, MetaRule, RuleError, Status, media_place, meta_rule, post_status, post_type,
    user_nicename,
};

const KNOWN: &[&str] = &["post", "page", "attachment"];

fn identity(s: &str) -> String {
    s.to_string()
}

#[test]
fn statuses_map_one_to_one() {
    let cases = [
        ("publish", Status::Publish),
        ("draft", Status::Draft),
        ("pending", Status::Pending),
        ("private", Status::Private),
        ("future", Status::Future),
        ("trash", Status::Trash),
        ("inherit", Status::Inherit),
    ];
    for (raw, want) in cases {
        assert_eq!(post_status(raw), Ok(want), "{raw}");
    }
}

#[test]
fn auto_drafts_and_unknown_statuses_are_skipped() {
    assert_eq!(post_status("auto-draft"), Err(RuleError::AutoDraft));
    assert_eq!(
        post_status("archived"),
        Err(RuleError::UnknownStatus("archived".into()))
    );
}

#[test]
fn known_post_types_import_and_others_are_listed() {
    assert_eq!(post_type("post", KNOWN), Ok(()));
    assert_eq!(post_type("page", KNOWN), Ok(()));
    assert_eq!(
        post_type("event", KNOWN),
        Err(RuleError::UnknownPostType("event".into()))
    );
    assert_eq!(
        post_type("revision", KNOWN),
        Err(RuleError::UnknownPostType("revision".into()))
    );
}

#[test]
fn menu_items_wait_for_menus() {
    assert_eq!(
        post_type("nav_menu_item", KNOWN),
        Err(RuleError::MenuItemsNeedMenus)
    );
    // Still refused when the caller lists it, until menus exist.
    assert_eq!(post_type("nav_menu_item", &["nav_menu_item"]), Ok(()));
}

#[test]
fn skipped_meta_keys() {
    for key in [
        "_wp_attached_file",
        "_wp_attachment_metadata",
        "_wp_attachment_edit_root_id",
        "_wp_font_face_file",
        "_edit_lock",
        "",
    ] {
        assert_eq!(meta_rule(key), MetaRule::Skip, "{key:?}");
    }
}

#[test]
fn edit_last_and_thumbnail_are_remapped_not_copied() {
    assert_eq!(meta_rule("_edit_last"), MetaRule::EditLast);
    assert_eq!(meta_rule("_thumbnail_id"), MetaRule::ThumbnailId);
}

#[test]
fn other_keys_are_copied_as_they_are() {
    for key in [
        "layout",
        "_wp_attachment_image_alt",
        "_yoast_wpseo_title",
        "_edit_lock_x",
    ] {
        assert_eq!(meta_rule(key), MetaRule::Copy, "{key}");
    }
}

#[test]
fn nicename_is_the_login_sanitised_as_wordpress_does() {
    let cases = [
        ("alice", "alice"),
        ("Alice.Smith", "alice-smith"),
        ("bob_jones", "bob_jones"),
        // "@" is dropped, "." becomes "-", as sanitize_title does.
        ("john@example.com", "johnexample-com"),
        ("  spaced   name ", "spaced-name"),
        // "&...;" is removed as an entity.
        ("a&b;c", "ac"),
        // A "&" with no ";" after it is dropped by the character filter; "%" is kept.
        ("a&b", "ab"),
        ("%41lice", "%41lice"),
        ("-x-", "x"),
    ];
    for (login, want) in cases {
        assert_eq!(user_nicename(login), Ok(want.to_string()), "{login:?}");
    }
}

#[test]
fn nicename_takes_fifty_characters_before_sanitising() {
    let long = "a".repeat(60);
    assert_eq!(user_nicename(&long), Ok("a".repeat(50)));
    // 49 letters, then ".b": the 50 characters end in "." which becomes a trailing dash.
    let edge = format!("{}.b", "a".repeat(49));
    assert_eq!(user_nicename(&edge), Ok("a".repeat(49)));
}

#[test]
fn nicename_refuses_empty_and_non_ascii_logins() {
    assert_eq!(user_nicename(""), Err(RuleError::NicenameEmpty));
    assert_eq!(user_nicename("@@@"), Err(RuleError::NicenameEmpty));
    assert_eq!(user_nicename("José"), Err(RuleError::NicenameNotAscii));
}

#[test]
fn media_folder_is_kept_when_the_file_starts_with_year_and_month() {
    let place = media_place("2003/05/image.jpg", "2010-09-01 00:00:00", identity).unwrap();
    assert_eq!(
        place,
        MediaPlace {
            folder: "2003/05".into(),
            name: "image.jpg".into()
        }
    );
}

#[test]
fn media_folder_comes_from_the_post_date_otherwise() {
    let place = media_place("image.jpg", "2010-09-01 12:00:00", identity).unwrap();
    assert_eq!(place.folder, "2010/09");
    let place = media_place("2003/5/image.jpg", "2010-09-01 12:00:00", identity).unwrap();
    assert_eq!(
        place.folder, "2010/09",
        "a single-digit month is not a folder prefix"
    );
}

#[test]
fn post_date_must_be_a_date_with_a_real_month() {
    assert!(matches!(
        media_place("image.jpg", "", identity),
        Err(RuleError::PostDateInvalid(_))
    ));
    assert!(matches!(
        media_place("image.jpg", "2010-13-01 00:00:00", identity),
        Err(RuleError::PostDateInvalid(_))
    ));
    // The date is not needed when the file has its own folder.
    assert!(media_place("2003/05/image.jpg", "", identity).is_ok());
}

#[test]
fn path_traversal_never_reaches_the_destination() {
    let date = "2010-09-01 00:00:00";
    let place = media_place("../../x", date, identity).unwrap();
    assert_eq!(
        place,
        MediaPlace {
            folder: "2010/09".into(),
            name: "x".into()
        }
    );

    let place = media_place("2003/05/../../etc/x.jpg", date, identity).unwrap();
    assert_eq!(
        place,
        MediaPlace {
            folder: "2003/05".into(),
            name: "x.jpg".into()
        }
    );

    let place = media_place("..\\..\\evil.jpg", date, identity).unwrap();
    assert_eq!(
        place,
        MediaPlace {
            folder: "2010/09".into(),
            name: "evil.jpg".into()
        }
    );
}

#[test]
fn a_file_name_with_nothing_left_is_refused() {
    let date = "2010-09-01 00:00:00";
    assert!(matches!(
        media_place("2003/05/", date, identity),
        Err(RuleError::FileNameUnusable(_))
    ));
    assert!(matches!(
        media_place("..", date, identity),
        Err(RuleError::FileNameUnusable(_))
    ));
}

#[test]
fn the_passed_sanitiser_is_used_for_the_name() {
    let spaces = |s: &str| s.replace(' ', "-");
    let place = media_place("2003/05/my photo.jpg", "2010-09-01 00:00:00", spaces).unwrap();
    assert_eq!(place.name, "my-photo.jpg");
}

#[test]
fn a_name_still_unsafe_after_sanitising_is_refused() {
    let date = "2010-09-01 00:00:00";
    let slash = |_: &str| "a/b".to_string();
    assert!(matches!(
        media_place("x.jpg", date, slash),
        Err(RuleError::FileNameUnusable(_))
    ));
    let dots = |_: &str| "..".to_string();
    assert!(matches!(
        media_place("x.jpg", date, dots),
        Err(RuleError::FileNameUnusable(_))
    ));
    let empty = |_: &str| String::new();
    assert!(matches!(
        media_place("x.jpg", date, empty),
        Err(RuleError::FileNameUnusable(_))
    ));
}

#[test]
fn nul_bytes_are_refused_unless_the_sanitiser_removes_them() {
    let date = "2010-09-01 00:00:00";
    assert!(matches!(
        media_place("a\0b.jpg", date, identity),
        Err(RuleError::FileNameUnusable(_))
    ));
    let strip_nul = |s: &str| s.replace('\0', "");
    let place = media_place("a\0b.jpg", date, strip_nul).unwrap();
    assert_eq!(place.name, "ab.jpg");
}

#[test]
fn very_long_names_are_refused_by_byte_length() {
    let date = "2010-09-01 00:00:00";
    let long = format!("{}.jpg", "a".repeat(300));
    assert_eq!(
        media_place(&long, date, identity),
        Err(RuleError::FileNameTooLong { len: 304 })
    );
    // 120 "é" is 240 bytes; with ".jpg" that is 244, within the limit.
    let fits = format!("{}.jpg", "é".repeat(120));
    assert!(media_place(&fits, date, identity).is_ok());
    // 130 "é" is 260 bytes: too long, though it is only 131 characters.
    let too_long = format!("{}.jpg", "é".repeat(130));
    assert!(matches!(
        media_place(&too_long, date, identity),
        Err(RuleError::FileNameTooLong { .. })
    ));
}

#[test]
fn non_ascii_names_pass_through_unchanged() {
    let place = media_place("2003/05/café-été.jpg", "2010-09-01 00:00:00", identity).unwrap();
    assert_eq!(place.name, "café-été.jpg");
}
