//! Each settings screen's refused value shows its own message on its field, and the form's
//! inputs carry the HTML constraints of their fields (A3, plan Workstream A).
//!
//! A refusal is a 422 with the typed values and one message under each invalid field, never
//! Ignite's "Something went wrong" page. The checks run before Ignite's field checks
//! (`RuntimeData::validate_form`), and the save refuses nothing that is not checked.
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use admin_support::{get, post, run, sign_in, token, user};
use mission_control_core::content::get_option;
use serde_json::{Value, json};

const HOME: &str = "http://localhost";

/// A settings screen's valid form, the values the screen's own form sends.
fn valid(screen: &str) -> Vec<(&'static str, String)> {
    let s = |k: &'static str, v: &str| (k, v.to_owned());
    match screen {
        "options-general" => vec![
            s("blogname", "Site"),
            s("blogdescription", "Tagline"),
            s("siteurl", HOME),
            s("home", HOME),
            s("admin_email", "admin@example.com"),
            s("timezone_string", "UTC-3"),
            s("date_format", "Y-m-d"),
            s("time_format", "H:i"),
            s("start_of_week", "0"),
        ],
        "options-reading" => vec![
            s("show_on_front", "posts"),
            s("posts_per_page", "10"),
            s("posts_per_rss", "10"),
            s("rss_use_excerpt", "0"),
        ],
        "options-writing" => vec![s("default_category", "1")],
        "options-media" => vec![
            s("thumbnail_size_w", "150"),
            s("thumbnail_size_h", "150"),
            s("medium_size_w", "300"),
            s("medium_size_h", "300"),
            s("large_size_w", "1024"),
            s("large_size_h", "1024"),
        ],
        "options-discussion" => vec![
            s("avatar_default", "mystery"),
            s("avatar_rating", "G"),
            s("close_comments_days_old", "14"),
            s("comment_max_links", "2"),
            s("comments_per_page", "50"),
            s("default_comments_page", "newest"),
            s("comment_order", "asc"),
            s("thread_comments_depth", "5"),
            s("moderation_keys", ""),
            s("disallowed_keys", ""),
        ],
        _ => vec![s("permalink_selection", "plain")],
    }
}

/// `valid(screen)` with `changes` applied.
fn with(screen: &str, changes: &[(&str, String)]) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = valid(screen)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    for (name, value) in changes {
        fields.retain(|(k, _)| k != name);
        fields.push(((*name).to_owned(), value.clone()));
    }
    fields
}

/// The block of the form that holds `field`: its label, input and message, from its
/// `data-ignite-field` container to the next field's.
fn under(html: &str, field: &str) -> String {
    let marker = format!("data-ignite-field=\"{field}\"");
    let Some(start) = html.find(&marker) else {
        panic!("the form has no {field} field: {html}");
    };
    let rest = &html[start..];
    let end = rest[marker.len()..]
        .find("data-ignite-field=\"")
        .map_or(rest.len(), |next| next + marker.len());
    rest[..end].to_owned()
}

/// The tag of the form element named `field`, from its `<` to its `>`.
fn tag(html: &str, field: &str) -> String {
    let marker = format!("name=\"{field}\"");
    let at = html
        .find(&marker)
        .unwrap_or_else(|| panic!("the form has no {field} field"));
    let start = html[..at].rfind('<').unwrap();
    let end = html[at..].find('>').unwrap() + at;
    html[start..=end].to_owned()
}

