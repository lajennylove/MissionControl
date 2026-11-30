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

use super::managers::{flag, list, text};
use super::navigation;
use super::posts::{PostScreen, Refusal};
pub use super::seo_more::SeoServices;
use super::settings::refused_save;
use crate::content::{MetaError, get_option, set_option};
use crate::seo::auto::{RULES_OPTION, Rule};
use crate::seo::breadcrumbs;
use crate::seo::local;
use crate::seo::schema::BUSINESS_KINDS;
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
    /// The site defaults of the SEO title, meta description, separator and Open Graph image.
    Titles,
    /// The rules of the automatic schemas.
    Schemas,
    /// The breadcrumbs' settings.
    Breadcrumbs,
    /// The business and its locations.
    Local,
    /// The redirect rules: a list, as SEOPress PRO's Redirections.
    Redirects,
    /// The redirect tester, the CSV import and export, and the 404 monitoring's settings.
    RedirectTools,
    /// The log of addresses that answered 404.
    NotFound,
    /// The XML sitemaps: the index, post and term sitemaps, video and news.
    Sitemaps,
    /// The robots.txt text and the .htaccess rules.
    Robots,
    /// The feed options and the feed link tags.
    Feeds,
    /// The internal linking suggestions of a post.
    InternalLinks,
    /// The site audit: a scan of the posts, and the history of the scans.
    SiteAudit,
    /// The broken link checker: its settings and the links that failed.
    BrokenLinks,
    /// PageSpeed reports: the API key, and tests of a page's speed.
    PageSpeed,
    /// AI SEO: the provider, its key, and the bulk fill of titles and descriptions.
    Ai,
    /// Google: the Search Console report and the index check, over one connection.
    Google,
    /// llms.txt: the text served at `/llms.txt`, and what it serves now.
    Llms,
    /// The PRO licence: the key, its check, and the notices (SEOPress PRO feature 25).
    Licence,
    /// SEOPress Insights: the keyword rank tracker (feature 22), gated by the PRO licence.
    Insights,
}

impl SeoScreen {
    /// Every screen, in the order of the SEO menu.
    pub const ALL: [Self; 19] = [
        Self::Titles,
        Self::Schemas,
        Self::Breadcrumbs,
        Self::Local,
        Self::Sitemaps,
        Self::Robots,
        Self::Feeds,
        Self::Redirects,
        Self::NotFound,
        Self::RedirectTools,
        Self::InternalLinks,
        Self::SiteAudit,
        Self::BrokenLinks,
        Self::PageSpeed,
        Self::Ai,
        Self::Google,
        Self::Llms,
        Self::Licence,
        Self::Insights,
    ];

    /// Whether the screen is a list of rows (Ignite's own list, form and delete) rather than
    /// one record.
    pub const fn is_table(self) -> bool {
        matches!(self, Self::Redirects | Self::NotFound)
    }

