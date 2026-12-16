use std::io::Cursor;

use mission_control_import::wxr::{WxrError, parse_reader, parse_str};

const FIXTURE: &str = include_str!("fixtures/site.wxr");

fn fixture() -> mission_control_import::wxr::Wxr {
    parse_str(FIXTURE).expect("the fixture parses")
}

#[test]
fn fixture_counts() {
    let wxr = fixture();
    assert_eq!(wxr.authors.len(), 2);
    assert_eq!(wxr.categories.len(), 2);
    assert_eq!(wxr.tags.len(), 1);
    assert_eq!(wxr.terms.len(), 1);
    assert_eq!(wxr.items.len(), 8);
}

#[test]
fn channel_and_base_urls() {
    let wxr = fixture();
    assert_eq!(wxr.channel.title, "Example Site");
    assert_eq!(wxr.channel.description, "A tagline for tests");
    assert_eq!(wxr.channel.base_site_url, "https://example.test");
    assert_eq!(wxr.channel.base_blog_url, "https://example.test");
}

#[test]
fn author_fields_are_read() {
    let wxr = fixture();
    let alice = &wxr.authors[0];
    assert_eq!(alice.author_id, 1);
    assert_eq!(wxr.authors[1].author_id, 2);
    assert_eq!(alice.login, "alice");
    assert_eq!(alice.email, "alice@example.test");
    assert_eq!(alice.display_name, "Alice Example");
    assert_eq!(alice.first_name, "Alice");
    assert_eq!(alice.last_name, "Example");
}

