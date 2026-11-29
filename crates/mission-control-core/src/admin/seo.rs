//! The SEO screens (SEOPress PRO's features 10 to 12), listed under one SEO entry in the sidebar:
//! Automatic schemas, Breadcrumbs and Local SEO. Each is an Ignite runtime resource that holds
//! one record (id [`SEO_RECORD`]), as a settings screen does: its fields are one option's
//! structured value, read and written as a whole. Nothing here needs Rocket: the `mission-control`
//! crate registers the resources ([`register_seo_resources`]), answers each list address with a
//! redirect to the record's edit form, refuses New and Delete, and checks
//! [`authorize_seo_screen`] before Ignite's routes run.
//!
//! The screens need `manage_options`, as SEOPress's settings do. The SEO entry is label-only
//! (as Settings and Appearance are) and opens its first screen.

use std::sync::Arc;

use ignite_core::{
    ActingUser, ColumnDef, FieldDef, FieldKindDef, FormLayout, Group, ListQuery, Page, Row,
    RuntimeData, RuntimeError, RuntimeFuture, RuntimeResource, Section, ValidationError,
};
use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::navigation;
use super::posts::{PostScreen, Refusal};
use super::settings::refused_save;
use crate::content::{MetaError, get_option, set_option};
use crate::seo::auto::{RULES_OPTION, Rule};
use crate::seo::schema::schema_fields;
use crate::types::Registry;
use crate::users::{UserCaps, can};

/// The id of the one record a SEO screen edits: `<mount>/<screen>/1/edit`.
pub const SEO_RECORD: i64 = 1;

/// The capability every SEO screen needs.
const MANAGE_OPTIONS: &str = "manage_options";

/// One of the SEO screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeoScreen {
    /// The rules of the automatic schemas.
    Schemas,
}

impl SeoScreen {
    /// Every screen, in the order of the SEO menu.
    pub const ALL: [Self; 1] = [Self::Schemas];

    /// The resource's slug.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Schemas => "seo-schemas",
        }
    }

    /// The screen with `slug`.
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|screen| screen.slug() == slug)
    }

    /// The heading of the screen.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Schemas => "Automatic schemas",
        }
    }

    /// The option the screen's record is.
    pub const fn option(self) -> &'static str {
        match self {
            Self::Schemas => RULES_OPTION,
        }
    }

    /// The Ignite name of the screen's one field.
    const fn field(self) -> &'static str {
        match self {
            Self::Schemas => "rules",
        }
    }
}

/// Why `user` may not make the request `request` on the SEO screen: the capability, and only the
/// record's list address (a redirect), edit form and save exist; New, create and Delete are
/// an unknown admin page.
pub fn authorize_seo_screen(user: &UserCaps, request: PostScreen) -> Option<Refusal> {
    if !can(user, MANAGE_OPTIONS, None) {
        return Some(Refusal::ManageOptions);
    }
    match request {
        PostScreen::New | PostScreen::Create | PostScreen::Delete(_) => Some(Refusal::NoSuchPage),
        _ => None,
    }
}

fn field(name: &str, label: &str, kind: FieldKindDef) -> FieldDef {
    FieldDef {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required: false,
    }
}

fn choices(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(v, l)| ((*v).to_owned(), (*l).to_owned()))
        .collect()
}

/// The fields of `screen`.
pub fn seo_fields(screen: SeoScreen) -> Vec<FieldDef> {
    match screen {
        SeoScreen::Schemas => {
            let condition = vec![
                field(
                    "param",
                    "When",
                    FieldKindDef::Select(choices(&[
                        ("post_type", "Post type"),
                        ("taxonomy", "Taxonomy"),
                        ("term", "Term (taxonomy:slug)"),
                        ("post", "Post (ID)"),
                    ])),
                ),
                field(
                    "operator",
                    "Is",
                    FieldKindDef::Select(choices(&[
                        ("is", "equal to"),
                        ("is_not", "not equal to"),
                    ])),
                ),
                field("value", "Value", FieldKindDef::Text),
            ];
            let groups = vec![field(
                "rules",
                "All of these (and)",
                FieldKindDef::Repeater(condition),
            )];
            let schemas = schema_fields()
                .into_iter()
                .next()
                .map(|f| f.kind)
                .unwrap_or(FieldKindDef::FlexibleContent(Vec::new()));
            vec![field(
                "rules",
                "Rules",
                FieldKindDef::Repeater(vec![
                    field("title", "Title", FieldKindDef::Text),
                    field("disabled", "Switch this rule off", FieldKindDef::Checkbox),
                    field(
                        "conditions",
                        "Apply when any of these groups matches (or)",
                        FieldKindDef::Repeater(groups),
                    ),
                    field("schemas", "Schemas to add", schemas),
                ]),
            )]
        }
    }
}

fn layout(screen: SeoScreen) -> FormLayout {
    FormLayout::new()
        .columns(1)
        .schema([Group::make(vec![Section::make("").schema([screen.field()])]).column_span(1)])
}