    /// The resource's slug.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Titles => "seo-titles",
            Self::Schemas => "seo-schemas",
            Self::Breadcrumbs => "seo-breadcrumbs",
            Self::Local => "seo-local",
            Self::Redirects => "seo-redirects",
            Self::RedirectTools => "seo-redirect-tools",
            Self::NotFound => "seo-404",
            Self::Sitemaps => "seo-sitemaps",
            Self::Robots => "seo-robots",
            Self::Feeds => "seo-feeds",
            Self::InternalLinks => "seo-internal-links",
            Self::SiteAudit => "seo-site-audit",
            Self::BrokenLinks => "seo-broken-links",
            Self::PageSpeed => "seo-pagespeed",
            Self::Ai => "seo-ai",
            Self::Google => "seo-google",
            Self::Llms => "seo-llms",
            Self::Licence => "seo-licence",
            Self::Insights => "seo-insights",
        }
    }

    /// The screen with `slug`.
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|screen| screen.slug() == slug)
    }

    /// The heading of the screen.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Titles => "Titles and metas",
            Self::Schemas => "Automatic schemas",
            Self::Breadcrumbs => "Breadcrumbs",
            Self::Local => "Local SEO",
            Self::Redirects => "Redirects",
            Self::RedirectTools => "Redirect tools",
            Self::NotFound => "404 errors",
            Self::Sitemaps => "XML sitemaps",
            Self::Robots => "robots.txt and .htaccess",
            Self::Feeds => "RSS feeds",
            Self::InternalLinks => "Internal links",
            Self::SiteAudit => "Site audit",
            Self::BrokenLinks => "Broken links",
            Self::PageSpeed => "PageSpeed",
            Self::Ai => "AI SEO",
            Self::Google => "Google",
            Self::Llms => "llms.txt",
            Self::Licence => "PRO licence",
            Self::Insights => "Insights",
        }
    }

    /// The option the screen's record is; empty for a table screen, whose records are rows.
    pub const fn option(self) -> &'static str {
        match self {
            Self::Redirects | Self::NotFound => "",
            Self::RedirectTools => super::seo_more::TOOLS_OPTION,
            Self::Sitemaps => crate::seo::sitemaps::OPTION,
            Self::Robots => crate::seo::robots::OPTION,
            Self::Feeds => crate::seo::feeds::OPTION,
            Self::InternalLinks => super::seo_more::INTERNAL_LINKS_OPTION,
            Self::SiteAudit => super::seo_more::SITE_AUDIT_OPTION,
            Self::BrokenLinks => crate::seo::broken_links::OPTION,
            Self::PageSpeed => crate::seo::pagespeed::OPTION,
            Self::Ai => super::seo_more::AI_OPTION,
            Self::Google => super::seo_more::GOOGLE_OPTION,
            Self::Llms => crate::seo::llms::OPTION,
            Self::Licence => crate::seo::licence::OPTION,
            Self::Insights => crate::seo::insights::OPTION,
            Self::Titles => crate::seo::meta::OPTION,
            Self::Schemas => RULES_OPTION,
            Self::Breadcrumbs => breadcrumbs::OPTION,
            Self::Local => local::OPTION,
        }
    }
}