#[test]
fn child_category_keeps_its_parent_slug_and_term_meta() {
    let wxr = fixture();
    let child = &wxr.categories[1];
    assert_eq!(child.term_id, 3);
    assert_eq!(child.nicename, "launches");
    assert_eq!(child.parent, "news");
    assert_eq!(child.name, "Launches");
    assert_eq!(child.description, "Launch reports");
    assert_eq!(child.meta.len(), 1);
    assert_eq!(child.meta[0].key, "color");
    assert_eq!(child.meta[0].value, r#"a:1:{s:4:"hue";s:4:"blue";}"#);
}

#[test]
fn custom_term_and_tag_are_read() {
    let wxr = fixture();
    assert_eq!(wxr.tags[0].slug, "rockets");
    assert_eq!(wxr.terms[0].taxonomy, "genre");
    assert_eq!(wxr.terms[0].slug, "essay");
    assert_eq!(wxr.terms[0].parent, "");
}

#[test]
fn post_fields_are_read_with_their_namespaces() {
    let wxr = fixture();
    let post = &wxr.items[0];
    assert_eq!(post.title, "Hello world");
    assert_eq!(post.post_id, 10);
    assert_eq!(post.creator, "alice");
    assert_eq!(post.content, "<p>Hello</p>");
    assert_eq!(post.excerpt, "");
    assert_eq!(post.post_date, "2003-05-01 09:00:00");
    assert_eq!(post.post_date_gmt, "2003-05-01 09:00:00");
    assert_eq!(post.post_modified_gmt, "2003-05-02 10:00:00");
    assert_eq!(post.comment_status, "open");
    assert_eq!(post.ping_status, "open");
    assert_eq!(post.post_name, "hello-world");
    assert_eq!(post.status, "publish");
    assert_eq!(post.post_type, "post");
    assert!(post.is_sticky);
}

#[test]
fn item_terms_keep_their_domain_and_nicename() {
    let wxr = fixture();
    let terms = &wxr.items[0].terms;
    assert_eq!(terms.len(), 3);
    assert_eq!(terms[0].domain, "category");
    assert_eq!(terms[0].nicename, "news");
    assert_eq!(terms[0].name, "News");
    assert_eq!(terms[1].domain, "post_tag");
    assert_eq!(terms[2].domain, "genre");
}

#[test]
fn post_meta_is_kept_as_raw_text_in_order() {
    let wxr = fixture();
    let meta = &wxr.items[0].meta;
    let keys: Vec<&str> = meta.iter().map(|m| m.key.as_str()).collect();
    assert_eq!(keys, ["_edit_last", "_thumbnail_id", "layout"]);
    assert_eq!(
        meta[2].value,
        r#"a:2:{s:4:"size";s:2:"xl";s:5:"tags";a:1:{i:0;s:3:"fun";}}"#
    );
}

#[test]
fn comments_are_counted_not_read() {
    let wxr = fixture();
    assert_eq!(wxr.items[0].comment_count, 1);
    assert_eq!(wxr.items[1].comment_count, 0);
}

#[test]
fn parent_ids_and_menu_order_are_numbers() {
    let wxr = fixture();
    assert_eq!(wxr.items[3].post_id, 13);
    assert_eq!(wxr.items[4].post_parent, 13);
    assert_eq!(wxr.items[3].menu_order, 1);
    assert_eq!(wxr.items[0].post_parent, 0);
}

#[test]
fn attachment_url_and_file_meta_are_read() {
    let wxr = fixture();
    let image = &wxr.items[5];
    assert_eq!(image.post_type, "attachment");
    assert_eq!(image.status, "inherit");
    assert_eq!(image.excerpt, "A caption");
    assert_eq!(
        image.attachment_url,
        "https://example.test/wp-content/uploads/2003/05/image.jpg"
    );
    assert_eq!(image.meta[0].value, "2003/05/image.jpg");
}

#[test]
fn unknown_elements_and_types_are_kept_or_ignored_without_error() {
    let wxr = fixture();
    assert_eq!(wxr.items[7].post_type, "event");
    assert!(!wxr.items[7].is_sticky);
}

#[test]
fn malformed_xml_names_its_line() {
    let text = "<?xml version=\"1.0\"?>\n<rss version=\"2.0\"\n xmlns:wp=\"http://wordpress.org/export/1.2/\">\n<channel>\n<title>Broken</title>\n<item>\n<title>Oops</b></item>\n</channel>\n</rss>\n";
    match parse_str(text) {
        Err(WxrError::Xml { line, .. }) => assert_eq!(line, 7),
        other => panic!("expected an XML error on line 7, got {other:?}"),
    }
}

#[test]
fn truncated_file_is_an_error() {
    let cut = &FIXTURE[..FIXTURE.len() / 2];
    assert!(matches!(parse_str(cut), Err(WxrError::Xml { .. })));
}

#[test]
fn a_file_that_is_not_wxr_is_refused() {
    let text = "<rss version=\"2.0\"><channel><title>Plain feed</title></channel></rss>";
    assert!(matches!(parse_str(text), Err(WxrError::NotWxr { .. })));
    assert!(matches!(
        parse_str("<html></html>"),
        Err(WxrError::NotWxr { .. })
    ));
}

#[test]
fn other_wxr_versions_are_refused() {
    let text = FIXTURE.replace(
        "http://wordpress.org/export/1.2/\"",
        "http://wordpress.org/export/1.1/\"",
    );
    assert!(matches!(
        parse_str(&text),
        Err(WxrError::UnsupportedVersion { .. })
    ));
}

#[test]
fn a_bad_number_names_its_line() {
    let text = FIXTURE.replace(
        "<wp:post_id>13</wp:post_id>",
        "<wp:post_id>thirteen</wp:post_id>",
    );
    let line = FIXTURE[..FIXTURE.find("<wp:post_id>13").unwrap()]
        .matches('\n')
        .count()
        + 1;
    match parse_str(&text) {
        Err(WxrError::InvalidValue { line: got, .. }) => assert_eq!(got as usize, line),
        other => panic!("expected an invalid value error, got {other:?}"),
    }
}

#[test]
fn reader_and_string_give_the_same_model() {
    let from_reader = parse_reader(Cursor::new(FIXTURE.as_bytes())).expect("parses");
    assert_eq!(from_reader, fixture());
}
