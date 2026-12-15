//! `wpautop` and `shortcode_unautop`, ported from WordPress's `wp-includes/formatting.php`,
//! checked with the cases of WordPress's own `wpautop` tests.

use mission_control_core::content::{shortcode_unautop, wpautop};

#[test]
fn blank_lines_make_paragraphs() {
    assert_eq!(wpautop("One\n\nTwo"), "<p>One</p>\n<p>Two</p>\n");
    assert_eq!(wpautop("One\n\n\n\nTwo"), "<p>One</p>\n<p>Two</p>\n");
}

#[test]
fn a_single_newline_becomes_a_line_break_inside_a_paragraph() {
    assert_eq!(wpautop("One\nTwo"), "<p>One<br />\nTwo</p>\n");
}

#[test]
fn a_block_tag_is_not_wrapped_in_a_paragraph() {
    assert_eq!(
        wpautop("<div>Block</div>\n\nText"),
        "<div>Block</div>\n<p>Text</p>\n"
    );
}

#[test]
fn a_pre_block_keeps_its_blank_lines() {
    assert_eq!(
        wpautop("<pre>a\n\nb</pre>\n\nc"),
        "<pre>a\n\nb</pre>\n<p>c</p>\n"
    );
}

#[test]
fn a_script_block_keeps_its_line_breaks_as_they_are() {
    // The newlines in <script> and <style> get no <br />, as WordPress's
    // _autop_newline_preservation_helper keeps them. <script> is not a block tag, so it is
    // wrapped in a paragraph, as WordPress wraps it.
    assert_eq!(
        wpautop("<script>a\nb</script>"),
        "<p><script>a\nb</script></p>\n"
    );
}

#[test]
fn empty_text_stays_empty() {
    assert_eq!(wpautop(""), "");
    assert_eq!(wpautop("   \n\n  "), "");
}

#[test]
fn a_shortcode_alone_in_a_paragraph_is_taken_out_of_it() {
    let tags = vec!["gallery".to_string()];
    assert_eq!(
        shortcode_unautop("<p>[gallery]</p>\n", &tags),
        "[gallery]\n"
    );
    assert_eq!(
        shortcode_unautop("<p>[gallery]x</p>\n", &tags),
        "<p>[gallery]x</p>\n"
    );
}

#[test]
fn shortcode_unautop_without_tags_changes_nothing() {
    assert_eq!(
        shortcode_unautop("<p>[gallery]</p>", &[]),
        "<p>[gallery]</p>"
    );
}
