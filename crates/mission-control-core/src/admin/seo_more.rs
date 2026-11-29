//! The SEO screens that keep their records in tables or have their own logic: Redirects (a list
//! of rules, SEOPress PRO's Redirections) and Redirect tools (the URL tester and the CSV import
//! and export). `seo.rs` registers them with the other SEO screens and routes their records here.
//!
//! The Redirects screen is Ignite's list, form and delete over the `redirects` table
//! ([`RedirectsData`]); the tools screen is one record like the other settings screens, whose
//! saves run an import and whose form shows the tester's answer and the export.

use ignite_core::{
    ActingUser, ColumnDef, Direction, FieldDef, FieldKindDef, ListQuery, Page, Row, RuntimeData,
    RuntimeFuture, ValidationError,
};
use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::managers::{flag, text};
use super::settings::refused_save;
use crate::content::{MetaError, get_option, set_option};
use crate::seo::redirects::{self, Listing, MatchType, NewRedirect, Redirect};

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

/// The fields of the redirect tools screen.
pub fn tools_fields() -> Vec<FieldDef> {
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
        field("import_result", "Last import", FieldKindDef::Textarea),
        field(
            "export_csv",
            "Export: every redirect as CSV",
            FieldKindDef::Textarea,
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
/// report and the export.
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
    row.insert(
        "import_result".into(),
        json!(stored["import_result"].as_str().unwrap_or_default()),
    );
    row.insert(
        "export_csv".into(),
        json!(redirects::to_csv(&redirects::all(db).await?)),
    );
    Ok(())
}

/// Saves the redirect tools record: remembers the address, and imports the pasted rows.
pub async fn tools_save(db: &Database, input: &Row) -> Result<(), Error> {
    let mut stored = tools_stored(db).await?;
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
    set_option(db, TOOLS_OPTION, &stored)
        .await
        .map_err(meta_error)
}