/// The resource of `screen`, under the SEO entry.
pub fn seo_resource(screen: SeoScreen, registry: Arc<Registry>) -> RuntimeResource {
    let mut resource = super::stay_on_edit(RuntimeResource::new(
        screen.slug(),
        screen.title(),
        screen.title(),
        SeoData { screen, registry },
    ));
    resource.fields = seo_fields(screen);
    resource.form_layout = layout(screen);
    resource.columns = vec![ColumnDef {
        key: COL_TITLE.to_owned(),
        label: "Settings".to_owned(),
        sortable: false,
        searchable: false,
    }];
    let index = SeoScreen::ALL
        .iter()
        .position(|s| *s == screen)
        .unwrap_or_default();
    navigation::place(
        &mut resource,
        navigation::SEO + i32::try_from(index).unwrap_or_default(),
        navigation::SEO_ICON,
    );
    resource.navigation_label = Some(screen.title().to_owned());
    resource.navigation_parent_item = Some(navigation::SEO_PARENT.to_owned());
    resource.navigation_create_item = false;
    super::ScreenCaps::all(MANAGE_OPTIONS).apply(resource)
}

/// Registers every SEO screen with Ignite. Returns the slugs registered and the refusals.
pub fn register_seo_resources(registry: &Arc<Registry>) -> (Vec<&'static str>, Vec<RuntimeError>) {
    let mut registered = Vec::new();
    let mut refused = Vec::new();
    for screen in SeoScreen::ALL {
        match ignite_core::register_runtime(seo_resource(screen, Arc::clone(registry))) {
            Ok(()) => registered.push(screen.slug()),
            Err(e) => refused.push(e),
        }
    }
    (registered, refused)
}

const COL_TITLE: &str = "col_title";

fn meta_error(e: MetaError) -> Error {
    match e {
        MetaError::Database(e) => e,
        MetaError::InvalidJson(e) => {
            Error::Database(orbit_orm::__sqlx::Error::Protocol(e.to_string()))
        }
    }
}

/// The value of the structured field `name` of a form's row: its JSON, `None` when the form did
/// not send it.
fn structured(input: &Row, name: &str) -> Option<Value> {
    Some(match input.get(name)? {
        Value::String(text) if text.trim().is_empty() => Value::Array(Vec::new()),
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    })
}

/// Where a SEO screen's one record lives: the option it is.
#[derive(Clone)]
pub struct SeoData {
    screen: SeoScreen,
    #[allow(dead_code)]
    registry: Arc<Registry>,
}

impl SeoData {
    async fn read(&self, db: &Database) -> Result<Row, Error> {
        let stored = match get_option(db, self.screen.option()).await {
            Ok(value) => value,
            Err(MetaError::InvalidJson(_)) => None,
            Err(e) => return Err(meta_error(e)),
        };
        let mut row = Row::new();
        row.insert("id".into(), json!(SEO_RECORD));
        row.insert(COL_TITLE.into(), json!(self.screen.title()));
        let text = stored.map(|v| v.to_string()).unwrap_or_default();
        row.insert(self.screen.field().into(), Value::String(text));
        Ok(row)
    }

    async fn save(
        &self,
        db: &Database,
        id: i64,
        input: Row,
    ) -> Result<Result<Row, ValidationError>, Error> {
        if id != SEO_RECORD {
            return Err(Error::NotFound { table: "options" });
        }
        match self.screen {
            SeoScreen::Schemas => {
                if let Some(value) = structured(&input, "rules") {
                    let Value::Array(items) = value else {
                        return Ok(Err(ValidationError::with_messages([(
                            "rules",
                            "The rules are not a list.",
                        )])));
                    };
                    // Each rule as it is stored: read and written again, so the option holds
                    // only what the rules use.
                    let rules: Vec<Value> = items
                        .iter()
                        .filter_map(Rule::from_value)
                        .map(|rule| rule.to_value())
                        .collect();
                    set_option(db, RULES_OPTION, &Value::Array(rules))
                        .await
                        .map_err(meta_error)?;
                }
            }
        }
        self.read(db).await.map(Ok)
    }
}

impl RuntimeData for SeoData {
    fn list<'a>(
        &'a self,
        _db: &'a Database,
        _query: &'a ListQuery,
    ) -> RuntimeFuture<'a, Page<Row>> {
        Box::pin(async move {
            let mut row = Row::new();
            row.insert("id".into(), json!(SEO_RECORD));
            row.insert(COL_TITLE.into(), json!(self.screen.title()));
            Ok(Page {
                rows: vec![row],
                total: 1,
            })
        })
    }

    fn find<'a>(&'a self, db: &'a Database, id: i64) -> RuntimeFuture<'a, Option<Row>> {
        Box::pin(async move {
            if id != SEO_RECORD {
                return Ok(None);
            }
            self.read(db).await.map(Some)
        })
    }

    fn create<'a>(&'a self, _db: &'a Database, _input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async {
            Err(Error::Unsupported {
                operation: "creating a record of a SEO screen",
                driver: "Mission Control's SEO screens",
            })
        })
    }

    fn update<'a>(&'a self, db: &'a Database, id: i64, input: Row) -> RuntimeFuture<'a, Row> {
        Box::pin(async move {
            match self.save(db, id, input).await? {
                Ok(row) => Ok(row),
                Err(refusal) => Err(refused_save(&refusal.to_string())),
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
        Box::pin(async move { self.save(db, id, input).await })
    }

    fn delete<'a>(&'a self, _db: &'a Database, _id: i64) -> RuntimeFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}
