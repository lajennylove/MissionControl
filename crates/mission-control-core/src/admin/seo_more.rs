//! The SEO screens that keep their records in tables or have their own logic: Redirects (a list
//! of rules, SEOPress PRO's Redirections), 404 errors (the log of 404 addresses) and Redirect
//! tools (the URL tester, the CSV import and export, and the 404 monitoring's settings).
//! `seo.rs` registers them with the other SEO screens and routes their records here.
//!
//! The Redirects and 404 errors screens are Ignite's list, form and delete over the
//! `redirects` and `not_found_logs` tables ([`RedirectsData`], [`NotFoundData`]); the 404 list's
//! row action turns an address into a redirect. The tools screen is one record like the other
//! settings screens, whose saves run an import and keep the 404 settings, and whose form shows
//! the tester's answer and the export.

use ignite_core::{
    ActingUser, ActionResult, ColumnDef, Direction, FieldDef, FieldKindDef, ListQuery, Page, Row,
    RuntimeData, RuntimeFuture, ValidationError,
};
use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::managers::{flag, number, text};
use super::settings::refused_save;
use crate::content::{MetaError, get_option, set_option};
use crate::seo::feeds;
use crate::seo::not_found::{self, AutoRedirect, NotFound};
use crate::seo::redirects::{self, Listing, MatchType, NewRedirect, Redirect};
use crate::seo::robots::{self, SiteFiles};
use crate::seo::sitemaps;

/// The option the redirect tools screen keeps: the address last tested and the last import's
/// report.
pub const TOOLS_OPTION: &str = "mc_seo_redirect_tools";

pub(super) fn field(name: &str, label: &str, kind: FieldKindDef) -> FieldDef {
    FieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required: false,
    }
}

fn choices(pairs: &[(String, String)]) -> Vec<(String, String)> {
    pairs.to_vec()
}

/// The fields of the Redirects form.
pub fn redirect_fields() -> Vec<FieldDef> {
    let types: Vec<(String, String)> = MatchType::ALL
        .iter()
        .map(|m| (m.slug().to_owned(), m.label().to_owned()))
        .collect();
    let statuses: Vec<(String, String)> = [
        (301, "301 Moved Permanently"),
        (302, "302 Found (temporary)"),
        (307, "307 Temporary Redirect"),
        (410, "410 Gone"),
        (451, "451 Unavailable For Legal Reasons"),
    ]
    .iter()
    .map(|(code, label)| (code.to_string(), (*label).to_owned()))
    .collect();
    let mut source = field("source", "Source", FieldKindDef::Text);
    source.required = true;
    vec![
        source,
        field("match_type", "Match", FieldKindDef::Select(choices(&types))),
        field(
            "target",
            "Target (not used by 410 and 451)",
            FieldKindDef::Text,
        ),
        field("status", "Status", FieldKindDef::Select(statuses)),
        field("category", "Category", FieldKindDef::Text),
        field("enabled", "Enabled", FieldKindDef::Checkbox),
    ]
}

/// The columns of the Redirects list.
pub fn redirect_columns() -> Vec<ColumnDef> {
    let column = |key: &str, label: &str, searchable: bool| ColumnDef {
        key: key.to_owned(),
        label: label.to_owned(),
        sortable: true,
        searchable,
    };
    vec![
        column("source", "Source", true),
        column("target", "Target", true),
        column("status", "Status", false),
        column("match_type", "Match", false),
        column("category", "Category", true),
        column("hits", "Hits", false),
        column("enabled", "Enabled", false),
    ]
}

fn form_row(rule: &Redirect) -> Row {
    let mut row = Row::new();
    row.insert("id".into(), json!(rule.id));
    row.insert("source".into(), json!(rule.source));
    row.insert("match_type".into(), json!(rule.match_type.slug()));
    row.insert("target".into(), json!(rule.target));
    row.insert("status".into(), json!(rule.status.to_string()));
    row.insert("category".into(), json!(rule.category));
    row.insert("enabled".into(), json!(rule.enabled));
    row
}

fn list_row(rule: &Redirect) -> Row {
    let mut row = form_row(rule);
    row.insert("match_type".into(), json!(rule.match_type.label()));
    row.insert("hits".into(), json!(rule.hits));
    row.insert(
        "enabled".into(),
        json!(if rule.enabled { "On" } else { "Off" }),
    );
    row
}

/// The rule a Redirects form describes. A field the form did not send keeps `base`'s value.
fn rule_of(input: &Row, base: Option<&Redirect>) -> NewRedirect {
    let keep = |name: &str, current: Option<String>| {
        text(input, name).unwrap_or_else(|| current.unwrap_or_default())
    };
    NewRedirect {
        source: keep("source", base.map(|r| r.source.clone())),
        match_type: MatchType::parse(&keep(
            "match_type",
            base.map(|r| r.match_type.slug().to_owned()),
        ))
        .unwrap_or(MatchType::Exact),
        target: keep("target", base.map(|r| r.target.clone())),
        status: keep("status", base.map(|r| r.status.to_string()))
            .parse()
            .unwrap_or(0),
        category: keep("category", base.map(|r| r.category.clone())),
        enabled: flag(input, "enabled").unwrap_or_else(|| base.is_none_or(|r| r.enabled)),
    }
}

fn refusal(problems: Vec<(&'static str, String)>) -> ValidationError {
    ValidationError::with_messages(problems)
}

/// The records of the Redirects screen: the rows of `redirects`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RedirectsData;

impl RedirectsData {
    async fn create_checked(
        &self,
        db: &Database,
        input: Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let new = rule_of(&input, None);
        let problems = new.problems();
        if !problems.is_empty() {
            return Ok(Err(refusal(problems)));
        }
        let id = redirects::insert(db, &new).await?;
        let rule = redirects::find(db, id)
            .await?
            .ok_or(Error::NotFound { table: "redirects" })?;
        Ok(Ok(form_row(&rule)))
    }

    async fn update_checked(
        &self,
        db: &Database,
        id: i64,
        input: Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let Some(base) = redirects::find(db, id).await? else {
            return Err(Error::NotFound { table: "redirects" });
        };
        let new = rule_of(&input, Some(&base));
        let problems = new.problems();
        if !problems.is_empty() {
            return Ok(Err(refusal(problems)));
        }
        redirects::update(db, id, &new).await?;
        let rule = redirects::find(db, id)
            .await?
            .ok_or(Error::NotFound { table: "redirects" })?;
        Ok(Ok(form_row(&rule)))
    }
}

impl RuntimeData for RedirectsData {
    fn list<'a>(&'a self, db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let (sort, descending) = match &query.sort {
                Some((column, direction)) => (Some(column.clone()), *direction == Direction::Desc),
                None => (None, false),
            };
            let (rules, total) = redirects::list(
                db,
                &Listing {
                    offset: query.offset(),
                    limit: query.per_page,
                    search: query.search.clone(),
                    sort,
                    descending,
                },
            )
            .await?;
            Ok(Page {
                rows: rules.iter().map(list_row).collect(),
                total,
            })
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move { Ok(redirects::find(db, id).await?.as_ref().map(form_row)) })
    }

    fn create<'a>(&'a self, db: &'a Database, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            match self.create_checked(db, input).await? {
                Ok(row) => Ok(row),
                Err(e) => Err(refused_save(&e.to_string())),
            }
        })
    }

    fn try_create_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(self.create_checked(db, input))
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            match self.update_checked(db, id, input).await? {
                Ok(row) => Ok(row),
                Err(e) => Err(refused_save(&e.to_string())),
            }
        })
    }

    fn try_update_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        id: i64,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(self.update_checked(db, id, input))
    }

    fn delete<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async move { Ok(u64::from(redirects::delete(db, id).await?)) })
    }
}

fn meta_error(e: MetaError) -> Error {
    match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => {
            Error::Database(orbit_orm::__sqlx::Error::Protocol(e.to_string()))
        }
    }
}

/// The fields of the 404 errors form.
pub fn not_found_fields() -> Vec<FieldDef> {
    vec![
        field("url", "Address (read only)", FieldKindDef::Text),
        field(
            "redirect_to",
            "Redirect to (used by the Redirect action; blank: the automatic redirect's address, \
             else the home page)",
            FieldKindDef::Text,
        ),
    ]
}

/// The columns of the 404 errors list.
pub fn not_found_columns() -> Vec<ColumnDef> {
    let column = |key: &str, label: &str, searchable: bool| ColumnDef {
        key: key.to_owned(),
        label: label.to_owned(),
        sortable: true,
        searchable,
    };
    vec![
        column("url", "Address", true),
        column("hits", "Times asked for", false),
        column("redirect_to", "Redirect to", false),
        column("last_seen_at", "Last asked for", false),
        column("first_seen_at", "First asked for", false),
    ]
}

fn when(date: chrono::NaiveDateTime) -> String {
    date.format("%Y-%m-%d %H:%M").to_string()
}