/// Why `user` may not make the request `request` on the SEO screen: the capability, and only the
/// record's list address (a redirect), edit form and save exist; New, create and Delete are
/// an unknown admin page.
pub fn authorize_seo_screen(
    user: &UserCaps,
    screen: SeoScreen,
    request: PostScreen,
) -> Option<Refusal> {
    if !can(user, MANAGE_OPTIONS, None) {
        return Some(Refusal::ManageOptions);
    }
    // The redirects are made on the screen; the 404 log is filled by visitors, and its rows are
    // reviewed, changed and deleted.
    if screen == SeoScreen::Redirects {
        return None;
    }
    if screen == SeoScreen::NotFound {
        return match request {
            PostScreen::New | PostScreen::Create => Some(Refusal::NoSuchPage),
            _ => None,
        };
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

fn flag_field(name: &str, label: &str) -> FieldDef {
    field(name, label, FieldKindDef::Checkbox)
}

/// A select of `pairs` with a blank first choice.
fn select_with_blank(pairs: Vec<(String, String)>) -> FieldKindDef {
    let mut all = vec![(String::new(), "\u{2014}".to_owned())];
    all.extend(pairs);
    FieldKindDef::Select(all)
}

/// The post types and taxonomies a breadcrumb setting can name, from the registry at the start.
type Choices = Vec<(String, String)>;

fn type_choices(registry: &Registry) -> (Choices, Choices) {
    let mut post_types: Vec<(String, String)> = vec![
        ("post".to_owned(), "Posts".to_owned()),
        ("page".to_owned(), "Pages".to_owned()),
    ];
    for def in registry.all_post_types() {
        if matches!(def.slug.as_str(), "post" | "page" | "attachment")
            || !def.effective_publicly_queryable()
        {
            continue;
        }
        let label = if def.labels.name.is_empty() {
            def.slug.clone()
        } else {
            def.labels.name.clone()
        };
        post_types.push((def.slug, label));
    }
    let mut taxonomies: Vec<(String, String)> = vec![
        ("category".to_owned(), "Categories".to_owned()),
        ("post_tag".to_owned(), "Tags".to_owned()),
    ];
    for def in registry.all_taxonomies() {
        if matches!(def.slug.as_str(), "category" | "post_tag") || !def.public {
            continue;
        }
        let label = if def.labels.name.is_empty() {
            def.slug.clone()
        } else {
            def.labels.name.clone()
        };
        taxonomies.push((def.slug, label));
    }
    (post_types, taxonomies)
}

/// The fields of `screen`. A post type or taxonomy made after the start is offered at the next
/// start, as the Menus screen's object types are.
pub fn seo_fields(screen: SeoScreen, registry: &Registry) -> Vec<FieldDef> {
    match screen {
        SeoScreen::Redirects => super::seo_more::redirect_fields(),
        SeoScreen::RedirectTools => super::seo_more::tools_fields(),
        SeoScreen::NotFound => super::seo_more::not_found_fields(),
        SeoScreen::Robots => super::seo_more::robots_fields(),
        SeoScreen::Feeds => super::seo_more::feeds_fields(),
        SeoScreen::InternalLinks => super::seo_more::internal_links_fields(),
        SeoScreen::SiteAudit => super::seo_more::site_audit_fields(),
        SeoScreen::BrokenLinks => super::seo_more::broken_links_fields(),
        SeoScreen::PageSpeed => super::seo_more::pagespeed_fields(),
        SeoScreen::Ai => super::seo_more::ai_fields(),
        SeoScreen::Google => super::seo_more::google_fields(),
        SeoScreen::Llms => super::seo_more::llms_fields(),
        SeoScreen::Licence => super::seo_more::licence_fields(),
        SeoScreen::Insights => super::seo_more::insights_fields(),
        SeoScreen::Sitemaps => {
            let (types, taxonomies) = type_choices(registry);
            super::seo_more::sitemaps_fields(&types, &taxonomies)
        }
        SeoScreen::Local => {
            let kinds: Choices = BUSINESS_KINDS
                .iter()
                .map(|(v, l)| ((*v).to_owned(), (*l).to_owned()))
                .collect();
            let days: Choices = local::DAYS
                .iter()
                .map(|d| ((*d).to_owned(), (*d).to_owned()))
                .collect();
            let text = |name: &str, label: &str| field(name, label, FieldKindDef::Text);
            vec![
                field(
                    "business_type",
                    "Type of business (all locations)",
                    FieldKindDef::Select(kinds.clone()),
                ),
                text("name", "Name of the business (blank: the site title)"),
                field("image", "Image address", FieldKindDef::Url),
                field("logo", "Logo address", FieldKindDef::Url),
                field(
                    "same_as",
                    "Profiles elsewhere, one address per line",
                    FieldKindDef::Textarea,
                ),
                flag_field(
                    "hide_on_front_page",
                    "Do not print the schemas on the front page",
                ),
                field(
                    "locations",
                    "Locations",
                    FieldKindDef::Repeater(vec![
                        text("name", "Name"),
                        field(
                            "business_type",
                            "Type of business",
                            select_with_blank(kinds),
                        ),
                        text("telephone", "Telephone"),
                        field("email", "Email", FieldKindDef::Email),
                        field("url", "Address of the location's page", FieldKindDef::Url),
                        field("image", "Image address", FieldKindDef::Url),
                        text("price_range", "Price range, such as $$"),
                        text("street", "Street address"),
                        text("locality", "City"),
                        text("region", "State or region"),
                        text("postal_code", "Postal code"),
                        text("country", "Country"),
                        field(
                            "latitude",
                            "Latitude",
                            FieldKindDef::Decimal("any".to_owned()),
                        ),
                        field(
                            "longitude",
                            "Longitude",
                            FieldKindDef::Decimal("any".to_owned()),
                        ),
                        field(
                            "hours",
                            "Opening hours",
                            FieldKindDef::Repeater(vec![
                                field("day", "Day", FieldKindDef::Select(days)),
                                text("opens", "Opens, such as 09:00"),
                                text("closes", "Closes, such as 17:00"),
                            ]),
                        ),
                    ]),
                ),
            ]
        }
        SeoScreen::Breadcrumbs => {
            let (post_types, taxonomies) = type_choices(registry);
            vec![
                flag_field("disabled", "Switch breadcrumbs off"),
                field("separator", "Separator", FieldKindDef::Text),
                field("home_label", "Text of the first item", FieldKindDef::Text),
                flag_field("hide_home", "Leave the first item (Home) out"),
                flag_field("hide_current", "Leave the current page out"),
                flag_field("link_current", "Make the current page a link"),
                field(
                    "post_types",
                    "Post types",
                    FieldKindDef::Repeater(vec![
                        field("post_type", "Post type", FieldKindDef::Select(post_types)),
                        field(
                            "taxonomy",
                            "Taxonomy of the trail (blank: the default)",
                            select_with_blank(taxonomies.clone()),
                        ),
                        flag_field("hide_archive", "Leave the post type's archive out"),
                        flag_field("disabled", "No breadcrumbs for this post type"),
                    ]),
                ),
                field(
                    "taxonomies",
                    "Taxonomies",
                    FieldKindDef::Repeater(vec![
                        field("taxonomy", "Taxonomy", FieldKindDef::Select(taxonomies)),
                        flag_field("disabled", "No breadcrumbs for its terms"),
                    ]),
                ),
            ]
        }
        SeoScreen::Titles => vec![
            field(
                "template",
                "Title template (%%title%%, %%sep%%, %%sitename%%, %%excerpt%%, %%category%%, \
                 %%tag%%)",
                FieldKindDef::Text,
            ),
            field("separator", "Separator (%%sep%%)", FieldKindDef::Text),
            field(
                "description",
                "Default meta description (for a page that has none)",
                FieldKindDef::Textarea,
            ),
            field(
                "og_image",
                "Default Open Graph image address",
                FieldKindDef::Url,
            ),
            flag_field(
                "search_noindex",
                "noindex search results: keep search results out of search engines",
            ),
            field(
                "twitter_card_size",
                "X / Twitter card image size",
                FieldKindDef::Select(choices(&[
                    ("default", "Summary (small image)"),
                    ("large", "Summary with large image"),
                ])),
            ),
        ],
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
    let sections = match screen {
        SeoScreen::Titles => vec![
            Section::make("Titles").schema(["template", "separator"]),
            Section::make("Meta description").schema(["description"]),
            Section::make("Search results").schema(["search_noindex"]),
            Section::make("Open Graph").schema(["og_image"]),
            Section::make("X / Twitter").schema(["twitter_card_size"]),
        ],
        SeoScreen::Schemas => vec![Section::make("").schema(["rules"])],
        SeoScreen::Redirects => vec![Section::make("Redirect").schema([
            "source",
            "match_type",
            "target",
            "status",
            "category",
            "enabled",
        ])],
        SeoScreen::Llms => vec![Section::make("llms.txt").schema(["text", "preview"])],
        SeoScreen::Google => vec![
            Section::make("Connection").schema(["client_id", "status", "connect"]),
            Section::make("Search Console").schema(["site_url", "days", "report_now", "pages"]),
            Section::make("Index status").schema(["inspect_url", "inspect", "verdict"]),
            Section::make("Google Analytics").schema([
                "ga_property",
                "ga_report_now",
                "ga_summary",
                "ga_pages",
            ]),
        ],
        SeoScreen::Ai => vec![
            Section::make("Provider").schema(["provider", "model", "endpoint"]),
            Section::make("Key").schema(["api_key", "keys"]),
            Section::make("Bulk fill").schema(["post_ids", "run", "result"]),
        ],
        SeoScreen::Insights => vec![
            Section::make("Keywords").schema(["domain", "location", "keywords", "run"]),
            Section::make("Rank provider").schema(["rank_endpoint", "rank_key"]),
            Section::make("Positions").schema(["report", "export"]),
            Section::make("Competitors").schema(["competitors", "competitors_report"]),
            Section::make("Google Trends").schema([
                "trends_endpoint",
                "trends_key",
                "trends_report",
            ]),
            Section::make("Backlinks").schema([
                "backlinks_endpoint",
                "backlinks_key",
                "backlinks_run",
                "backlinks_report",
            ]),
            Section::make("Alerts").schema(["alert_email", "slack_key"]),
        ],
        SeoScreen::Licence => vec![
            Section::make("Key").schema(["api_key"]),
            Section::make("Endpoint").schema(["endpoint"]),
            Section::make("Status").schema(["check", "notices"]),
        ],
        SeoScreen::PageSpeed => vec![
            Section::make("API key").schema(["api_key"]),
            Section::make("Test a page").schema(["url", "strategy", "run"]),
            Section::make("Daily tests").schema(["retest", "retest_urls"]),
            Section::make("Endpoint").schema(["endpoint"]),
            Section::make("Tests").schema(["report"]),
        ],
        SeoScreen::BrokenLinks => vec![
            Section::make("Scheduled check").schema(["enabled", "batch"]),
            Section::make("Run now").schema(["run_now", "run_progress"]),
            Section::make("Broken links").schema(["report"]),
        ],
        SeoScreen::SiteAudit => vec![
            Section::make("Scan").schema(["run", "progress"]),
            Section::make("Fix alt text").schema(["fix_post", "fix"]),
            Section::make("History").schema(["history"]),
            Section::make("Latest scan").schema(["findings", "new_problems", "export"]),
            Section::make("Alerts").schema(["alert_email"]),
        ],
        SeoScreen::InternalLinks => vec![
            Section::make("Post").schema(["post_id"]),
            Section::make("Suggestions").schema(["suggestions"]),
        ],
        SeoScreen::Feeds => vec![
            Section::make("Feed items").schema(["posts_per_rss", "rss_use_excerpt"]),
            Section::make("Feed links").schema(["links"]),
            Section::make("Item text").schema(["item_before", "item_after"]),
        ],
        SeoScreen::Robots => vec![
            Section::make("robots.txt").schema(["robots_txt"]),
            Section::make(".htaccess").schema(["htaccess_status", "htaccess"]),
        ],
        SeoScreen::Sitemaps => vec![
            Section::make("XML sitemaps").schema([
                "enabled",
                "exclude_post_types",
                "exclude_taxonomies",
            ]),
            Section::make("Video sitemap").schema(["video"]),
            Section::make("Google News sitemap").schema(["news", "news_name", "news_post_types"]),
        ],
        SeoScreen::NotFound => vec![Section::make("404 error").schema(["url", "redirect_to"])],
        SeoScreen::RedirectTools => vec![
            Section::make("URL tester").schema(["test_url", "test_result"]),
            Section::make("Import").schema(["import_csv", "import_htaccess", "import_result"]),
            Section::make("Export").schema(["export_csv", "export_htaccess"]),
            Section::make("404 monitoring").schema([
                "log_404",
                "max_404",
                "auto_404",
                "auto_404_target",
                "auto_404_status",
                "notify_404",
                "notify_404_email",
            ]),
        ],
        SeoScreen::Breadcrumbs => vec![
            Section::make("Trail").schema([
                "disabled",
                "separator",
                "home_label",
                "hide_home",
                "hide_current",
                "link_current",
            ]),
            Section::make("Per post type").schema(["post_types"]),
            Section::make("Per taxonomy").schema(["taxonomies"]),
        ],
        SeoScreen::Local => vec![
            Section::make("The business").schema([
                "business_type",
                "name",
                "image",
                "logo",
                "same_as",
                "hide_on_front_page",
            ]),
            Section::make("Locations").schema(["locations"]),
        ],
    };
    FormLayout::new()
        .columns(1)
        .schema([Group::make(sections).column_span(1)])
}

/// The resource of `screen`, under the SEO entry.
pub fn seo_resource(
    screen: SeoScreen,
    registry: Arc<Registry>,
    services: SeoServices,
) -> RuntimeResource {
    let fields = seo_fields(screen, &registry);
    let mut resource = if screen == SeoScreen::Redirects {
        super::stay_on_edit(RuntimeResource::new(
            screen.slug(),
            screen.title(),
            "Redirect",
            super::seo_more::RedirectsData,
        ))
        .default_value("enabled", true)
        .default_value("status", "301")
        .default_value("match_type", "exact")
    } else if screen == SeoScreen::NotFound {
        super::stay_on_edit(RuntimeResource::new(
            screen.slug(),
            screen.title(),
            "404 error",
            super::seo_more::NotFoundData,
        ))
        .row_action(super::seo_more::redirect_action())
    } else {
        super::stay_on_edit(RuntimeResource::new(
            screen.slug(),
            screen.title(),
            screen.title(),
            SeoData {
                screen,
                fields: fields.clone(),
                services,
            },
        ))
    };
    resource.fields = fields;
    resource.form_layout = layout(screen);
    resource.columns = if screen == SeoScreen::Redirects {
        super::seo_more::redirect_columns()
    } else if screen == SeoScreen::NotFound {
        super::seo_more::not_found_columns()
    } else {
        vec![ColumnDef {
            key: COL_TITLE.to_owned(),
            label: "Settings".to_owned(),
            sortable: false,
            searchable: false,
        }]
    };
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
pub fn register_seo_resources(
    registry: &Arc<Registry>,
    services: &SeoServices,
) -> (Vec<&'static str>, Vec<RuntimeError>) {
    let mut registered = Vec::new();
    let mut refused = Vec::new();
    for screen in SeoScreen::ALL {
        match ignite_core::register_runtime(seo_resource(
            screen,
            Arc::clone(registry),
            services.clone(),
        )) {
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
    fields: Vec<FieldDef>,
    services: SeoServices,
}

/// `value` as the text a structured field's form starts with.
fn json_text(value: Option<&Value>) -> Value {
    Value::String(value.map(Value::to_string).unwrap_or_default())
}

impl SeoData {
    async fn stored(&self, db: &Database) -> Result<Option<Value>, Error> {
        match get_option(db, self.screen.option()).await {
            Ok(value) => Ok(value),
            Err(MetaError::InvalidJson(_)) => Ok(None),
            Err(e) => Err(meta_error(e)),
        }
    }

    async fn read(&self, db: &Database) -> Result<Row, Error> {
        let stored = self.stored(db).await?;
        let mut row = Row::new();
        row.insert("id".into(), json!(SEO_RECORD));
        row.insert(COL_TITLE.into(), json!(self.screen.title()));
        match self.screen {
            SeoScreen::Redirects | SeoScreen::NotFound => {}
            SeoScreen::RedirectTools => super::seo_more::tools_read(db, &mut row).await?,
            SeoScreen::InternalLinks => {
                super::seo_more::internal_links_read(db, &mut row).await?;
            }
            SeoScreen::SiteAudit => super::seo_more::site_audit_read(db, &mut row).await?,
            SeoScreen::BrokenLinks => super::seo_more::broken_links_read(db, &mut row).await?,
            SeoScreen::PageSpeed => {
                super::seo_more::pagespeed_read(db, &self.services.site_secret, &mut row).await?;
            }
            SeoScreen::Ai => {
                super::seo_more::ai_read(db, &self.services.site_secret, &mut row).await?;
            }
            SeoScreen::Google => super::seo_more::google_read(db, &mut row).await?,
            SeoScreen::Llms => super::seo_more::llms_read(db, &mut row).await?,
            SeoScreen::Licence => {
                super::seo_more::licence_read(db, &self.services.site_secret, &mut row).await?;
            }
            SeoScreen::Insights => {
                super::seo_more::insights_read(db, &self.services.site_secret, &mut row).await?;
            }
            SeoScreen::Sitemaps => super::seo_more::sitemaps_read(db, &mut row).await?,
            SeoScreen::Robots => {
                super::seo_more::robots_read(db, &self.services, &mut row).await?;
            }
            SeoScreen::Feeds => super::seo_more::feeds_read(db, &mut row).await?,
            SeoScreen::Titles => {
                // The defaults until the screen is saved.
                let titles = crate::seo::meta::Titles::from_value(stored.as_ref());
                row.insert("template".into(), Value::from(titles.template));
                row.insert("separator".into(), Value::from(titles.separator));
                row.insert("description".into(), Value::from(titles.description));
                row.insert("og_image".into(), Value::from(titles.og_image));
                row.insert("search_noindex".into(), Value::Bool(titles.search_noindex));
                row.insert(
                    "twitter_card_size".into(),
                    Value::from(titles.twitter_card_size),
                );
            }
            SeoScreen::Schemas => {
                row.insert("rules".into(), json_text(stored.as_ref()));
            }
            SeoScreen::Breadcrumbs | SeoScreen::Local => {
                let object = stored.as_ref().and_then(Value::as_object);
                for field in &self.fields {
                    let value = object.and_then(|o| o.get(&field.name));
                    let form = match &field.kind {
                        FieldKindDef::Checkbox => {
                            Value::Bool(matches!(value, Some(Value::Bool(true))))
                        }
                        FieldKindDef::Repeater(_) => json_text(value),
                        _ => match value {
                            Some(Value::String(s)) => Value::String(s.clone()),
                            Some(Value::Number(n)) => Value::String(n.to_string()),
                            _ => Value::String(String::new()),
                        },
                    };
                    row.insert(field.name.clone(), form);
                }
                // The settings' defaults, shown until the screen is saved.
                if object.is_none() && self.screen == SeoScreen::Breadcrumbs {
                    let defaults = breadcrumbs::Settings::default();
                    row.insert("separator".into(), Value::String(defaults.separator));
                    row.insert("home_label".into(), Value::String(defaults.home_label));
                }
            }
        }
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
            SeoScreen::Redirects | SeoScreen::NotFound => {}
            SeoScreen::Sitemaps => super::seo_more::sitemaps_save(db, &input).await?,
            SeoScreen::Feeds => {
                if let Err(refusal) = super::seo_more::feeds_save(db, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Robots => {
                if let Err(refusal) =
                    super::seo_more::robots_save(db, &self.services, &input).await?
                {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::RedirectTools => {
                if let Err(refusal) = super::seo_more::tools_save(db, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::InternalLinks => {
                if let Err(refusal) = super::seo_more::internal_links_save(db, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::SiteAudit => {
                if let Err(refusal) = super::seo_more::site_audit_save(db, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::BrokenLinks => {
                let shared = self.services.db.clone();
                if let Err(refusal) =
                    super::seo_more::broken_links_save(db, shared.as_ref(), &input).await?
                {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Llms => {
                super::seo_more::llms_save(db, &input).await?;
            }
            SeoScreen::Google => {
                if let Err(refusal) =
                    super::seo_more::google_save(db, &self.services, &input).await?
                {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Ai => {
                let secret = self.services.site_secret.clone();
                if let Err(refusal) = super::seo_more::ai_save(db, &secret, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::PageSpeed => {
                let secret = self.services.site_secret.clone();
                if let Err(refusal) = super::seo_more::pagespeed_save(db, &secret, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Licence => {
                let secret = self.services.site_secret.clone();
                if let Err(refusal) = super::seo_more::licence_save(db, &secret, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Insights => {
                let secret = self.services.site_secret.clone();
                if let Err(refusal) = super::seo_more::insights_save(db, &secret, &input).await? {
                    return Ok(Err(refusal));
                }
            }
            SeoScreen::Titles => {
                let text = |name: &str| {
                    crate::content::sanitize_text_field(&text(&input, name).unwrap_or_default())
                };
                let titles = crate::seo::meta::Titles {
                    template: text("template"),
                    description: text("description"),
                    separator: text("separator"),
                    og_image: text("og_image"),
                    twitter_card_size: text("twitter_card_size"),
                    search_noindex: flag(&input, "search_noindex").unwrap_or(false),
                    saved: true,
                };
                set_option(db, crate::seo::meta::OPTION, &titles.to_value())
                    .await
                    .map_err(meta_error)?;
            }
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
            SeoScreen::Local => {
                let mut object = serde_json::Map::new();
                for name in ["business_type", "name", "image", "logo", "same_as"] {
                    object.insert(
                        name.to_owned(),
                        Value::from(text(&input, name).unwrap_or_default()),
                    );
                }
                object.insert(
                    "hide_on_front_page".to_owned(),
                    Value::Bool(flag(&input, "hide_on_front_page").unwrap_or(false)),
                );
                object.insert(
                    "locations".to_owned(),
                    Value::Array(list(&input, "locations").unwrap_or_default()),
                );
                // Read and written again, so the option holds only what Local SEO uses.
                let value = local::Local::from_value(&Value::Object(object)).to_value();
                set_option(db, local::OPTION, &value)
                    .await
                    .map_err(meta_error)?;
            }
            SeoScreen::Breadcrumbs => {
                let flag = |name: &str| flag(&input, name).unwrap_or(false);
                let text = |name: &str| text(&input, name).unwrap_or_default();
                let rows = |name: &str, keys: &[&str], flags: &[&str]| -> Vec<Value> {
                    list(&input, name)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|row| {
                            let object = row.as_object()?;
                            let first = object
                                .get(keys[0])
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?;
                            let mut out = serde_json::Map::new();
                            out.insert(keys[0].to_owned(), Value::from(first));
                            for key in &keys[1..] {
                                let value = object.get(*key).and_then(Value::as_str).unwrap_or("");
                                out.insert((*key).to_owned(), Value::from(value.trim()));
                            }
                            for key in flags {
                                let on = match object.get(*key) {
                                    Some(Value::Bool(b)) => *b,
                                    Some(Value::String(s)) => {
                                        matches!(s.as_str(), "1" | "on" | "true")
                                    }
                                    _ => false,
                                };
                                out.insert((*key).to_owned(), Value::Bool(on));
                            }
                            Some(Value::Object(out))
                        })
                        .collect()
                };
                let separator = breadcrumbs::clean_separator(&text("separator"));
                let home_label = text("home_label");
                let value = json!({
                    "disabled": flag("disabled"),
                    "separator": separator,
                    "home_label": crate::content::sanitize_text_field(&home_label),
                    "hide_home": flag("hide_home"),
                    "hide_current": flag("hide_current"),
                    "link_current": flag("link_current"),
                    "post_types": rows("post_types", &["post_type", "taxonomy"], &["hide_archive", "disabled"]),
                    "taxonomies": rows("taxonomies", &["taxonomy"], &["disabled"]),
                });
                set_option(db, breadcrumbs::OPTION, &value)
                    .await
                    .map_err(meta_error)?;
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