/// `(screen, changes, field, message)`: a refused value and the message its field shows.
type Case = (
    &'static str,
    Vec<(&'static str, String)>,
    &'static str,
    &'static str,
);

fn cases() -> Vec<Case> {
    let long = "x".repeat(300);
    vec![
        (
            "options-general",
            vec![("blogname", long)],
            "blogname",
            "The Site Title field must not be greater than 255 characters.",
        ),
        (
            "options-general",
            vec![("timezone_string", "Mars/Olympus".into())],
            "timezone_string",
            "The timezone you have entered is not valid. Please select a valid timezone.",
        ),
        (
            "options-general",
            vec![("siteurl", "nope".into())],
            "siteurl",
            "Mission Control Address (URL) must be a valid URL.",
        ),
        (
            "options-general",
            vec![("home", String::new())],
            "home",
            "Site Address (URL) is required.",
        ),
        (
            "options-general",
            vec![("admin_email", "x@y".into())],
            "admin_email",
            "Please enter a valid email address.",
        ),
        (
            "options-general",
            vec![("start_of_week", "9".into())],
            "start_of_week",
            "Choose one of the options.",
        ),
        (
            "options-reading",
            vec![("show_on_front", "bogus".into())],
            "show_on_front",
            "Choose one of the options.",
        ),
        (
            "options-reading",
            vec![("posts_per_page", "abc".into())],
            "posts_per_page",
            "Blog pages show at most must be a whole number.",
        ),
        (
            "options-reading",
            vec![("posts_per_page", "0".into())],
            "posts_per_page",
            "Please enter a valid number of posts per page.",
        ),
        (
            "options-writing",
            vec![("default_category", "99999".into())],
            "default_category",
            "Choose one of the options.",
        ),
        (
            "options-media",
            vec![("thumbnail_size_w", "0".into())],
            "thumbnail_size_w",
            "The thumbnail width must be at least 1 pixel.",
        ),
        (
            "options-media",
            vec![("thumbnail_size_h", "0".into())],
            "thumbnail_size_h",
            "The thumbnail height must be at least 1 pixel.",
        ),
        (
            "options-media",
            vec![("large_size_h", String::new())],
            "large_size_h",
            "Large size: Max Height is required.",
        ),
        (
            "options-discussion",
            vec![("comments_per_page", "2.5".into())],
            "comments_per_page",
            "Top level comments per page must be a whole number.",
        ),
        (
            "options-permalink",
            vec![
                ("permalink_selection", "custom".into()),
                ("permalink_structure", String::new()),
            ],
            "permalink_structure",
            "A structure tag is required when using custom permalinks.",
        ),
    ]
}

#[test]
fn each_refused_value_shows_its_message_on_its_field() {
    run("a3_messages", |client, db| async move {
        let (_, email) = user(&db, "a3admin", "administrator").await;
        sign_in(&client, &email).await;
        for (screen, changes, field, message) in cases() {
            let csrf = token(&client).await;
            let fields = with(screen, &changes);
            let mut all: Vec<(&str, &str)> = vec![("_token", csrf.as_str())];
            all.extend(fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            let response = post(&client, &format!("/mc-admin/{screen}/1"), &all).await;
            let status = response.status();
            let body = response.into_string().await.unwrap_or_default();
            assert!(
                !body.contains("Something went wrong"),
                "{screen} {field}: Ignite's error page: {body}"
            );
            assert_eq!(status.code, 422, "{screen} {field} is refused: {body}");
            let segment = under(&body, field);
            assert!(
                segment.contains(message),
                "{screen} {field} shows \"{message}\" under it: {segment}"
            );
        }
    });
}

#[test]
fn refused_values_are_not_saved() {
    run("a3_not_saved", |client, db| async move {
        let (_, email) = user(&db, "a3saver", "administrator").await;
        sign_in(&client, &email).await;
        let long = "y".repeat(300);
        let csrf = token(&client).await;
        let fields = with("options-general", &[("blogname", long.clone())]);
        let mut all: Vec<(&str, &str)> = vec![("_token", csrf.as_str())];
        all.extend(fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let response = post(&client, "/mc-admin/options-general/1", &all).await;
        assert_eq!(response.status().code, 422);
        let stored: Option<Value> = get_option(&db, "blogname").await.unwrap();
        assert_ne!(stored, Some(json!(long)), "the refused title is not stored");
    });
}

#[test]
fn the_form_inputs_carry_their_html_constraints() {
    run("a3_html", |client, db| async move {
        let (_, email) = user(&db, "a3html", "administrator").await;
        sign_in(&client, &email).await;
        let (status, general) = get(&client, "/mc-admin/options-general/1/edit").await;
        assert_eq!(status.code, 200);
        assert!(
            tag(&general, "blogname").contains("maxlength=\"255\""),
            "{general}"
        );
        assert!(
            tag(&general, "admin_email").contains(" required"),
            "{general}"
        );
        assert!(tag(&general, "siteurl").contains(" required"), "{general}");
        assert!(
            !tag(&general, "blogdescription").contains(" required"),
            "{general}"
        );
        assert!(
            tag(&general, "timezone_string").contains(" required"),
            "{general}"
        );

        let (_, media) = get(&client, "/mc-admin/options-media/1/edit").await;
        assert!(
            tag(&media, "thumbnail_size_w").contains("min=\"1\""),
            "{media}"
        );
        assert!(
            tag(&media, "thumbnail_size_h").contains("min=\"1\""),
            "{media}"
        );
        assert!(
            tag(&media, "medium_size_w").contains("min=\"0\""),
            "{media}"
        );
        assert!(tag(&media, "large_size_h").contains(" required"), "{media}");

        let (_, reading) = get(&client, "/mc-admin/options-reading/1/edit").await;
        assert!(
            tag(&reading, "posts_per_page").contains("min=\"1\""),
            "{reading}"
        );
        assert!(
            tag(&reading, "posts_per_page").contains(" required"),
            "{reading}"
        );
    });
}
