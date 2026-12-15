//! Each settings screen's refused value shows its own message on its field, and the form's
//! inputs carry the HTML constraints of their fields (A3, plan Workstream A). The other admin
//! forms do too: posts, pages, categories, tags, users, menus, post types and field groups,
//! in both admin themes.
//!
//! A refusal is a 422 with the typed values and one message under each invalid field, never
//! Ignite's "Something went wrong" page. The checks run before Ignite's field checks
//! (`RuntimeData::validate_form`), and the save refuses nothing that is not checked.
//!
//! The flows run on the database `MC_TEST_DATABASE_URL` names (see `admin_support`).

mod admin_support;

use admin_support::{choose_theme, get, post, run, sign_in, token, user};
use mission_control_core::content::get_option;
use mission_control_core::content::{Taxonomy, Term};
use orbit_orm::raw;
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

/// The two admin themes, by their profile value.
const THEMES: [&str; 2] = ["ignite", "wordpress"];

/// `(path, fields, field, message)`: a create form of another screen, with a refused value, and
/// the message its field shows.
type FormCase = (
    &'static str,
    Vec<(&'static str, String)>,
    &'static str,
    &'static str,
);

fn form_cases() -> Vec<FormCase> {
    let s = |k: &'static str, v: &str| (k, v.to_owned());
    vec![
        // Values Ignite's own checks refuse: a blank required field, an unknown choice and a
        // number that is not whole.
        (
            "post",
            vec![s("title", ""), s("status", "draft")],
            "title",
            "Title is required.",
        ),
        (
            "post",
            vec![s("title", "A3"), s("status", "bogus")],
            "status",
            "Choose one of the options.",
        ),
        (
            "page",
            vec![
                s("title", "A3"),
                s("status", "draft"),
                s("menu_order", "abc"),
            ],
            "menu_order",
            "Order must be a whole number.",
        ),
        (
            "users",
            vec![
                s("name", "a3role"),
                s("email", "a3role@example.test"),
                s("password", "Secret-12345"),
                s("role", "emperor"),
            ],
            "role",
            "Choose one of the options.",
        ),
        // Values past the limits of what is stored, which answered Ignite's error page or were
        // dropped.
        (
            "post",
            vec![
                s("title", "A3"),
                s("status", "draft"),
                s("password", &"p".repeat(256)),
            ],
            "password",
            "The Password field must not be greater than 255 characters.",
        ),
        (
            "page",
            vec![
                s("title", "A3"),
                s("status", "draft"),
                s("menu_order", "99999999999"),
            ],
            "menu_order",
            "The Order field must be between -2147483648 and 2147483647.",
        ),
        (
            "category",
            vec![s("name", "A3 long slug"), s("slug", &"c".repeat(201))],
            "slug",
            "Slug must not exceed 200 characters.",
        ),
        (
            // 100 letters that `sanitize_title` stores percent-encoded, as 900 characters.
            "category",
            vec![
                s("name", "A3 encoded slug"),
                s("slug", &"\u{6f22}".repeat(100)),
            ],
            "slug",
            "Slug must not exceed 200 characters.",
        ),
        (
            "post_tag",
            vec![s("name", "A3 tag"), s("slug", &"t".repeat(201))],
            "slug",
            "Slug must not exceed 200 characters.",
        ),
        (
            "users",
            vec![
                s("name", &"u".repeat(61)),
                s("email", "a3long@example.test"),
                s("password", "Secret-12345"),
            ],
            "name",
            "Username may not be longer than 60 characters.",
        ),
        (
            "users",
            vec![
                s("name", "a3email"),
                s("email", &format!("{}@example.test", "e".repeat(90))),
                s("password", "Secret-12345"),
            ],
            "email",
            "User email may not be longer than 100 characters.",
        ),
        (
            "nav-menus",
            vec![s("name", &"m".repeat(201))],
            "name",
            "The Menu Name field must not be greater than 200 characters.",
        ),
        (
            "post-types",
            vec![
                s("plural_label", "Books"),
                s("singular_label", "Book"),
                s("key", "a3book"),
                s("menu_position", "99999999999"),
            ],
            "menu_position",
            "The Menu Position field must be between -2147483648 and 2147483647.",
        ),
        (
            "field-groups",
            vec![s("title", "A3 group"), s("menu_order", "-99999999999")],
            "menu_order",
            "The Order No. field must be between -2147483648 and 2147483647.",
        ),
    ]
}

#[test]
fn each_refused_value_on_the_other_forms_shows_its_message_on_its_field() {
    run("a3_forms", |client, db| async move {
        let (_, email) = user(&db, "a3forms", "administrator").await;
        sign_in(&client, &email).await;
        for theme in THEMES {
            choose_theme(&client, theme).await;
            for (path, fields, field, message) in form_cases() {
                let csrf = token(&client).await;
                let mut all: Vec<(&str, &str)> = vec![("_token", csrf.as_str())];
                all.extend(fields.iter().map(|(k, v)| (*k, v.as_str())));
                let response = post(&client, &format!("/mc-admin/{path}"), &all).await;
                let status = response.status();
                let body = response.into_string().await.unwrap_or_default();
                assert!(
                    !body.contains("Something went wrong"),
                    "{theme} {path} {field}: Ignite's error page: {body}"
                );
                assert_eq!(
                    status.code, 422,
                    "{theme} {path} {field} is refused: {body}"
                );
                let segment = under(&body, field);
                assert!(
                    segment.contains(message),
                    "{theme} {path} {field} shows \"{message}\" under it: {segment}"
                );
            }
        }
    });
}

#[test]
fn refused_values_on_the_other_forms_are_not_saved() {
    run("a3_forms_not_saved", |client, db| async move {
        let (_, email) = user(&db, "a3nosave", "administrator").await;
        sign_in(&client, &email).await;
        let send = async |path: &str, fields: &[(&str, &str)]| {
            let csrf = token(&client).await;
            let mut all: Vec<(&str, &str)> = vec![("_token", csrf.as_str())];
            all.extend_from_slice(fields);
            post(&client, &format!("/mc-admin/{path}"), &all)
                .await
                .status()
                .code
        };
        let password = "p".repeat(256);
        let fields = [("title", "A3 unsaved"), ("status", "draft")];
        let mut with_password = fields.to_vec();
        with_password.push(("password", &password));
        assert_eq!(send("post", &with_password).await, 422);
        let posts: Option<i64> = raw::fetch_scalar(
            db.as_ref(),
            "SELECT COUNT(*) FROM posts WHERE title = 'A3 unsaved'",
            &[],
        )
        .await
        .unwrap();
        assert_eq!(posts, Some(0), "the refused post is not saved");

        let slug = "c".repeat(201);
        assert_eq!(
            send("category", &[("name", "A3 unsaved"), ("slug", &slug)]).await,
            422
        );
        let terms = Term::all(db.as_ref(), &Taxonomy::CATEGORY).await.unwrap();
        assert!(
            !terms.iter().any(|t| t.name == "A3 unsaved"),
            "the refused category is not saved"
        );

        let long_email = format!("{}@example.test", "e".repeat(90));
        assert_eq!(
            send(
                "users",
                &[
                    ("name", "a3unsaved"),
                    ("email", &long_email),
                    ("password", "Secret-12345"),
                ],
            )
            .await,
            422
        );
        let users: Option<i64> = raw::fetch_scalar(
            db.as_ref(),
            "SELECT COUNT(*) FROM users WHERE name = 'a3unsaved'",
            &[],
        )
        .await
        .unwrap();
        assert_eq!(users, Some(0), "the refused user is not saved");

        // A value within the limits is still saved.
        let order = i32::MAX.to_string();
        assert_eq!(
            send(
                "page",
                &[
                    ("title", "A3 saved"),
                    ("status", "draft"),
                    ("menu_order", &order)
                ],
            )
            .await,
            303
        );
        let kept = "c".repeat(200);
        assert_eq!(
            send("category", &[("name", "A3 saved"), ("slug", &kept)]).await,
            303
        );
    });
}

#[test]
fn the_other_forms_carry_their_html_constraints_and_the_check_script() {
    run("a3_forms_html", |client, db| async move {
        let (id, email) = user(&db, "a3formhtml", "administrator").await;
        sign_in(&client, &email).await;
        for theme in THEMES {
            choose_theme(&client, theme).await;
            let (status, post_new) = get(&client, "/mc-admin/post/new").await;
            assert_eq!(status.code, 200, "{theme}");
            assert!(
                tag(&post_new, "title").contains(" required"),
                "{theme}: {post_new}"
            );
            assert!(
                tag(&post_new, "password").contains("maxlength=\"255\""),
                "{theme}: {post_new}"
            );
            assert!(
                !tag(&post_new, "excerpt").contains(" required"),
                "{theme}: {post_new}"
            );
            assert!(
                post_new.contains("data-mc-field-check"),
                "{theme}: {post_new}"
            );

            let (_, page_new) = get(&client, "/mc-admin/page/new").await;
            let order = tag(&page_new, "menu_order");
            assert!(
                order.contains("min=\"-2147483648\"") && order.contains("max=\"2147483647\""),
                "{theme}: {order}"
            );

            let (_, category) = get(&client, "/mc-admin/category/new").await;
            assert!(tag(&category, "name").contains(" required"), "{theme}");
            assert!(
                tag(&category, "name").contains("maxlength=\"200\""),
                "{theme}: {category}"
            );
            assert!(
                tag(&category, "slug").contains("maxlength=\"200\""),
                "{theme}: {category}"
            );

            let (_, users_new) = get(&client, "/mc-admin/users/new").await;
            let name = tag(&users_new, "name");
            assert!(
                name.contains(" required") && name.contains("maxlength=\"60\""),
                "{theme}: {name}"
            );
            assert!(
                tag(&users_new, "email").contains("maxlength=\"100\""),
                "{theme}: {users_new}"
            );
            assert!(
                tag(&users_new, "password").contains(" required"),
                "{theme}: {users_new}"
            );
            // On Edit User a blank password keeps the stored one: it is not required.
            let (_, user_edit) = get(&client, &format!("/mc-admin/users/{id}/edit")).await;
            assert!(
                !tag(&user_edit, "password").contains(" required"),
                "{theme}: {user_edit}"
            );

            let (_, menu) = get(&client, "/mc-admin/nav-menus/new").await;
            assert!(
                tag(&menu, "name").contains("maxlength=\"200\""),
                "{theme}: {menu}"
            );

            // A refused form keeps its constraints when it comes back.
            let csrf = token(&client).await;
            let response = post(
                &client,
                "/mc-admin/post",
                &[("_token", &csrf), ("title", ""), ("status", "draft")],
            )
            .await;
            let again = response.into_string().await.unwrap_or_default();
            assert!(
                tag(&again, "title").contains(" required"),
                "{theme}: {again}"
            );
            assert!(again.contains("data-mc-field-check"), "{theme}: {again}");
        }
    });
}
