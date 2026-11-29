//! MC-T42: the primary button of a theme card (Live Preview) is white on the WordPress blue in
//! the WordPress admin theme. The layout's link colour rule once matched it too (more specific
//! than `.button-primary`), so its label was blue on blue.

mod admin_support;

use admin_support::{choose_theme, get, run, sign_in, user};
use rocket::http::Status;

/// The declarations of the first rule in `html` whose selector list is exactly `selector`.
fn declarations<'a>(html: &'a str, selector: &str) -> &'a str {
    let at = html
        .find(&format!("{selector} {{"))
        .unwrap_or_else(|| panic!("no rule for {selector}"));
    let rest = &html[at + selector.len() + 2..];
    &rest[..rest.find('}').unwrap()]
}

#[test]
fn the_card_buttons_are_readable_in_the_wordpress_theme() {
    run("theme_card_buttons", |client, db| async move {
        let (_, email) = user(&db, "ada", "administrator").await;
        sign_in(&client, &email).await;
        choose_theme(&client, "wordpress").await;
        let (status, html) = get(&client, "/mc-admin/themes").await;
        assert_eq!(status, Status::Ok, "{html}");

        // The card's primary button is a link with the class the rules target.
        assert!(
            html.contains("class=\"button button-primary load-customize\""),
            "{html}"
        );
        // Activate stays the outlined button.
        assert!(html.contains("class=\"button activate\""), "{html}");

        // The primary button: white label on #2271b1, hover #135e96.
        let primary = declarations(&html, "body.wp-admin .button-primary");
        assert!(primary.contains("color: #fff"), "{primary}");
        assert!(primary.contains("background: #2271b1"), "{primary}");
        let hover = declarations(&html, "body.wp-admin .button-primary:hover");
        assert!(hover.contains("color: #fff"), "{hover}");
        assert!(hover.contains("background: #135e96"), "{hover}");

        // The link colour rule leaves it alone (it would win on specificity).
        assert!(
            html.contains("body.wp-admin a:not(.ig-btn):not(.button-primary) {"),
            "{html}"
        );
        assert!(
            html.contains("body.wp-admin a:not(.ig-btn):not(.button-primary):hover"),
            "{html}"
        );
        assert!(!html.contains("body.wp-admin a:not(.ig-btn) {"), "{html}");
    });
}