fn not_found_row(entry: &NotFound) -> Row {
    let mut row = Row::new();
    row.insert("id".into(), json!(entry.id));
    row.insert("url".into(), json!(entry.url));
    row.insert("hits".into(), json!(entry.hits));
    row.insert("redirect_to".into(), json!(entry.redirect_to));
    row.insert("last_seen_at".into(), json!(when(entry.last_seen_at)));
    row.insert("first_seen_at".into(), json!(when(entry.first_seen_at)));
    row
}

/// The records of the 404 errors screen: the rows of `not_found_logs`. Only the redirect target
/// can be edited; New is refused by the screen's authorization.
#[derive(Clone, Copy, Debug, Default)]
pub struct NotFoundData;

impl RuntimeData for NotFoundData {
    fn list<'a>(&'a self, db: &'a Database, query: &'a ListQuery) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let (sort, descending) = match &query.sort {
                Some((column, direction)) => (Some(column.as_str()), *direction == Direction::Desc),
                None => (None, false),
            };
            let (rows, total) = not_found::list(
                db,
                query.offset(),
                query.per_page,
                query.search.as_deref(),
                sort,
                descending,
            )
            .await?;
            Ok(Page {
                rows: rows.iter().map(not_found_row).collect(),
                total,
            })
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move { Ok(not_found::find(db, id).await?.as_ref().map(not_found_row)) })
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async {
            Err(Error::Unsupported {
                operation: "adding a 404 address by hand",
                driver: "Mission Control's 404 log",
            })
        })
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            match self.update_checked(db, id, input).await? {
                Ok(row) => Ok(row),
                Err(e) => Err(refused_save(&e.to_string())),
            }
        })
    }

    fn try_update_for<'a>(
        &'a self,
        db: &'a Database,
        _user: &'a ActingUser,
        id: i64,
        input: Row,
    ) -> RuntimeFuture<'a, Result<Row, ValidationError>> {
        Box::pin(self.update_checked(db, id, input))
    }

    fn delete<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async move { Ok(u64::from(not_found::delete(db, id).await?)) })
    }
}

impl NotFoundData {
    async fn update_checked(
        &self,
        db: &Database,
        id: i64,
        input: Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        let Some(entry) = not_found::find(db, id).await? else {
            return Err(Error::NotFound {
                table: "not_found_logs",
            });
        };
        let target = text(&input, "redirect_to").unwrap_or(entry.redirect_to);
        if !target.is_empty() {
            let probe = NewRedirect::permanent("/probe", target.clone());
            if let Some(problem) = probe.problems().into_iter().find(|(f, _)| *f == "target") {
                return Ok(Err(ValidationError::with_messages([(
                    "redirect_to",
                    problem.1,
                )])));
            }
        }
        not_found::set_target(db, id, &target).await?;
        let entry = not_found::find(db, id).await?.ok_or(Error::NotFound {
            table: "not_found_logs",
        })?;
        Ok(Ok(not_found_row(&entry)))
    }
}

/// The 404 list's one-click action: the address becomes a 301 redirect and leaves the log.
pub fn redirect_action() -> ignite_core::RowAction {
    ignite_core::RowAction::make("redirect")
        .label("Redirect")
        .requires_confirmation()
        .modal_description(
            "Redirect this address with a 301 to the target typed for it, else to the automatic \
             redirect's address, else to the home page, and take it off the log?",
        )
        .success_notification_title("The redirect was created.")
        .action(|db, _user, id, _row| -> RuntimeFuture<'_, ActionResult> {
            Box::pin(async move { Ok(not_found::make_redirect(db, id).await?.map(|_| ())) })
        })
}

/// The fields of the redirect tools screen.
pub fn tools_fields() -> Vec<FieldDef> {
    let auto: Vec<(String, String)> = [
        (
            AutoRedirect::Off,
            "No automatic redirect: show the 404 page",
        ),
        (AutoRedirect::Home, "Redirect every 404 to the home page"),
        (
            AutoRedirect::Custom,
            "Redirect every 404 to the address below",
        ),
    ]
    .iter()
    .map(|(a, l)| (a.slug().to_owned(), (*l).to_owned()))
    .collect();
    let status = vec![
        ("301".to_owned(), "301 Moved Permanently".to_owned()),
        ("302".to_owned(), "302 Found (temporary)".to_owned()),
    ];
    vec![
        field("test_url", "Address to test", FieldKindDef::Text),
        field(
            "test_result",
            "What a visitor gets (change the address and save to test another)",
            FieldKindDef::Textarea,
        ),
        field(
            "import_csv",
            "Import: paste CSV rows (source,target,status,match,category,enabled)",
            FieldKindDef::Textarea,
        ),
        field(
            "import_htaccess",
            "Import: paste .htaccess lines (Redirect, RedirectPermanent, RedirectTemp, RedirectMatch)",
            FieldKindDef::Textarea,
        ),
        field("import_result", "Last import", FieldKindDef::Textarea),
        field(
            "export_csv",
            "Export: every redirect as CSV",
            FieldKindDef::Textarea,
        ),
        field(
            "export_htaccess",
            "Export: every redirect as .htaccess lines (RedirectMatch)",
            FieldKindDef::Textarea,
        ),
        field(
            "log_404",
            "Log the addresses that answer 404",
            FieldKindDef::Checkbox,
        ),
        field(
            "max_404",
            "Most addresses kept in the log",
            FieldKindDef::Number,
        ),
        field("auto_404", "Automatic redirect", FieldKindDef::Select(auto)),
        field(
            "auto_404_target",
            "Address for the automatic redirect",
            FieldKindDef::Text,
        ),
        field(
            "auto_404_status",
            "Status of the automatic redirect",
            FieldKindDef::Select(status),
        ),
        field(
            "notify_404",
            "Email me when a new address answers 404 (at most one email every ten minutes)",
            FieldKindDef::Checkbox,
        ),
        field(
            "notify_404_email",
            "Send it to (blank: the site's admin email)",
            FieldKindDef::Email,
        ),
    ]
}

async fn tools_stored(db: &Database) -> Result<Value, Error> {
    match get_option(db, TOOLS_OPTION).await {
        Ok(Some(value)) if value.is_object() => Ok(value),
        Ok(_) | Err(MetaError::InvalidJson(_)) => Ok(json!({})),
        Err(e) => Err(meta_error(e)),
    }
}

/// The redirect tools record: the saved address, the tester's answer for it, the last import's
/// report, the export and the 404 settings.
pub async fn tools_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let stored = tools_stored(db).await?;
    let url = stored["test_url"].as_str().unwrap_or_default().to_owned();
    let result = if url.is_empty() {
        String::new()
    } else {
        redirects::describe(redirects::test_url(db, &url).await?.as_ref())
    };
    row.insert("test_url".into(), json!(url));
    row.insert("test_result".into(), json!(result));
    row.insert("import_csv".into(), json!(""));
    row.insert("import_htaccess".into(), json!(""));
    row.insert(
        "import_result".into(),
        json!(stored["import_result"].as_str().unwrap_or_default()),
    );
    row.insert(
        "export_csv".into(),
        json!(redirects::to_csv(&redirects::all(db).await?)),
    );
    row.insert(
        "export_htaccess".into(),
        json!(redirects::to_htaccess(&redirects::all(db).await?)),
    );
    let settings = not_found::Settings::load(db).await?;
    row.insert("log_404".into(), json!(settings.log));
    row.insert("max_404".into(), json!(settings.max_logs.to_string()));
    row.insert("auto_404".into(), json!(settings.auto_redirect.slug()));
    row.insert("auto_404_target".into(), json!(settings.auto_target));
    row.insert(
        "auto_404_status".into(),
        json!(settings.auto_status.to_string()),
    );
    row.insert("notify_404".into(), json!(settings.notify));
    row.insert("notify_404_email".into(), json!(settings.notify_email));
    Ok(())
}

