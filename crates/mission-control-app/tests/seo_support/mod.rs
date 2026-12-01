//! What the SEO tests share: a site on a test database with the installer's migrations, Twenty
//! Twenty-Six active and `/%postname%/` links, and the front end's requests to it.
//!
//! The database is the one `MC_TEST_DATABASE_URL` names, or a fresh SQLite file when it is unset.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use mission_control::{AppOptions, rocket_with_options};
use mission_control_core::config::{Config, Environment, TrustedProxies};
use mission_control_core::content::{NewPost, Post, PostStatus, set_option, set_post_meta};
use mission_control_core::migrations::migrator;
use mission_control_core::types::Definition;
use mission_control_testing::{TestDatabase, create_users_table, database, unique_email};
use orbit_orm::{Database, raw};
use rocket::http::Status;
use rocket::local::asynchronous::Client;
use serde_json::{Value, json};

pub fn shipped_themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
}

/// A site with Twenty Twenty-Six active and an author named `seoadmin`.
pub struct Site {
    pub test: TestDatabase,
    pub author: i64,
}

impl Site {
    pub async fn new() -> Self {
        let test = database().await;
        let db = test.db();
        create_users_table(db).await;
        migrator()
            .unwrap()
            .run(db)
            .await
            .expect("runs the migrations");
        raw::execute(
            db,
            "INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)",
            &["seoadmin".into(), unique_email("seo").into(), "hash".into()],
        )
        .await
        .expect("inserts the author");
        let author = raw::fetch_scalar(db, "SELECT MAX(id) FROM users", &[])
            .await
            .expect("reads the author id");
        let site = Self { test, author };
        site.option("blogname", json!("Test Site")).await;
        site.option("blogdescription", json!("Just a test")).await;
        site.option("home", json!("https://example.test")).await;
        site.option("permalink_structure", json!("/%postname%/"))
            .await;
        site.option("stylesheet", json!("twentytwentysix")).await;
        site
    }

    pub fn db(&self) -> &Database {
        self.test.db()
    }

    /// The database, shared with a background task.
    pub fn shared_db(&self) -> std::sync::Arc<Database> {
        self.test.shared_db()
    }

    pub async fn option(&self, name: &str, value: Value) {
        set_option(self.db(), name, &value)
            .await
            .expect("sets the option");
    }

    /// A published post of `post_type`, made on `day` of March 2026.
    pub async fn post(&self, post_type: &str, title: &str, slug: &str, day: u32) -> Post {
        Post::create(
            self.db(),
            NewPost {
                status: PostStatus::Publish,
                title: title.to_owned(),
                slug: slug.to_owned(),
                content: format!("<p>Body of {title}.</p>"),
                published_at: Some(at(day)),
                ..NewPost::new(self.author, post_type)
            },
        )
        .await
        .expect("creates the post")
    }

    /// An image in the media library, as an upload leaves it: an attachment with its file, its
    /// size and its alt text. Returns its id.
    pub async fn image(&self, file: &str, width: u32, height: u32, alt: &str) -> i64 {
        let post = Post::create(
            self.db(),
            NewPost {
                status: PostStatus::Publish,
                title: file.to_owned(),
                slug: file.replace('/', "-"),
                mime_type: "image/jpeg".to_owned(),
                ..NewPost::new(self.author, "attachment")
            },
        )
        .await
        .expect("creates the attachment");
        let db = self.db();
        set_post_meta(db, post.id, "_wp_attached_file", &json!(file))
            .await
            .expect("stores the file");
        let metadata = json!({
            "width": width,
            "height": height,
            "file": file,
            "filesize": 1,
            "sizes": {},
        });
        set_post_meta(db, post.id, "_wp_attachment_metadata", &metadata)
            .await
            .expect("stores the size");
        set_post_meta(db, post.id, "_wp_attachment_image_alt", &json!(alt))
            .await
            .expect("stores the alt text");
        post.id
    }

    pub async fn client(&self, definitions: Vec<Definition>) -> Client {
        self.client_with(AppOptions {
            definitions,
            ..AppOptions::default()
        })
        .await
    }

    /// The app with `options`; its database is the site's.
    pub async fn client_with(&self, options: AppOptions) -> Client {
        let config = Config {
            database_url: "unused: the database is passed in".to_owned(),
            secret_key: "unused".to_owned(),
            debug: false,
            upload_max_bytes: 1024,
            themes_dir: shipped_themes(),
            uploads_dir: std::env::temp_dir().join("mc-unused-uploads"),
            plugins_dir: std::env::temp_dir().join("mc-unused-plugins"),
            environment: Environment::Production,
            trusted_proxies: TrustedProxies::None,
        };
        let options = AppOptions {
            database: Some(self.test.shared()),
            ..options
        };
        Client::tracked(rocket_with_options(config, options))
            .await
            .expect("the app ignites")
    }
}

pub fn at(day: u32) -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, day)
        .unwrap()
        .and_hms_opt(8, 5, 9)
        .unwrap()
}

pub async fn get(client: &Client, uri: &str) -> (Status, String) {
    let response = client.get(uri.to_owned()).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

/// The `<head>` of a page.
pub fn head_of(body: &str) -> &str {
    let from = body.find("<head>").expect("a head element");
    &body[from..body.find("</head>").expect("the head closes")]
}

/// The JSON of each `<script type="application/ld+json">` of `html`, parsed.
pub fn json_ld(html: &str) -> Vec<Value> {
    const OPEN: &str = "<script type=\"application/ld+json\">";
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(OPEN) {
        let after = &rest[at + OPEN.len()..];
        let end = after.find("</script>").expect("the script closes");
        out.push(serde_json::from_str(&after[..end]).expect("valid JSON"));
        rest = &after[end..];
    }
    out
}

/// A local HTTP server for the fake provider endpoints. Each request's request line is recorded
/// (`GET /path?query HTTP/1.1`) with its headers, and `answer` gives the status and the JSON body for its target.
/// Returns the server's base address (no trailing slash) and the recorded request lines.
pub fn fake_server(
    answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("binds a local port");
    let address = listener.local_addr().expect("has an address");
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clones"));
            let mut request = String::new();
            if reader.read_line(&mut request).is_err() {
                continue;
            }
            // The headers follow the request line, so a test can check the key they carry.
            let mut headers = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                headers.push_str(&line);
                line.clear();
            }
            let target = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
            log.lock()
                .unwrap()
                .push(format!("{}\n{headers}", request.trim_end()));
            let (status, body) = answer(&target);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://{address}"), seen)
}