/// Saves the redirect tools record: remembers the address, imports the pasted rows and keeps the
/// 404 settings.
pub async fn tools_save(db: &Database, input: &Row) -> Result<Result<(), ValidationError>, Error> {
    let mut stored = tools_stored(db).await?;
    if input.contains_key("log_404") || input.contains_key("auto_404") {
        let current = not_found::Settings::load(db).await?;
        let settings = not_found::Settings {
            log: flag(input, "log_404").unwrap_or(false),
            max_logs: number(input, "max_404")
                .filter(|n| *n > 0)
                .unwrap_or(current.max_logs),
            auto_redirect: match text(input, "auto_404").as_deref() {
                Some("home") => AutoRedirect::Home,
                Some("custom") => AutoRedirect::Custom,
                _ => AutoRedirect::Off,
            },
            auto_target: text(input, "auto_404_target").unwrap_or_default(),
            auto_status: if text(input, "auto_404_status").as_deref() == Some("302") {
                302
            } else {
                301
            },
            notify: flag(input, "notify_404").unwrap_or(false),
            notify_email: text(input, "notify_404_email").unwrap_or_default(),
        };
        let problems = settings.problems();
        if !problems.is_empty() {
            return Ok(Err(ValidationError::with_messages(problems)));
        }
        settings.save(db).await?;
    }
    if let Some(url) = text(input, "test_url") {
        stored["test_url"] = json!(url);
    }
    if let Some(csv) = input
        .get("import_csv")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
    {
        stored["import_result"] = json!(redirects::import(db, csv).await?.summary());
    }
    if let Some(lines) = input
        .get("import_htaccess")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
    {
        stored["import_result"] = json!(redirects::import_htaccess(db, lines).await?.summary());
    }
    set_option(db, TOOLS_OPTION, &stored)
        .await
        .map_err(meta_error)?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Sitemaps

/// The fields of the Sitemaps screen. `post_types` and `taxonomies` are the `(slug, label)` pairs
/// the sitemaps can leave out or list.
pub fn sitemaps_fields(
    post_types: &[(String, String)],
    taxonomies: &[(String, String)],
) -> Vec<FieldDef> {
    vec![
        field("enabled", "Serve the XML sitemaps", FieldKindDef::Checkbox),
        field(
            "exclude_post_types",
            "Leave these post types out",
            FieldKindDef::CheckboxList(post_types.to_vec()),
        ),
        field(
            "exclude_taxonomies",
            "Leave these taxonomies out",
            FieldKindDef::CheckboxList(taxonomies.to_vec()),
        ),
        field("video", "Serve the video sitemap", FieldKindDef::Checkbox),
        field(
            "news",
            "Serve the Google News sitemap",
            FieldKindDef::Checkbox,
        ),
        field(
            "news_name",
            "Publication name for Google News (blank: the site title)",
            FieldKindDef::Text,
        ),
        field(
            "news_post_types",
            "Post types in the Google News sitemap (none ticked: posts)",
            FieldKindDef::CheckboxList(post_types.to_vec()),
        ),
    ]
}

/// The Sitemaps record.
pub async fn sitemaps_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let settings = sitemaps::Settings::load(db).await?;
    row.insert("enabled".into(), json!(settings.enabled));
    row.insert(
        "exclude_post_types".into(),
        json!(settings.exclude_post_types),
    );
    row.insert(
        "exclude_taxonomies".into(),
        json!(settings.exclude_taxonomies),
    );
    row.insert("video".into(), json!(settings.video));
    row.insert("news".into(), json!(settings.news));
    row.insert("news_name".into(), json!(settings.news_name));
    row.insert("news_post_types".into(), json!(settings.news_post_types));
    Ok(())
}

/// Saves the Sitemaps record.
pub async fn sitemaps_save(db: &Database, input: &Row) -> Result<(), Error> {
    let strings = |key: &str| -> Vec<String> {
        super::managers::list(input, key)
            .map(|items| super::managers::strings(&items))
            .unwrap_or_default()
    };
    let current = sitemaps::Settings::load(db).await?;
    let settings = sitemaps::Settings {
        enabled: flag(input, "enabled").unwrap_or(false),
        exclude_post_types: if input.contains_key("exclude_post_types") {
            strings("exclude_post_types")
        } else {
            current.exclude_post_types
        },
        exclude_taxonomies: if input.contains_key("exclude_taxonomies") {
            strings("exclude_taxonomies")
        } else {
            current.exclude_taxonomies
        },
        video: flag(input, "video").unwrap_or(false),
        news: flag(input, "news").unwrap_or(false),
        news_name: crate::content::sanitize_text_field(
            &text(input, "news_name").unwrap_or_default(),
        ),
        news_post_types: if input.contains_key("news_post_types") {
            strings("news_post_types")
        } else {
            current.news_post_types
        },
    };
    settings.save(db).await
}

// ---------------------------------------------------------------------------------------------
// robots.txt and .htaccess

/// What the robots screen needs besides the database: the site's files, and the admin's address
/// for the default robots.txt.
#[derive(Debug, Clone, Default)]
pub struct SeoServices {
    /// The site's folder and web server.
    pub files: SiteFiles,
    /// The admin's address (`/mc-admin`).
    pub admin_path: String,
    /// The site secret that seals the saved keys (`IGNITE_SECRET_KEY`; empty when unset).
    pub site_secret: String,
    /// The database, shared with the background runs the screens start (none in tests).
    pub db: Option<std::sync::Arc<Database>>,
}

/// The fields of the robots.txt and .htaccess screen.
pub fn robots_fields() -> Vec<FieldDef> {
    vec![
        field(
            "robots_txt",
            "robots.txt (save the default text, or nothing, to go back to the default)",
            FieldKindDef::Textarea,
        ),
        field(
            "htaccess_status",
            ".htaccess: what happens when you save",
            FieldKindDef::Textarea,
        ),
        field("htaccess", ".htaccess rules", FieldKindDef::Textarea),
    ]
}

/// The robots record: the text served, the .htaccess status and rules.
pub async fn robots_read(
    db: &Database,
    services: &SeoServices,
    row: &mut Row,
) -> Result<(), Error> {
    let saved = robots::Settings::load(db).await?;
    let robots_txt = if saved.robots_txt.trim().is_empty() {
        robots::default_for_site(db, &services.admin_path).await?
    } else {
        saved.robots_txt.clone()
    };
    row.insert("robots_txt".into(), json!(robots_txt));
    let (rewrites, generated) = robots::site_rules(db).await?;
    row.insert(
        "htaccess_status".into(),
        json!(services.files.status(rewrites)),
    );
    row.insert(
        "htaccess".into(),
        json!(robots::htaccess_text(&saved.htaccess, &generated)),
    );
    Ok(())
}

/// Saves the robots record: the robots.txt text, and the .htaccess rules (written to the file when
/// the site runs on Apache and its folder is writable).
pub async fn robots_save(
    db: &Database,
    services: &SeoServices,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    let mut saved = robots::Settings::load(db).await?;
    if let Some(Value::String(text)) = input.get("robots_txt") {
        let text = robots::normalize(text);
        if text.len() > robots::MAX_BYTES || text.contains('\0') {
            return Ok(Err(ValidationError::with_messages([(
                "robots_txt",
                "The robots.txt text is too long, or has a null character.",
            )])));
        }
        let default = robots::default_for_site(db, &services.admin_path).await?;
        saved.robots_txt = if text.trim().is_empty() || text.trim() == default.trim() {
            String::new()
        } else {
            text
        };
    }
    let mut rules = None;
    if let Some(Value::String(text)) = input.get("htaccess") {
        let text = robots::normalize(text);
        if text.len() > robots::MAX_BYTES || text.contains('\0') {
            return Ok(Err(ValidationError::with_messages([(
                ".htaccess",
                "The .htaccess rules are too long, or have a null character.",
            )])));
        }
        // The rules shown are the managed block; text equal to what WordPress would write goes
        // back to following the site's settings. Every save writes the block (WordPress writes
        // on each permalink save): a file that already has it is left as it is.
        let (rewrites, generated) = robots::site_rules(db).await?;
        saved.htaccess = if text.trim() == generated.trim() {
            String::new()
        } else {
            text.clone()
        };
        rules = Some((rewrites, text));
    }
    if let Some((rewrites, rules)) = rules {
        match services.files.write_rules(&rules, rewrites) {
            Ok(_) => {}
            Err(e) => {
                return Ok(Err(ValidationError::with_messages([(
                    "htaccess",
                    format!("The file was not written: {e}."),
                )])));
            }
        }
    }
    saved.save(db).await?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Google (Search Console and Analytics)

/// The option of the Google screen: the Search Console property, the period, and the last runs.
pub const GOOGLE_OPTION: &str = "mc_seo_google";

/// The fields of the Google screen: the client id, the connection, the Search Console report and
/// the index check.
pub fn google_fields() -> Vec<FieldDef> {
    vec![
        field(
            "client_id",
            "OAuth client ID (from Google Cloud)",
            FieldKindDef::Text,
        ),
        field(
            "client_secret",
            "OAuth client secret (entered here; sealed in the database, shown only by its last four)",
            FieldKindDef::Text,
        ),
        field("status", "Connection", FieldKindDef::Text),
        field(
            "connect",
            "Connect to Google now (saving with this box ticked gives the address to open)",
            FieldKindDef::Checkbox,
        ),
        field(
            "site_url",
            "Search Console property (for example https://example.com/)",
            FieldKindDef::Url,
        ),
        field(
            "days",
            "Days of Search Console data (1 to 90)",
            FieldKindDef::Number,
        ),
        field(
            "report_now",
            "Read the pages' clicks and impressions now",
            FieldKindDef::Checkbox,
        ),
        field(
            "pages",
            "Pages, most clicks first: clicks, impressions, CTR and position",
            FieldKindDef::Textarea,
        ),
        field(
            "inspect_url",
            "Page to check in the index (its address)",
            FieldKindDef::Url,
        ),
        field(
            "inspect",
            "Check the page's index status now",
            FieldKindDef::Checkbox,
        ),
        field("verdict", "Index status", FieldKindDef::Text),
        field(
            "ga_property",
            "Google Analytics 4 property ID (the number in the property's settings)",
            FieldKindDef::Text,
        ),
        field(
            "ga_report_now",
            "Read the Analytics totals and top pages now (over the days above)",
            FieldKindDef::Checkbox,
        ),
        field(
            "ga_summary",
            "Analytics totals over the period",
            FieldKindDef::Textarea,
        ),
        field(
            "ga_pages",
            "Top pages by screen views",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The Google record: the connection, the saved property and period, and the last reports.
pub async fn google_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let stored = match get_option(db, GOOGLE_OPTION).await {
        Ok(Some(value)) => value,
        _ => json!({}),
    };
    let client_id = match get_option(db, crate::seo::google::CLIENT_ID_OPTION).await {
        Ok(Some(serde_json::Value::String(s))) => s,
        _ => String::new(),
    };
    let status = if crate::seo::google::connected(db).await? {
        "Connected to Google.".to_owned()
    } else {
        "Not connected.".to_owned()
    };
    let secret_saved = matches!(
        get_option(db, crate::seo::google::CLIENT_SECRET_OPTION).await,
        Ok(Some(Value::String(saved))) if !saved.is_empty()
    );
    row.insert("client_id".into(), json!(client_id));
    row.insert(
        "client_secret".into(),
        json!(if secret_saved {
            "client secret saved"
        } else {
            ""
        }),
    );
    row.insert("status".into(), json!(status));
    row.insert("connect".into(), json!(false));
    row.insert("site_url".into(), json!(ai_setting(&stored, "site_url")));
    row.insert(
        "days".into(),
        json!(
            stored
                .get("days")
                .and_then(Value::as_i64)
                .unwrap_or(28)
                .to_string()
        ),
    );
    row.insert("report_now".into(), json!(false));
    row.insert("pages".into(), json!(ai_setting(&stored, "pages")));
    row.insert(
        "inspect_url".into(),
        json!(ai_setting(&stored, "inspect_url")),
    );
    row.insert("inspect".into(), json!(false));
    row.insert("verdict".into(), json!(ai_setting(&stored, "verdict")));
    row.insert(
        "ga_property".into(),
        json!(ai_setting(&stored, "ga_property")),
    );
    row.insert("ga_report_now".into(), json!(false));
    row.insert(
        "ga_summary".into(),
        json!(ai_setting(&stored, "ga_summary")),
    );
    row.insert("ga_pages".into(), json!(ai_setting(&stored, "ga_pages")));
    Ok(())
}

/// Saves the Google record: the client id, the property and period, and the connect, report and
/// index-check actions when they are asked for.
pub async fn google_save(
    db: &Database,
    services: &SeoServices,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    let mut stored = match get_option(db, GOOGLE_OPTION).await {
        Ok(Some(value)) => value,
        _ => json!({}),
    };
    if let Some(id) = text(input, "client_id") {
        set_option(db, crate::seo::google::CLIENT_ID_OPTION, &json!(id))
            .await
            .map_err(meta_error)?;
    }
    if let Some(site) = text(input, "site_url") {
        if !site.is_empty()
            && !(site.starts_with("https://")
                || site.starts_with("http://")
                || site.starts_with("sc-domain:"))
        {
            return Ok(Err(ValidationError::with_messages([(
                "site_url",
                "The property is an address (https://example.com/) or sc-domain:example.com.",
            )])));
        }
        stored["site_url"] = json!(site);
    }
    let days = number(input, "days").unwrap_or(28).clamp(1, 90);
    stored["days"] = json!(days);
    if let Some(secret) = text(input, "client_secret").filter(|s| !s.is_empty())
        && let Err(message) =
            crate::seo::google::save_client_secret(db, &secret, &services.site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "client_secret",
            message,
        )])));
    }
    let config = crate::seo::google::config(db, &services.site_secret).await?;
    if flag(input, "connect").unwrap_or(false) {
        let redirect = crate::seo::google::redirect_uri(db, &services.admin_path).await?;
        let begun = crate::seo::google::begin(db, &redirect).await?;
        stored["connect_url"] = json!(begun.url);
    }
    let site = ai_setting(&stored, "site_url");
    if flag(input, "report_now").unwrap_or(false) {
        stored["pages"] = match crate::seo::google::search_pages(db, &config, &site, days).await {
            Ok(rows) => json!(
                rows.iter()
                    .take(50)
                    .map(|r| format!(
                        "{}: {} clicks, {} impressions, CTR {:.1}%, position {:.1}",
                        r.page,
                        r.clicks,
                        r.impressions,
                        r.ctr * 100.0,
                        r.position
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            Err(message) => json!(message),
        };
    }
    if flag(input, "inspect").unwrap_or(false) {
        let page = ai_setting(&stored, "inspect_url");
        stored["verdict"] = json!(
            match crate::seo::google::index_status(db, &config, &site, &page).await {
                Ok(verdict) => verdict,
                Err(message) => message,
            }
        );
        stored["inspect_url"] = json!(page);
    }
    let ga_property = text(input, "ga_property")
        .unwrap_or_default()
        .trim()
        .to_owned();
    stored["ga_property"] = json!(ga_property);
    if flag(input, "ga_report_now").unwrap_or(false) {
        match crate::seo::google::analytics_report(db, &config, &ga_property, days).await {
            Ok(report) => {
                stored["ga_summary"] = json!(format!(
                    "{} sessions, {} users, {} screen views",
                    report.sessions, report.users, report.page_views
                ));
                stored["ga_pages"] = json!(
                    report
                        .pages
                        .iter()
                        .take(50)
                        .map(|p| format!("{}: {} screen views", p.path, p.page_views))
                        .collect::<Vec<_>>()
                        .join("\n")
                );
            }
            Err(message) => stored["ga_summary"] = json!(message),
        }
    }
    set_option(db, GOOGLE_OPTION, &stored)
        .await
        .map_err(meta_error)?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// llms.txt

/// The fields of the llms.txt screen: the text to serve (empty for the default) and what is
/// served now.
pub fn llms_fields() -> Vec<FieldDef> {
    vec![
        field(
            "text",
            "The text of /llms.txt (leave empty for the default: the site's title, tagline and posts)",
            FieldKindDef::Textarea,
        ),
        field(
            "preview",
            "What /llms.txt serves now",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The llms.txt record: the saved text, and what the file serves now.
pub async fn llms_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    row.insert(
        "text".into(),
        json!(crate::seo::llms::saved_text(db).await?),
    );
    row.insert(
        "preview".into(),
        json!(crate::seo::llms::llms_txt(db).await?),
    );
    Ok(())
}

/// Saves the llms.txt text (line breaks as `\n`; empty goes back to the default). A text file
/// ends with a line break, so one is added when the field's trimmed text lacks it.
pub async fn llms_save(db: &Database, input: &Row) -> Result<(), Error> {
    let mut text = text(input, "text")
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    crate::seo::llms::save_text(db, &text).await
}

// ---------------------------------------------------------------------------------------------
// AI SEO

/// The option of the AI SEO screen: the provider, its model and address, and the last bulk run.
pub const AI_OPTION: &str = "mc_seo_ai";

fn ai_setting(stored: &Value, key: &str) -> String {
    stored
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The fields of the AI SEO screen.
pub fn ai_fields() -> Vec<FieldDef> {
    let providers: Vec<(String, String)> = crate::seo::ai::Provider::ALL
        .iter()
        .map(|p| (p.slug().to_owned(), p.label().to_owned()))
        .collect();
    vec![
        field("provider", "Provider", FieldKindDef::Select(providers)),
        field(
            "model",
            "Model (blank: the provider's default)",
            FieldKindDef::Text,
        ),
        field(
            "endpoint",
            "Address of the API (blank: the provider's own)",
            FieldKindDef::Url,
        ),
        field(
            "api_key",
            "API key for the chosen provider (entered here; sealed in the database, shown only by its last four)",
            FieldKindDef::Text,
        ),
        field(
            "keys",
            "Keys saved for each provider",
            FieldKindDef::Textarea,
        ),
        field(
            "post_ids",
            "Posts to fill in (their IDs, separated by spaces or commas; only the empty SEO title and description are written)",
            FieldKindDef::Textarea,
        ),
        field(
            "run",
            "Fill them in now (saving with this box ticked runs it)",
            FieldKindDef::Checkbox,
        ),
        field("result", "Last bulk fill", FieldKindDef::Text),
    ]
}

/// The AI SEO record: the provider's settings, the key status of each provider, and the last run.
pub async fn ai_read(db: &Database, site_secret: &str, row: &mut Row) -> Result<(), Error> {
    use crate::seo::ai::Provider;
    let stored = match get_option(db, AI_OPTION).await {
        Ok(Some(value)) => value,
        _ => json!({}),
    };
    let provider = Provider::parse(&ai_setting(&stored, "provider")).unwrap_or(Provider::OpenAi);
    let mut keys = Vec::new();
    for p in Provider::ALL {
        let state = match crate::seo::ai::read_key(db, p, site_secret).await {
            Ok(Some(key)) => format!("saved ({})", crate::mail_settings::masked(&key)),
            Ok(None) => "not set".to_owned(),
            Err(message) => message,
        };
        keys.push(format!("{}: {state}", p.label()));
    }
    row.insert("provider".into(), json!(provider.slug()));
    row.insert("model".into(), json!(ai_setting(&stored, "model")));
    row.insert("endpoint".into(), json!(ai_setting(&stored, "endpoint")));
    row.insert("api_key".into(), json!(""));
    row.insert("keys".into(), json!(keys.join("\n")));
    row.insert("post_ids".into(), json!(""));
    row.insert("run".into(), json!(false));
    row.insert("result".into(), json!(ai_setting(&stored, "result")));
    Ok(())
}

/// Saves the AI SEO record: the provider's settings, a new key, and a bulk fill when asked.
pub async fn ai_save(
    db: &Database,
    site_secret: &str,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    use crate::seo::ai::Provider;
    let stored = match get_option(db, AI_OPTION).await {
        Ok(Some(value)) => value,
        _ => json!({}),
    };
    let Some(provider) = text(input, "provider").as_deref().and_then(Provider::parse) else {
        return Ok(Err(ValidationError::with_messages([(
            "provider",
            "Choose a provider.",
        )])));
    };
    let model = text(input, "model").unwrap_or_else(|| ai_setting(&stored, "model"));
    let endpoint = text(input, "endpoint").unwrap_or_else(|| ai_setting(&stored, "endpoint"));
    if !endpoint.is_empty()
        && !(endpoint.starts_with("http://") || endpoint.starts_with("https://"))
    {
        return Ok(Err(ValidationError::with_messages([(
            "endpoint",
            "The address is http or https.",
        )])));
    }
    if let Some(key) = text(input, "api_key").filter(|k| !k.is_empty())
        && let Err(message) = crate::seo::ai::save_key(db, provider, &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([("api_key", message)])));
    }
    let mut result = ai_setting(&stored, "result");
    if flag(input, "run").unwrap_or(false) {
        let ids: Vec<i64> = text(input, "post_ids")
            .unwrap_or_default()
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|t| t.parse::<i64>().ok())
            .filter(|id| *id > 0)
            .collect();
        if ids.is_empty() {
            return Ok(Err(ValidationError::with_messages([(
                "post_ids",
                "Enter the IDs of the posts to fill in.",
            )])));
        }
        let key = match crate::seo::ai::read_key(db, provider, site_secret).await {
            Ok(Some(key)) => key,
            Ok(None) => {
                return Ok(Err(ValidationError::with_messages([(
                    "api_key",
                    format!("Save a key for {} first.", provider.label()),
                )])));
            }
            Err(message) => {
                return Ok(Err(ValidationError::with_messages([("api_key", message)])));
            }
        };
        let base = if endpoint.is_empty() {
            provider.default_endpoint().to_owned()
        } else {
            endpoint.clone()
        };
        let model_used = if model.is_empty() {
            provider.default_model().to_owned()
        } else {
            model.clone()
        };
        result = match crate::seo::ai::bulk_fill(db, provider, &base, &model_used, &key, &ids).await
        {
            Ok(r) => format!(
                "{} filled, {} skipped (both fields set), {} not written (see the log).",
                r.filled, r.skipped, r.failed
            ),
            Err(message) => format!("The fill did not run: {message}"),
        };
    }
    let saved = json!({
        "provider": provider.slug(),
        "model": model,
        "endpoint": endpoint,
        "result": result,
    });
    set_option(db, AI_OPTION, &saved)
        .await
        .map_err(meta_error)?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// PageSpeed

/// The fields of the PageSpeed screen: the API key (entered, never shown: the screen shows the
/// last four characters of the saved one), the endpoint, a test of one page, and the tests.
pub fn pagespeed_fields() -> Vec<FieldDef> {
    vec![
        field(
            "api_key",
            "Google API key (leave blank to keep the saved one; sealed in the database)",
            FieldKindDef::Text,
        ),
        field(
            "endpoint",
            "PageSpeed Insights endpoint (runPagespeed)",
            FieldKindDef::Url,
        ),
        field("url", "Page to test (an address)", FieldKindDef::Url),
        field(
            "strategy",
            "Device",
            FieldKindDef::Select(vec![
                ("mobile".to_owned(), "Mobile".to_owned()),
                ("desktop".to_owned(), "Desktop".to_owned()),
            ]),
        ),
        field(
            "run",
            "Test the page now (saving with this box ticked runs it)",
            FieldKindDef::Checkbox,
        ),
        field(
            "retest",
            "Test the pages below every day (mobile, with the saved key)",
            FieldKindDef::Checkbox,
        ),
        field(
            "retest_urls",
            "Pages to test every day (one address per line, at most 10)",
            FieldKindDef::Textarea,
        ),
        field(
            "report",
            "Tests, newest first: page, device, performance score, lab LCP, CLS and TBT, and the field data",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The PageSpeed record: the endpoint, the key's status, and the tests.
pub async fn pagespeed_read(db: &Database, site_secret: &str, row: &mut Row) -> Result<(), Error> {
    let settings = crate::seo::pagespeed::Settings::load(db).await?;
    let key_line = match crate::seo::pagespeed::read_key(db, site_secret).await {
        Ok(Some(key)) => format!("Saved key: {}", crate::mail_settings::masked(&key)),
        Ok(None) => "No key saved.".to_owned(),
        Err(message) => message,
    };
    let report = crate::seo::pagespeed::list(db, 20)
        .await?
        .iter()
        .map(|r| {
            let field = match &r.field {
                Some(f) => format!(
                    "; field data: LCP {} ms, CLS {:.3}, INP {} ms, {}",
                    f.lcp_ms,
                    f.cls_milli as f64 / 1000.0,
                    f.inp_ms,
                    f.category
                ),
                None => String::new(),
            };
            format!(
                "{} ({}): {} performance, lab LCP {} ms, CLS {:.3}, TBT {} ms ({}){}",
                r.url,
                r.strategy,
                r.performance,
                r.lcp_ms,
                r.cls_milli as f64 / 1000.0,
                r.tbt_ms,
                r.checked_at,
                field
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    row.insert("api_key".into(), json!(""));
    row.insert("endpoint".into(), json!(settings.endpoint));
    row.insert("url".into(), json!(""));
    row.insert("strategy".into(), json!("mobile"));
    row.insert("run".into(), json!(false));
    row.insert("retest".into(), json!(settings.retest));
    row.insert("retest_urls".into(), json!(settings.urls.join("\n")));
    row.insert("report".into(), json!(format!("{key_line}\n{report}")));
    Ok(())
}

/// Saves the PageSpeed record. A key is sealed with the site secret; a ticked "run" box tests the
/// page.
pub async fn pagespeed_save(
    db: &Database,
    site_secret: &str,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    if let Some(key) = text(input, "api_key").filter(|k| !k.is_empty())
        && let Err(message) = crate::seo::pagespeed::save_key(db, &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([("api_key", message)])));
    }
    let mut settings = crate::seo::pagespeed::Settings::load(db).await?;
    if input.contains_key("retest_urls") || input.contains_key("retest") {
        let urls: Vec<String> = text(input, "retest_urls")
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        if urls.len() > crate::seo::pagespeed::MAX_RETEST_URLS
            || urls
                .iter()
                .any(|u| !(u.starts_with("http://") || u.starts_with("https://")))
        {
            return Ok(Err(ValidationError::with_messages([(
                "retest_urls",
                "Enter at most 10 http or https addresses, one per line.",
            )])));
        }
        settings.urls = urls;
        settings.retest = flag(input, "retest").unwrap_or(false);
        crate::seo::pagespeed::save_settings(db, &settings).await?;
    }
    if let Some(endpoint) = text(input, "endpoint").filter(|e| !e.is_empty()) {
        if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
            return Ok(Err(ValidationError::with_messages([(
                "endpoint",
                "The endpoint is an http or https address.",
            )])));
        }
        settings.endpoint = endpoint;
        settings.save(db).await?;
    }
    if flag(input, "run").unwrap_or(false) {
        let Some(page) = text(input, "url").filter(|u| !u.is_empty()) else {
            return Ok(Err(ValidationError::with_messages([(
                "url",
                "Enter the page to test.",
            )])));
        };
        let strategy = text(input, "strategy")
            .and_then(|s| crate::seo::pagespeed::Strategy::parse(&s))
            .unwrap_or(crate::seo::pagespeed::Strategy::Mobile);
        let key = match crate::seo::pagespeed::read_key(db, site_secret).await {
            Ok(key) => key,
            Err(message) => {
                return Ok(Err(ValidationError::with_messages([("api_key", message)])));
            }
        };
        if let Err(message) =
            crate::seo::pagespeed::run_report(db, &settings.endpoint, key, &page, strategy).await
        {
            return Ok(Err(ValidationError::with_messages([("url", message)])));
        }
    }
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Broken links

/// The fields of the Broken links screen: the scheduled check, a button to run one batch now,
/// and the links that failed.
pub fn broken_links_fields() -> Vec<FieldDef> {
    let mut batch = field("batch", "Posts per batch (1 to 200)", FieldKindDef::Number);
    batch.required = true;
    vec![
        field(
            "enabled",
            "Check the links of the posts every hour (a batch of posts each time)",
            FieldKindDef::Checkbox,
        ),
        batch,
        field(
            "run_now",
            "Check every post now, in the background (saving with this box ticked starts it)",
            FieldKindDef::Checkbox,
        ),
        field("run_progress", "Last full check", FieldKindDef::Text),
        field(
            "report",
            "Broken links: post, address, status and reason",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The Broken links record: the settings and the report.
pub async fn broken_links_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let settings = crate::seo::broken_links::Settings::load(db).await?;
    let report = crate::seo::broken_links::list(db)
        .await?
        .iter()
        .map(|b| {
            let status = if b.status == 0 {
                "no answer".to_owned()
            } else {
                b.status.to_string()
            };
            format!("post {}: {} ({}): {}", b.post_id, b.url, status, b.message)
        })
        .collect::<Vec<_>>()
        .join("\n");
    row.insert("enabled".into(), json!(settings.enabled));
    row.insert("batch".into(), json!(settings.batch.to_string()));
    let progress = match crate::seo::broken_links::progress(db).await? {
        Some(p) if p.running => format!(
            "Running: {} posts, {} addresses checked, {} broken so far.",
            p.posts, p.links, p.broken
        ),
        Some(p) => format!(
            "Done: {} posts, {} addresses checked, {} broken.",
            p.posts, p.links, p.broken
        ),
        None => "No full check has run.".to_owned(),
    };
    row.insert("run_now".into(), json!(false));
    row.insert("run_progress".into(), json!(progress));
    row.insert("report".into(), json!(report));
    Ok(())
}

/// Saves the Broken links record; a ticked "run now" box runs one batch.
pub async fn broken_links_save(
    db: &Database,
    shared: Option<&std::sync::Arc<Database>>,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    let mut settings = crate::seo::broken_links::Settings::load(db).await?;
    if let Some(batch) = number(input, "batch") {
        if !(1..=i64::try_from(crate::seo::broken_links::MAX_BATCH).unwrap_or(200)).contains(&batch)
        {
            return Ok(Err(ValidationError::with_messages([(
                "batch",
                "Enter a number from 1 to 200.",
            )])));
        }
        settings.batch = usize::try_from(batch).unwrap_or(crate::seo::broken_links::DEFAULT_BATCH);
    }
    settings.enabled = flag(input, "enabled").unwrap_or(false);
    settings.save(db).await?;
    if flag(input, "run_now").unwrap_or(false) {
        match shared {
            Some(shared) => {
                let checker = std::sync::Arc::new(crate::seo::broken_links::HttpCheck::new());
                crate::seo::broken_links::start_background(
                    std::sync::Arc::clone(shared),
                    checker,
                    settings.batch,
                )
                .await?;
            }
            None => {
                return Ok(Err(ValidationError::with_messages([(
                    "run_now",
                    "Background checks are not available here.",
                )])));
            }
        }
    }
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Site audit

/// The option of the Site audit screen; its records are the scans, kept in their own tables.
pub const SITE_AUDIT_OPTION: &str = "mc_seo_site_audit";

/// The fields of the Site audit screen: a scan run in steps by the scheduler, the progress, a
/// fix for one post's images, the history, the latest scan's problems and their CSV.
pub fn site_audit_fields() -> Vec<FieldDef> {
    let mut fix_post = field(
        "fix_post",
        "Post whose images get an alt text (its ID)",
        FieldKindDef::Number,
    );
    fix_post.required = false;
    vec![
        field(
            "run",
            "Start a scan (it runs in steps on the scheduler, a minute apart)",
            FieldKindDef::Checkbox,
        ),
        field("progress", "Scan progress", FieldKindDef::Text),
        fix_post,
        field(
            "fix",
            "Fill in the missing alt text of that post's images from their file names",
            FieldKindDef::Checkbox,
        ),
        field("history", "Scans, newest first", FieldKindDef::Textarea),
        field(
            "findings",
            "Problems in the latest scan: page, kind and message",
            FieldKindDef::Textarea,
        ),
        field(
            "alert_email",
            "Alert email: who is mailed the new SEO problems (empty: no alerts)",
            FieldKindDef::Text,
        ),
        field(
            "new_problems",
            "New since the previous scan: problems the latest scan found that the scan before did not",
            FieldKindDef::Textarea,
        ),
        field(
            "export",
            "Export: the latest scan's problems as CSV",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The Site audit record: the history and the latest scan's problems.
pub async fn site_audit_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let scans = crate::seo::audit::history(db, 20).await?;
    let history = scans
        .iter()
        .map(|s| {
            format!(
                "{}: {} pages, {} issues, score {}",
                s.started_at, s.pages, s.issues, s.score
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let findings = match scans.first() {
        Some(latest) => crate::seo::audit::findings(db, latest.id)
            .await?
            .iter()
            .map(|f| format!("{}: {}: {}", f.title, f.kind, f.message))
            .collect::<Vec<_>>()
            .join("\n"),
        None => String::new(),
    };
    let progress = match crate::seo::audit::running(db).await? {
        Some(p) => format!("Running: {} pages checked so far.", p.pages),
        None => "No scan runs.".to_owned(),
    };
    let export = match scans.first() {
        Some(latest) => crate::seo::audit::csv(&crate::seo::audit::findings(db, latest.id).await?),
        None => String::new(),
    };
    row.insert("run".into(), json!(false));
    row.insert("progress".into(), json!(progress));
    row.insert("fix_post".into(), json!(""));
    row.insert("fix".into(), json!(false));
    row.insert("history".into(), json!(history));
    let new_problems = match scans.first() {
        Some(latest) => match crate::seo::audit::new_since_previous(db, latest.id).await? {
            None => "No earlier scan to compare with.".to_owned(),
            Some(new) if new.is_empty() => "No new problems since the previous scan.".to_owned(),
            Some(new) => new
                .iter()
                .map(|f| format!("{}: {}: {}", f.title, f.kind, f.message))
                .collect::<Vec<_>>()
                .join("\n"),
        },
        None => String::new(),
    };
    row.insert("findings".into(), json!(findings));
    row.insert(
        "alert_email".into(),
        json!(crate::seo::alerts::recipient(db).await?.unwrap_or_default()),
    );
    row.insert("new_problems".into(), json!(new_problems));
    row.insert("export".into(), json!(export));
    Ok(())
}

/// Saves the Site audit record: a ticked "run" box starts a scan, which the scheduler runs in
/// steps; a ticked "fix" box with a post fills in its images' alt texts.
pub async fn site_audit_save(
    db: &Database,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    if let Some(email) = text(input, "alert_email")
        && let Err(message) = crate::seo::alerts::save_recipient(db, &email).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "alert_email",
            message,
        )])));
    }
    if flag(input, "run").unwrap_or(false) {
        crate::seo::audit::start(db).await?;
    }
    if flag(input, "fix").unwrap_or(false) {
        match number(input, "fix_post") {
            Some(post) if post > 0 => {
                crate::seo::audit::fix_alt(db, post).await?;
            }
            _ => {
                return Ok(Err(ValidationError::with_messages([(
                    "fix_post",
                    "Enter the ID of the post whose images to fix.",
                )])));
            }
        }
    }
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Internal links

/// The option that holds the ID of the post whose suggestions the screen lists (0: none).
pub const INTERNAL_LINKS_OPTION: &str = "mc_seo_internal_links_post";

/// The suggestions the screen lists at most.
const SHOWN_SUGGESTIONS: usize = 20;

/// The fields of the Internal links screen: the post to check, and its suggestions.
pub fn internal_links_fields() -> Vec<FieldDef> {
    vec![
        field(
            "post_id",
            "Post to check (its ID; blank for none)",
            FieldKindDef::Number,
        ),
        field(
            "suggestions",
            "Posts it mentions by title and does not link to yet",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The Internal links record: the saved post and its suggestions, one line each.
pub async fn internal_links_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let post_id = match get_option(db, INTERNAL_LINKS_OPTION).await {
        Ok(value) => value.and_then(|v| v.as_i64()).unwrap_or(0),
        Err(MetaError::InvalidJson(_)) => 0,
        Err(MetaError::Database(e)) => return Err(e),
    };
    let lines = if post_id > 0 {
        crate::seo::internal_links::suggestions(db, post_id, SHOWN_SUGGESTIONS)
            .await?
            .iter()
            .map(|s| format!("{} ({} mentions): {}", s.title, s.mentions, s.url))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    row.insert(
        "post_id".into(),
        json!(if post_id > 0 {
            post_id.to_string()
        } else {
            String::new()
        }),
    );
    row.insert("suggestions".into(), json!(lines));
    Ok(())
}

/// Saves the post the Internal links screen checks. A blank field saves none.
pub async fn internal_links_save(
    db: &Database,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    let Some(value) = text(input, "post_id") else {
        return Ok(Ok(()));
    };
    let id = if value.is_empty() {
        0
    } else {
        match value.parse::<i64>() {
            Ok(id) if id >= 0 => id,
            _ => {
                return Ok(Err(ValidationError::with_messages([(
                    "post_id",
                    "Enter the ID of a post, or leave it blank.",
                )])));
            }
        }
    };
    set_option(db, INTERNAL_LINKS_OPTION, &json!(id))
        .await
        .map_err(meta_error)?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// Feeds

/// The fields of the RSS feeds screen. `posts_per_rss` and `rss_use_excerpt` are WordPress's
/// Settings > Reading options: this screen reads and writes the same two.
pub fn feeds_fields() -> Vec<FieldDef> {
    let mut count = field(
        "posts_per_rss",
        "Syndication feeds show the most recent (items)",
        FieldKindDef::Number,
    );
    count.required = true;
    vec![
        count,
        field(
            "rss_use_excerpt",
            "For each post in a feed, include",
            FieldKindDef::Radio(vec![
                ("0".to_owned(), "Full text".to_owned()),
                ("1".to_owned(), "Excerpt".to_owned()),
            ]),
        ),
        field(
            "links",
            "Print the feed link tags (RSS 2.0, comments, Atom and RDF) in the page head",
            FieldKindDef::Checkbox,
        ),
        field(
            "item_before",
            "HTML before the text of each item (every format)",
            FieldKindDef::Textarea,
        ),
        field(
            "item_after",
            "HTML after the text of each item (every format)",
            FieldKindDef::Textarea,
        ),
    ]
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() != Some(0),
        Value::String(s) => !matches!(s.as_str(), "" | "0"),
        _ => false,
    }
}

/// The RSS feeds record.
pub async fn feeds_read(db: &Database, row: &mut Row) -> Result<(), Error> {
    let option = |name: &'static str| async move {
        match get_option(db, name).await {
            Ok(value) => Ok(value),
            Err(MetaError::InvalidJson(_)) => Ok(None),
            Err(MetaError::Database(e)) => Err(e),
        }
    };
    let count = option("posts_per_rss")
        .await?
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .filter(|n| *n > 0)
        .unwrap_or(10);
    let excerpt = option("rss_use_excerpt").await?.is_some_and(|v| truthy(&v));
    row.insert("posts_per_rss".into(), json!(count.to_string()));
    row.insert(
        "rss_use_excerpt".into(),
        json!(if excerpt { "1" } else { "0" }),
    );
    let item_text = feeds::Settings::load(db).await?;
    row.insert("links".into(), json!(item_text.links));
    row.insert("item_before".into(), json!(item_text.before));
    row.insert("item_after".into(), json!(item_text.after));
    Ok(())
}

/// Saves the RSS feeds record.
pub async fn feeds_save(db: &Database, input: &Row) -> Result<Result<(), ValidationError>, Error> {
    let count = number(input, "posts_per_rss");
    if input.contains_key("posts_per_rss") && count.is_none_or(|n| n < 1) {
        return Ok(Err(ValidationError::with_messages([(
            "posts_per_rss",
            "Enter a whole number of at least 1.",
        )])));
    }
    if let Some(count) = count {
        let count = count.clamp(1, crate::front::MAX_POSTS_PER_PAGE);
        set_option(db, "posts_per_rss", &json!(count))
            .await
            .map_err(meta_error)?;
    }
    if let Some(choice) = number(input, "rss_use_excerpt") {
        set_option(db, "rss_use_excerpt", &json!(i64::from(choice != 0)))
            .await
            .map_err(meta_error)?;
    }
    let current = feeds::Settings::load(db).await?;
    let settings = feeds::Settings {
        links: flag(input, "links").unwrap_or(false),
        before: input
            .get("item_before")
            .and_then(Value::as_str)
            .map_or(current.before, str::to_owned),
        after: input
            .get("item_after")
            .and_then(Value::as_str)
            .map_or(current.after, str::to_owned),
    };
    let problems = settings.problems();
    if !problems.is_empty() {
        return Ok(Err(ValidationError::with_messages(problems)));
    }
    settings.save(db).await?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// PRO licence

/// The fields of the PRO licence screen: the key (entered, never shown: the screen shows its last
/// four characters), the licence endpoint, a check of the key now, and the status and notices.
pub fn licence_fields() -> Vec<FieldDef> {
    vec![
        field(
            "api_key",
            "Licence key (leave blank to keep the saved one; sealed in the database)",
            FieldKindDef::Text,
        ),
        field(
            "endpoint",
            "Licence endpoint (the server that checks the key)",
            FieldKindDef::Url,
        ),
        field(
            "check",
            "Check the key now (saving with this box ticked checks it)",
            FieldKindDef::Checkbox,
        ),
        field(
            "notices",
            "Status and notices (the Insights features are locked unless the licence is valid)",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The licence record: the endpoint, the key's status, and the notices.
pub async fn licence_read(db: &Database, site_secret: &str, row: &mut Row) -> Result<(), Error> {
    let settings = crate::seo::licence::load_settings(db).await?;
    let key = crate::seo::licence::read_key(db, site_secret).await;
    let has_key = matches!(key, Ok(Some(_)));
    let key_line = match key {
        Ok(Some(key)) => format!("Saved key: {}", crate::mail_settings::masked(&key)),
        Ok(None) => "No key saved.".to_owned(),
        Err(message) => message,
    };
    let today = chrono::Utc::now().date_naive();
    let checked = match &settings.checked_at {
        Some(when) => format!("Last checked: {when} (UTC)."),
        None => "Never checked.".to_owned(),
    };
    let notices = crate::seo::licence::notices(&settings, has_key, today);
    row.insert("api_key".into(), json!(""));
    row.insert("endpoint".into(), json!(settings.endpoint));
    row.insert("check".into(), json!(false));
    row.insert(
        "notices".into(),
        json!(format!("{key_line}\n{checked}\n{}", notices.join("\n"))),
    );
    Ok(())
}

/// Saves the licence record: a key is sealed with the site secret, the endpoint is stored, and a
/// ticked "check" box checks the key now.
pub async fn licence_save(
    db: &Database,
    site_secret: &str,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    if let Some(key) = text(input, "api_key").filter(|k| !k.is_empty())
        && let Err(message) = crate::seo::licence::save_key(db, &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([("api_key", message)])));
    }
    let mut settings = crate::seo::licence::load_settings(db).await?;
    if let Some(endpoint) = text(input, "endpoint")
        && endpoint != settings.endpoint
    {
        if !endpoint.is_empty()
            && !(endpoint.starts_with("http://") || endpoint.starts_with("https://"))
        {
            return Ok(Err(ValidationError::with_messages([(
                "endpoint",
                "The licence endpoint is an http or https address.",
            )])));
        }
        settings.endpoint = endpoint;
        crate::seo::licence::save_settings(db, &settings).await?;
    }
    if flag(input, "check").unwrap_or(false) {
        let site = crate::seo::licence::site_address(db).await;
        let today = chrono::Utc::now().date_naive();
        if let Err(message) = crate::seo::licence::check(db, site_secret, &site, today).await {
            return Ok(Err(ValidationError::with_messages([("check", message)])));
        }
    }
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------------------------
// SEOPress Insights

/// The fields of the Insights screen: the keyword rank tracker's site, location and keywords, a
/// check now, the provider endpoint and key, and the positions and their CSV export.
pub fn insights_fields() -> Vec<FieldDef> {
    let locations = crate::seo::insights::LOCATIONS
        .iter()
        .map(|(code, name)| ((*code).to_owned(), (*name).to_owned()))
        .collect();
    vec![
        field(
            "domain",
            "Site domain (a subdomain counts; no scheme or path)",
            FieldKindDef::Text,
        ),
        field(
            "location",
            "Google location",
            FieldKindDef::Select(locations),
        ),
        field(
            "keywords",
            "Keywords (one per line, at most 50)",
            FieldKindDef::Textarea,
        ),
        field(
            "run",
            "Check the keywords now (saving with this box ticked runs one check)",
            FieldKindDef::Checkbox,
        ),
        field("rank_endpoint", "Rank provider endpoint", FieldKindDef::Url),
        field(
            "rank_key",
            "Rank provider key (leave blank to keep the saved one; sealed in the database)",
            FieldKindDef::Text,
        ),
        field(
            "competitors",
            "Competitor domains (one per line, at most 10; ranked from the same results)",
            FieldKindDef::Textarea,
        ),
        field(
            "competitors_report",
            "Competitors: each keyword's latest position",
            FieldKindDef::Textarea,
        ),
        field(
            "backlinks_endpoint",
            "Backlink provider endpoint",
            FieldKindDef::Url,
        ),
        field(
            "backlinks_key",
            "Backlink provider key (leave blank to keep the saved one; sealed in the database)",
            FieldKindDef::Text,
        ),
        field(
            "backlinks_run",
            "Check the backlinks now (saving with this box ticked runs one check; a check runs weekly)",
            FieldKindDef::Checkbox,
        ),
        field(
            "backlinks_report",
            "Backlinks: the last two checks",
            FieldKindDef::Textarea,
        ),
        field(
            "trends_endpoint",
            "Google Trends provider endpoint (a series per keyword, checked daily)",
            FieldKindDef::Url,
        ),
        field(
            "trends_key",
            "Google Trends provider key (leave blank to keep the saved one; sealed in the database)",
            FieldKindDef::Text,
        ),
        field(
            "trends_report",
            "Google Trends: the latest value per keyword (0 to 100)",
            FieldKindDef::Textarea,
        ),
        field(
            "alert_email",
            "Alert recipient (a rank drop of 5 places or more, or a keyword out of the top 100; empty turns the mail off)",
            FieldKindDef::Text,
        ),
        field(
            "slack_key",
            "Slack webhook URL (leave blank to keep the saved one; sealed in the database; drops are posted to it)",
            FieldKindDef::Text,
        ),
        field(
            "report",
            "Positions: each keyword's last two checks",
            FieldKindDef::Textarea,
        ),
        field(
            "export",
            "CSV export of the latest positions",
            FieldKindDef::Textarea,
        ),
    ]
}

/// The Insights record: the settings, the key's status, the positions, and the export. While the
/// licence is not valid, the report starts with the locked notice.
pub async fn insights_read(db: &Database, site_secret: &str, row: &mut Row) -> Result<(), Error> {
    use crate::seo::insights;
    let settings = insights::load_settings(db).await?;
    let today = chrono::Utc::now().date_naive();
    let mut lines = Vec::new();
    if !crate::seo::licence::unlocked(db, today).await? {
        lines.push(insights::LOCKED.to_owned());
    }
    lines.push(match insights::read_key(db, "rank", site_secret).await {
        Ok(Some(key)) => format!(
            "Saved rank provider key: {}",
            crate::mail_settings::masked(&key)
        ),
        Ok(None) => "No rank provider key saved.".to_owned(),
        Err(message) => message,
    });
    for keyword in &settings.keywords {
        lines.push(
            match insights::history(db, keyword, &settings.location)
                .await?
                .first()
            {
                Some((0, _, when)) => format!(
                    "{keyword}: not in the top {} (checked {when})",
                    insights::RESULTS
                ),
                Some((position, url, when)) => {
                    format!("{keyword}: position {position} at {url} (checked {when})")
                }
                None => format!("{keyword}: not checked yet"),
            },
        );
    }
    row.insert("domain".into(), json!(settings.domain));
    row.insert("location".into(), json!(settings.location));
    row.insert("keywords".into(), json!(settings.keywords.join("\n")));
    row.insert("run".into(), json!(false));
    row.insert("rank_endpoint".into(), json!(settings.rank_endpoint));
    row.insert("rank_key".into(), json!(""));
    row.insert("report".into(), json!(lines.join("\n")));
    row.insert(
        "export".into(),
        json!(insights::latest_csv(db, &settings).await?),
    );
    let mut competitor_lines = Vec::new();
    for competitor in &settings.competitors {
        for keyword in &settings.keywords {
            let line =
                match insights::competitor_position(db, competitor, keyword, &settings.location)
                    .await?
                {
                    Some(0) => format!(
                        "{competitor} for {keyword}: not in the top {}",
                        insights::RESULTS
                    ),
                    Some(position) => format!("{competitor} for {keyword}: position {position}"),
                    None => format!("{competitor} for {keyword}: not checked yet"),
                };
            competitor_lines.push(line);
        }
    }
    let mut backlink_lines = Vec::new();
    for (backlinks, referring, when) in insights::backlink_history(db, &settings.domain).await? {
        backlink_lines.push(format!(
            "{backlinks} backlinks from {referring} referring domains (checked {when})"
        ));
    }
    row.insert("competitors".into(), json!(settings.competitors.join("\n")));
    row.insert(
        "competitors_report".into(),
        json!(competitor_lines.join("\n")),
    );
    row.insert(
        "backlinks_endpoint".into(),
        json!(settings.backlinks_endpoint),
    );
    row.insert("backlinks_key".into(), json!(""));
    row.insert("backlinks_run".into(), json!(false));
    row.insert("backlinks_report".into(), json!(backlink_lines.join("\n")));
    let mut trend_lines = Vec::new();
    for keyword in &settings.keywords {
        trend_lines.push(
            match insights::latest_trend(db, keyword, &settings.location).await? {
                Some(value) => format!("{keyword}: {value}"),
                None => format!("{keyword}: not checked yet"),
            },
        );
    }
    row.insert("trends_endpoint".into(), json!(settings.trends_endpoint));
    row.insert("trends_key".into(), json!(""));
    row.insert("alert_email".into(), json!(settings.alert_email));
    row.insert("slack_key".into(), json!(""));
    row.insert("trends_report".into(), json!(trend_lines.join("\n")));
    Ok(())
}

/// Saves the Insights record, when the licence is valid. A ticked "run" box checks the keywords
/// now. A key is sealed with the site secret.
pub async fn insights_save(
    db: &Database,
    site_secret: &str,
    input: &Row,
) -> Result<Result<(), ValidationError>, Error> {
    use crate::seo::insights;
    let today = chrono::Utc::now().date_naive();
    if !crate::seo::licence::unlocked(db, today).await? {
        return Ok(Err(ValidationError::with_messages([(
            "domain",
            insights::LOCKED,
        )])));
    }
    if let Some(key) = text(input, "rank_key").filter(|k| !k.is_empty())
        && let Err(message) = insights::save_key(db, "rank", &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([("rank_key", message)])));
    }
    let domain = text(input, "domain")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if domain.contains(['/', ':', ' ']) {
        return Ok(Err(ValidationError::with_messages([(
            "domain",
            "Enter the domain only, such as example.com.",
        )])));
    }
    let location = text(input, "location")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let location = if location.is_empty() {
        insights::Settings::default().location
    } else {
        location
    };
    if insights::location_name(&location).is_none() {
        return Ok(Err(ValidationError::with_messages([(
            "location",
            "Choose one of the listed locations.",
        )])));
    }
    let keywords = match insights::parse_keywords(&text(input, "keywords").unwrap_or_default()) {
        Ok(keywords) => keywords,
        Err(message) => {
            return Ok(Err(ValidationError::with_messages([("keywords", message)])));
        }
    };
    let rank_endpoint = text(input, "rank_endpoint")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !rank_endpoint.is_empty()
        && !(rank_endpoint.starts_with("http://") || rank_endpoint.starts_with("https://"))
    {
        return Ok(Err(ValidationError::with_messages([(
            "rank_endpoint",
            "The rank provider endpoint is an http or https address.",
        )])));
    }
    if let Some(key) = text(input, "slack_key").filter(|k| !k.is_empty())
        && let Err(message) = insights::save_key(db, "slack", &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "slack_key",
            message,
        )])));
    }
    let alert_email = text(input, "alert_email")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !alert_email.is_empty() && !crate::content::is_email(&alert_email) {
        return Ok(Err(ValidationError::with_messages([(
            "alert_email",
            "The alert recipient is an email address.",
        )])));
    }
    if let Some(key) = text(input, "trends_key").filter(|k| !k.is_empty())
        && let Err(message) = insights::save_key(db, "trends", &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "trends_key",
            message,
        )])));
    }
    let trends_endpoint = text(input, "trends_endpoint")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !trends_endpoint.is_empty()
        && !(trends_endpoint.starts_with("http://") || trends_endpoint.starts_with("https://"))
    {
        return Ok(Err(ValidationError::with_messages([(
            "trends_endpoint",
            "The Google Trends provider endpoint is an http or https address.",
        )])));
    }
    if let Some(key) = text(input, "backlinks_key").filter(|k| !k.is_empty())
        && let Err(message) = insights::save_key(db, "backlinks", &key, site_secret).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "backlinks_key",
            message,
        )])));
    }
    let competitors = match insights::parse_domains(&text(input, "competitors").unwrap_or_default())
    {
        Ok(competitors) => competitors,
        Err(message) => {
            return Ok(Err(ValidationError::with_messages([(
                "competitors",
                message,
            )])));
        }
    };
    let backlinks_endpoint = text(input, "backlinks_endpoint")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !backlinks_endpoint.is_empty()
        && !(backlinks_endpoint.starts_with("http://")
            || backlinks_endpoint.starts_with("https://"))
    {
        return Ok(Err(ValidationError::with_messages([(
            "backlinks_endpoint",
            "The backlink provider endpoint is an http or https address.",
        )])));
    }
    let settings = insights::Settings {
        domain,
        location,
        keywords,
        rank_endpoint,
        competitors,
        backlinks_endpoint,
        trends_endpoint,
        alert_email,
    };
    insights::save_settings(db, &settings).await?;
    if flag(input, "run").unwrap_or(false)
        && let Err(message) = insights::run_ranks(db, site_secret, today).await
    {
        return Ok(Err(ValidationError::with_messages([("run", message)])));
    }
    if flag(input, "backlinks_run").unwrap_or(false)
        && let Err(message) = insights::run_backlinks(db, site_secret, today).await
    {
        return Ok(Err(ValidationError::with_messages([(
            "backlinks_run",
            message,
        )])));
    }
    Ok(Ok(()))
}
