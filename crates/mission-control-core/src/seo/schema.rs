//! The schema types of the editor and the JSON-LD each one makes.
//!
//! A schema is a row `{"type": "<slug>", "data": {...}}` of the flexible content field
//! [`SCHEMAS_META`] (Ignite's shape for a block), so a post's or a term's schemas are edited
//! with the same field the field groups use and are stored in the same meta. [`schema_types`]
//! lists the fourteen types and the custom block, each with the fields its editor shows;
//! [`build_schemas`] turns rows into JSON-LD for a page ([`SchemaContext`]).
//!
//! What each type makes follows schema.org and Google's structured data guides: Article (and
//! its News, Blog and Tech kinds), LocalBusiness, Service, HowTo, FAQPage, Course, Recipe,
//! SoftwareApplication (and its Mobile and Web kinds), VideoObject, Event, Product,
//! JobPosting, Review, ProfilePage and the author's own JSON-LD. A field left empty takes the
//! page's value where there is one (an Article's headline is the post's title), an empty value
//! is never printed (a `0` is), and `%%variables%%` work in every text ([`SchemaContext`]).
//! Every schema has a stable `@id` made from the page's address.

use serde_json::{Map, Value, json};

use super::context::SchemaContext;
use crate::types::{FieldDef, FieldGroupDef, FieldKindDef, LayoutDef, Position};

/// The meta key of a post's or term's schemas.
pub const SCHEMAS_META: &str = "mc_seo_schemas";

/// The key of the schemas field: its Ignite name is the key as `custom_field_name` maps it.
pub const SCHEMAS_FIELD_KEY: &str = "field_mc_seo_schemas";

/// The key of the field group that holds the schemas field.
pub const SCHEMAS_GROUP_KEY: &str = "group_mc_seo_schemas";

/// The kind of one field of a schema's editor.
#[derive(Debug, Clone, Copy)]
pub enum PropKind {
    /// One line of text.
    Text,
    /// Several lines of text.
    Textarea,
    /// An address.
    Url,
    /// A number, whole or with decimals.
    Decimal,
    /// A date.
    Date,
    /// A date and time.
    DateTime,
    /// One of the `(value, label)` choices.
    Select(&'static [(&'static str, &'static str)]),
    /// Rows of these fields.
    Repeater(&'static [Prop]),
}

/// One field of a schema's editor.
#[derive(Debug, Clone, Copy)]
pub struct Prop {
    /// The key of the value in the row's `data`.
    pub name: &'static str,
    /// The label shown next to the input.
    pub label: &'static str,
    /// The input.
    pub kind: PropKind,
}

const fn p(name: &'static str, label: &'static str, kind: PropKind) -> Prop {
    Prop { name, label, kind }
}
const fn text(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::Text)
}
const fn area(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::Textarea)
}
const fn url(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::Url)
}
const fn num(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::Decimal)
}
const fn date(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::Date)
}
const fn datetime(name: &'static str, label: &'static str) -> Prop {
    p(name, label, PropKind::DateTime)
}
const fn pick(
    name: &'static str,
    label: &'static str,
    choices: &'static [(&'static str, &'static str)],
) -> Prop {
    p(name, label, PropKind::Select(choices))
}
const fn rows(name: &'static str, label: &'static str, fields: &'static [Prop]) -> Prop {
    p(name, label, PropKind::Repeater(fields))
}

const AVAILABILITY: &[(&str, &str)] = &[
    ("InStock", "In stock"),
    ("OutOfStock", "Out of stock"),
    ("PreOrder", "Pre-order"),
    ("SoldOut", "Sold out"),
    ("BackOrder", "Back order"),
    ("LimitedAvailability", "Limited availability"),
    ("Discontinued", "Discontinued"),
    ("OnlineOnly", "Online only"),
    ("InStoreOnly", "In store only"),
];

const ARTICLE_KINDS: &[(&str, &str)] = &[
    ("Article", "Article"),
    ("BlogPosting", "Blog posting"),
    ("NewsArticle", "News article"),
    ("TechArticle", "Tech article"),
];

const APP_KINDS: &[(&str, &str)] = &[
    ("SoftwareApplication", "Software application"),
    ("MobileApplication", "Mobile application"),
    ("WebApplication", "Web application"),
];

/// The kinds of business the LocalBusiness schema offers: `(schema.org type, label)`.
pub const BUSINESS_KINDS: &[(&str, &str)] = &[
    ("LocalBusiness", "Local business"),
    ("Restaurant", "Restaurant"),
    ("CafeOrCoffeeShop", "Cafe or coffee shop"),
    ("Store", "Store"),
    ("HealthAndBeautyBusiness", "Health and beauty business"),
    ("ProfessionalService", "Professional service"),
    ("AutomotiveBusiness", "Automotive business"),
    ("FinancialService", "Financial service"),
    ("LodgingBusiness", "Lodging business"),
    ("MedicalBusiness", "Medical business"),
    ("RealEstateAgent", "Real estate agent"),
];

const EVENT_STATUS: &[(&str, &str)] = &[
    ("EventScheduled", "Scheduled"),
    ("EventCancelled", "Cancelled"),
    ("EventPostponed", "Postponed"),
    ("EventRescheduled", "Rescheduled"),
    ("EventMovedOnline", "Moved online"),
];

const ATTENDANCE: &[(&str, &str)] = &[
    ("OfflineEventAttendanceMode", "In person"),
    ("OnlineEventAttendanceMode", "Online"),
    ("MixedEventAttendanceMode", "Mixed"),
];

const EMPLOYMENT: &[(&str, &str)] = &[
    ("FULL_TIME", "Full time"),
    ("PART_TIME", "Part time"),
    ("CONTRACTOR", "Contractor"),
    ("TEMPORARY", "Temporary"),
    ("INTERN", "Intern"),
    ("VOLUNTEER", "Volunteer"),
    ("PER_DIEM", "Per diem"),
    ("OTHER", "Other"),
];

const SALARY_UNITS: &[(&str, &str)] = &[
    ("HOUR", "Hour"),
    ("DAY", "Day"),
    ("WEEK", "Week"),
    ("MONTH", "Month"),
    ("YEAR", "Year"),
];

const REVIEWED: &[(&str, &str)] = &[
    ("Thing", "Thing"),
    ("Product", "Product"),
    ("Book", "Book"),
    ("Course", "Course"),
    ("LocalBusiness", "Local business"),
    ("Movie", "Movie"),
    ("Organization", "Organization"),
    ("Recipe", "Recipe"),
    ("SoftwareApplication", "Software application"),
];

const STEPS: &[Prop] = &[
    text("name", "Name"),
    area("text", "Text"),
    url("image", "Image address"),
    url("url", "Address"),
];
const QUESTIONS: &[Prop] = &[text("question", "Question"), area("answer", "Answer")];
const INSTRUCTIONS: &[Prop] = &[area("text", "Step")];

/// One schema type of the editor.
#[derive(Clone, Copy)]
pub struct SchemaType {
    /// The block's name, stored as the row's `type`.
    pub slug: &'static str,
    /// The label shown when choosing the type.
    pub label: &'static str,
    /// The fields of the editor.
    pub props: &'static [Prop],
    build: fn(&Data<'_>) -> Value,
}

impl std::fmt::Debug for SchemaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SchemaType")
            .field("slug", &self.slug)
            .finish_non_exhaustive()
    }
}

static TYPES: &[SchemaType] = &[
    SchemaType {
        slug: "article",
        label: "Article",
        props: &[
            pick("article_type", "Type", ARTICLE_KINDS),
            text("headline", "Headline"),
            area("description", "Description"),
            url("image", "Image address"),
            text("author", "Author"),
            url("author_url", "Author address"),
            text("publisher", "Publisher"),
            datetime("date_published", "Date published"),
            datetime("date_modified", "Date modified"),
        ],
        build: article,
    },
    SchemaType {
        slug: "local_business",
        label: "Local business",
        props: &[
            num(
                "location",
                "Take the details from location number (Local SEO), blank to write them here",
            ),
            pick("business_type", "Type", BUSINESS_KINDS),
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            url("url", "Address of the business"),
            url("logo", "Logo address"),
            area("same_as", "Profiles elsewhere, one address per line"),
            text("telephone", "Telephone"),
            text("email", "Email"),
            text("price_range", "Price range"),
            text("street", "Street address"),
            text("locality", "City"),
            text("region", "State or region"),
            text("postal_code", "Postal code"),
            text("country", "Country"),
            num("latitude", "Latitude"),
            num("longitude", "Longitude"),
            area(
                "opening_hours",
                "Opening hours, one line per day: Monday 09:00-17:00",
            ),
        ],
        build: local_business,
    },
    SchemaType {
        slug: "service",
        label: "Service",
        props: &[
            text("name", "Name"),
            text("service_type", "Type of service"),
            area("description", "Description"),
            url("image", "Image address"),
            text("provider", "Provider"),
            url("provider_url", "Provider address"),
            text("area_served", "Area served"),
            num("price", "Price"),
            text("currency", "Currency, such as USD"),
            url("url", "Address"),
        ],
        build: service,
    },
    SchemaType {
        slug: "how_to",
        label: "How-to",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            text("total_time", "Total time, such as PT30M"),
            rows("steps", "Steps", STEPS),
        ],
        build: how_to,
    },
    SchemaType {
        slug: "faq",
        label: "FAQ",
        props: &[rows("questions", "Questions", QUESTIONS)],
        build: faq,
    },
    SchemaType {
        slug: "course",
        label: "Course",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            text("provider", "Provider"),
            url("provider_url", "Provider address"),
            url("url", "Address"),
        ],
        build: course,
    },
    SchemaType {
        slug: "recipe",
        label: "Recipe",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            text("author", "Author"),
            text("prep_time", "Preparation time, such as PT15M"),
            text("cook_time", "Cooking time, such as PT1H"),
            text("total_time", "Total time, such as PT1H15M"),
            text("yield", "Yield, such as 4 servings"),
            text("category", "Category"),
            text("cuisine", "Cuisine"),
            text("calories", "Calories, such as 270 calories"),
            area("ingredients", "Ingredients, one per line"),
            rows("instructions", "Instructions", INSTRUCTIONS),
            num("rating_value", "Rating"),
            num("rating_count", "Number of ratings"),
        ],
        build: recipe,
    },
    SchemaType {
        slug: "software_application",
        label: "Software application",
        props: &[
            pick("app_type", "Type", APP_KINDS),
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            text("operating_system", "Operating system"),
            text("category", "Application category"),
            num("price", "Price"),
            text("currency", "Currency, such as USD"),
            num("rating_value", "Rating"),
            num("rating_count", "Number of ratings"),
        ],
        build: software,
    },
    SchemaType {
        slug: "video",
        label: "Video",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            url("thumbnail_url", "Thumbnail address"),
            url("content_url", "Video file address"),
            url("embed_url", "Embed address"),
            datetime("upload_date", "Upload date"),
            text("duration", "Duration, such as PT1M54S"),
        ],
        build: video,
    },
    SchemaType {
        slug: "event",
        label: "Event",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            datetime("start_date", "Start"),
            datetime("end_date", "End"),
            pick("status", "Status", EVENT_STATUS),
            pick("attendance_mode", "Attendance", ATTENDANCE),
            text("location_name", "Location name"),
            text("location_address", "Location address"),
            text("organizer", "Organizer"),
            num("price", "Ticket price"),
            text("currency", "Currency, such as USD"),
            pick("availability", "Availability", AVAILABILITY),
            url("ticket_url", "Ticket address"),
        ],
        build: event,
    },
    SchemaType {
        slug: "product",
        label: "Product",
        props: &[
            text("name", "Name"),
            area("description", "Description"),
            url("image", "Image address"),
            text("sku", "SKU"),
            text("gtin", "GTIN"),
            text("mpn", "MPN"),
            text("brand", "Brand"),
            num("price", "Price"),
            text("currency", "Currency, such as USD"),
            date("price_valid_until", "Price valid until"),
            pick("availability", "Availability", AVAILABILITY),
            url("url", "Address"),
            num("rating_value", "Rating"),
            num("rating_count", "Number of ratings"),
        ],
        build: product,
    },
    SchemaType {
        slug: "job_posting",
        label: "Job posting",
        props: &[
            text("title", "Job title"),
            area("description", "Description"),
            date("date_posted", "Date posted"),
            datetime("valid_through", "Valid through"),
            pick("employment_type", "Employment type", EMPLOYMENT),
            text("organization", "Hiring organization"),
            url("organization_url", "Hiring organization address"),
            text("locality", "City"),
            text("region", "State or region"),
            text("country", "Country"),
            pick("remote", "Remote", &[("TELECOMMUTE", "Fully remote")]),
            num("salary_min", "Salary, lowest"),
            num("salary_max", "Salary, highest"),
            text("salary_currency", "Salary currency, such as USD"),
            pick("salary_unit", "Salary per", SALARY_UNITS),
        ],
        build: job_posting,
    },
    SchemaType {
        slug: "review",
        label: "Review",
        props: &[
            pick("item_type", "Item reviewed is a", REVIEWED),
            text("item_name", "Item reviewed"),
            text("author", "Author"),
            num("rating_value", "Rating"),
            num("best_rating", "Best rating"),
            num("worst_rating", "Worst rating"),
            datetime("date_published", "Date published"),
            area("body", "Review"),
        ],
        build: review,
    },
    SchemaType {
        slug: "profile_page",
        label: "Profile page",
        props: &[
            text("name", "Name"),
            text("job_title", "Job title"),
            area("description", "Description"),
            url("image", "Image address"),
            area("same_as", "Profiles elsewhere, one address per line"),
            datetime("date_created", "Date created"),
            datetime("date_modified", "Date modified"),
        ],
        build: profile_page,
    },
    SchemaType {
        slug: "custom",
        label: "Custom JSON-LD",
        props: &[area(
            "json",
            "JSON-LD: an object or a list of objects. %%post_title%% and the other variables work in its texts.",
        )],
        build: custom,
    },
];

/// The schema types of the editor, in the order the editor offers them.
pub fn schema_types() -> &'static [SchemaType] {
    TYPES
}

/// The type with `slug`.
pub fn schema_type(slug: &str) -> Option<&'static SchemaType> {
    TYPES.iter().find(|t| t.slug == slug)
}

// ---------------------------------------------------------------------------------------------
// The editor's fields

fn prop_field(prop: &Prop) -> FieldDef {
    let (kind, children) = match prop.kind {
        PropKind::Text => (FieldKindDef::Text, Vec::new()),
        PropKind::Textarea => (FieldKindDef::Textarea, Vec::new()),
        PropKind::Url => (FieldKindDef::Url, Vec::new()),
        PropKind::Decimal => (FieldKindDef::Decimal("any".to_owned()), Vec::new()),
        PropKind::Date => (FieldKindDef::Date, Vec::new()),
        PropKind::DateTime => (FieldKindDef::DateTime, Vec::new()),
        PropKind::Select(choices) => (
            FieldKindDef::Select(
                choices
                    .iter()
                    .map(|(v, l)| ((*v).to_owned(), (*l).to_owned()))
                    .collect(),
            ),
            Vec::new(),
        ),
        PropKind::Repeater(fields) => (
            FieldKindDef::Repeater(Vec::new()),
            fields.iter().map(prop_field).collect(),
        ),
    };
    FieldDef::new(prop.name, prop.name, prop.label, kind).with_sub_fields(children)
}

/// The flexible content field of the schemas: one layout per type.
pub fn schema_fields() -> Vec<FieldDef> {
    let layouts = TYPES
        .iter()
        .map(|t| LayoutDef {
            key: format!("layout_{}", t.slug),
            name: t.slug.to_owned(),
            label: t.label.to_owned(),
            // ACF keys are `field_…` and unique in the group, so each property's key is its type's
            // and its name's; the name stays the meta key of the value.
            sub_fields: t
                .props
                .iter()
                .map(|prop| keyed(prop_field(prop), &format!("field_mc_seo_{}", t.slug)))
                .collect(),
            settings: Map::new(),
        })
        .collect();
    vec![
        FieldDef::new(
            SCHEMAS_FIELD_KEY,
            SCHEMAS_META,
            "Schemas",
            FieldKindDef::FlexibleContent(Vec::new()),
        )
        .with_layouts(layouts),
    ]
}

/// The schemas of a post, read from its stored flexible content rows (ACF's layout: each row's
/// `acf_fc_layout` is the schema's type, and its values are the schema's data). A date is stored
/// as ACF stores a date, and is read back in the form it was written (`YYYY-MM-DD`). A row in the
/// older `{type, data}` shape is read as it was.
pub(crate) fn rows_from_field(value: &Value) -> Vec<SchemaRow> {
    let Value::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let Some(kind) = item.get("acf_fc_layout").and_then(Value::as_str) else {
                return SchemaRow::from_value(&Value::Array(vec![item.clone()]))
                    .into_iter()
                    .next();
            };
            let props = schema_types()
                .iter()
                .find(|t| t.slug == kind)
                .map_or(&[][..], |t| t.props);
            let mut data = Map::new();
            for (key, stored) in item.as_object()? {
                if key == "acf_fc_layout" || stored.is_null() {
                    continue;
                }
                let stored = match (props.iter().find(|p| p.name == key), stored.as_str()) {
                    (Some(prop), Some(text))
                        if matches!(prop.kind, PropKind::Date)
                            && text.len() == 8
                            && text.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        Value::from(format!("{}-{}-{}", &text[..4], &text[4..6], &text[6..]))
                    }
                    _ => stored.clone(),
                };
                data.insert(key.clone(), stored);
            }
            Some(SchemaRow::new(kind, Value::Object(data)))
        })
        .collect()
}

/// `field` with its key under `parent` (`parent_name`), its sub-fields keyed under it in turn.
fn keyed(mut field: FieldDef, parent: &str) -> FieldDef {
    let key = format!("{parent}_{}", field.name);
    field.sub_fields = std::mem::take(&mut field.sub_fields)
        .into_iter()
        .map(|child| keyed(child, &key))
        .collect();
    field.key = key;
    field
}

/// The key of the post's breadcrumb title field.
pub const BREADCRUMB_TITLE_KEY: &str = "field_mc_seo_breadcrumb_title";

/// The key of the field that leaves a post out of the breadcrumbs.
pub const BREADCRUMB_HIDDEN_KEY: &str = "field_mc_seo_breadcrumb_hidden";

/// The fields of the SEO box of a post: the schemas, and the post's own breadcrumb settings (its
/// title in the trail, and no trail at all). Their names are the meta keys.
pub fn editor_fields() -> Vec<FieldDef> {
    let mut fields = schema_fields();
    fields.push(FieldDef::new(
        BREADCRUMB_TITLE_KEY,
        super::breadcrumbs::POST_TITLE_META,
        "Breadcrumb title",
        FieldKindDef::Text,
    ));
    fields.push(FieldDef::new(
        BREADCRUMB_HIDDEN_KEY,
        super::breadcrumbs::POST_HIDDEN_META,
        "No breadcrumbs for this page",
        FieldKindDef::Checkbox,
    ));
    fields.push(videos_field());
    fields
}

/// The key of the field that names a post's videos for the video sitemap.
pub const VIDEOS_FIELD_KEY: &str = "field_mc_seo_videos";

/// The videos of a post, for the video sitemap: an address, and a title, description, thumbnail
/// and length (in seconds) when the post's own are not right. YouTube addresses and `<video>`
/// elements in the content are found without a row.
pub(crate) fn videos_field() -> FieldDef {
    let sub = |name: &str, label: &str, kind: FieldKindDef| FieldDef::new(name, name, label, kind);
    FieldDef::new(
        VIDEOS_FIELD_KEY,
        super::sitemaps::VIDEOS_META,
        "Videos for the video sitemap",
        FieldKindDef::Repeater(Vec::new()),
    )
    .with_sub_fields(vec![
        sub(
            "url",
            "Video address (a file or a YouTube address)",
            FieldKindDef::Url,
        ),
        sub(
            "title",
            "Title (blank: the post's title)",
            FieldKindDef::Text,
        ),
        sub(
            "description",
            "Description (blank: the post's excerpt)",
            FieldKindDef::Textarea,
        ),
        sub(
            "thumbnail",
            "Thumbnail address (blank: YouTube's, or the featured image)",
            FieldKindDef::Url,
        ),
        sub("duration", "Length in seconds", FieldKindDef::Number),
    ])
}

/// The field group of the SEO box, which the post screens show below the content: the schema
/// editor and the post's breadcrumb settings.
pub fn schema_group() -> FieldGroupDef {
    let mut group = FieldGroupDef::new(SCHEMAS_GROUP_KEY, "SEO");
    group.fields = editor_fields();
    group.position = Position::Normal;
    group.menu_order = 1000;
    group
}

// ---------------------------------------------------------------------------------------------
// Rows and their JSON-LD

/// One schema of a post or term: the row's type and its data.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaRow {
    /// The type's slug.
    pub kind: String,
    /// The row's values, by field name.
    pub data: Map<String, Value>,
}

impl SchemaRow {
    /// The row of `type` with `data`.
    pub fn new(kind: &str, data: Value) -> Self {
        Self {
            kind: kind.to_owned(),
            data: match data {
                Value::Object(map) => map,
                _ => Map::new(),
            },
        }
    }

    /// The rows of a stored value: the field's JSON, as an array or as text.
    pub fn from_value(value: &Value) -> Vec<Self> {
        let parsed;
        let value = match value {
            Value::String(text) => {
                parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
                &parsed
            }
            other => other,
        };
        let Value::Array(items) = value else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| {
                let kind = item.get("type")?.as_str()?;
                let data = item.get("data").cloned().unwrap_or(Value::Null);
                Some(Self::new(kind, data))
            })
            .collect()
    }

    /// The row as the field stores it.
    pub fn to_value(&self) -> Value {
        json!({"type": self.kind, "data": self.data})
    }
}

/// The JSON-LD of `rows` for the page `ctx`: one object per schema that has a type this editor
/// knows and something to say, each with `@context`, `@type` and a stable `@id`. The
/// object of a custom block is the author's own, with its variables replaced; invalid JSON in
/// one is left out.
pub fn build_schemas(rows: &[SchemaRow], ctx: &SchemaContext) -> Vec<Value> {
    let mut seen: Vec<(String, usize)> = Vec::new();
    let mut out = Vec::new();
    for row in rows {
        let Some(kind) = schema_type(&row.kind) else {
            continue;
        };
        let data = Data {
            map: &row.data,
            fallback: None,
            ctx,
        };
        let built = (kind.build)(&data);
        let objects = match built {
            Value::Array(items) => items,
            other => vec![other],
        };
        for object in objects {
            let Some(Value::Object(mut object)) = clean(object) else {
                continue;
            };
            if !object.contains_key("@type") {
                continue;
            }
            // A key set by the author is kept; the others get one made from the page's address.
            if !object.contains_key("@id") && !ctx.url.is_empty() {
                let n = match seen.iter_mut().find(|(slug, _)| *slug == row.kind) {
                    Some((_, n)) => {
                        *n += 1;
                        *n
                    }
                    None => {
                        seen.push((row.kind.clone(), 1));
                        1
                    }
                };
                let slug = row.kind.replace('_', "-");
                let id = if n == 1 {
                    format!("{}#{slug}", ctx.url)
                } else {
                    format!("{}#{slug}-{n}", ctx.url)
                };
                object.insert("@id".to_owned(), Value::String(id));
            }
            let mut with_context = Map::new();
            with_context.insert(
                "@context".to_owned(),
                Value::String("https://schema.org".to_owned()),
            );
            with_context.extend(object);
            out.push(Value::Object(with_context));
        }
    }
    out
}

/// The `<script type="application/ld+json">` tags of `schemas`, one per schema, for the head.
/// `<`, `>`, `&` and the line separators are written as `\u` escapes, so a text can never
/// close the tag; the JSON is the same.
pub fn script_tags(schemas: &[Value]) -> String {
    let mut out = String::new();
    for schema in schemas {
        let json = serde_json::to_string(schema).unwrap_or_default();
        let json = json
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        out.push_str("<script type=\"application/ld+json\">");
        out.push_str(&json);
        out.push_str("</script>\n");
    }
    out
}

/// `value` without what is empty: null, empty text, empty lists and objects, and an object
/// that holds only its `@type`. A `0` and `false` stay.
fn clean(value: Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::String(s) => (!s.trim().is_empty()).then_some(Value::String(s)),
        Value::Array(items) => {
            let items: Vec<Value> = items.into_iter().filter_map(clean).collect();
            (!items.is_empty()).then_some(Value::Array(items))
        }
        Value::Object(map) => {
            let map: Map<String, Value> = map
                .into_iter()
                .filter_map(|(k, v)| clean(v).map(|v| (k, v)))
                .collect();
            let only_marks = map.keys().all(|k| k == "@type");
            (!only_marks).then_some(Value::Object(map))
        }
        other => Some(other),
    }
}

// ---------------------------------------------------------------------------------------------
// Reading a row

/// A row's values with the page they are for.
pub struct Data<'a> {
    map: &'a Map<String, Value>,
    /// Values for the fields the row leaves empty: a location's details.
    fallback: Option<&'a Map<String, Value>>,
    ctx: &'a SchemaContext,
}

impl<'a> Data<'a> {
    /// The value of `name`: the row's, or when that is empty the fallback's.
    fn value(&self, name: &str) -> Option<&'a Value> {
        let empty = |v: &Value| {
            matches!(v, Value::Null) || matches!(v, Value::String(s) if s.trim().is_empty())
        };
        self.map
            .get(name)
            .filter(|v| !empty(v))
            .or_else(|| self.fallback.and_then(|m| m.get(name)))
    }

    /// The text of `name` with its variables replaced; `None` when empty. A number is its
    /// digits.
    fn text(&self, name: &str) -> Option<String> {
        let text = match self.value(name)? {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(true) => "true".to_owned(),
            _ => return None,
        };
        let text = self.ctx.expand(text.trim());
        let text = text.trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// The text of `name`, or `default` when the field is empty.
    fn or(&self, name: &str, default: &str) -> Option<String> {
        self.text(name)
            .or_else(|| (!default.trim().is_empty()).then(|| default.to_owned()))
    }

    /// The number of `name`: whole numbers stay whole.
    fn number(&self, name: &str) -> Option<Value> {
        let text = self.text(name)?;
        let n: f64 = text.replace(',', ".").parse().ok()?;
        if !n.is_finite() {
            return None;
        }
        Some(if n.fract() == 0.0 && n.abs() < 9.0e15 {
            #[allow(clippy::cast_possible_truncation)]
            Value::from(n as i64)
        } else {
            Value::from(n)
        })
    }

    /// The lines of `name`, each trimmed, with its variables replaced.
    fn lines(&self, name: &str) -> Vec<Value> {
        let Some(Value::String(text)) = self.value(name) else {
            return Vec::new();
        };
        text.lines()
            .map(|line| self.ctx.expand(line.trim()).trim().to_owned())
            .filter(|line| !line.is_empty())
            .map(Value::String)
            .collect()
    }

    /// The rows of the repeater `name`.
    fn rows(&self, name: &str) -> Vec<Data<'a>> {
        match self.map.get(name) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(map) => Some(Data {
                        map,
                        fallback: None,
                        ctx: self.ctx,
                    }),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn s(text: Option<String>) -> Value {
    text.map_or(Value::Null, Value::String)
}

fn url_value(text: Option<String>) -> Value {
    s(text)
}

/// An object of `kind` with the `pairs`.
fn node<const N: usize>(kind: &str, pairs: [(&str, Value); N]) -> Value {
    let mut map = Map::new();
    map.insert("@type".to_owned(), Value::String(kind.to_owned()));
    for (key, value) in pairs {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

fn named(kind: &str, name: Option<String>, url: Option<String>) -> Value {
    match (&name, &url) {
        (None, None) => Value::Null,
        _ => node(kind, [("name", s(name)), ("url", url_value(url))]),
    }
}

fn offer(
    price: Option<Value>,
    currency: Option<String>,
    availability: Option<String>,
    url: Option<String>,
    valid_until: Option<String>,
) -> Value {
    if price.is_none() {
        return Value::Null;
    }
    node(
        "Offer",
        [
            ("price", price.unwrap_or(Value::Null)),
            ("priceCurrency", s(currency)),
            (
                "availability",
                s(availability.map(|a| format!("https://schema.org/{a}"))),
            ),
            ("url", url_value(url)),
            ("priceValidUntil", s(valid_until)),
        ],
    )
}

fn aggregate_rating(value: Option<Value>, count: Option<Value>) -> Value {
    match value {
        None => Value::Null,
        Some(value) => node(
            "AggregateRating",
            [
                ("ratingValue", value),
                ("ratingCount", count.unwrap_or(Value::Null)),
            ],
        ),
    }
}

fn article(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let kind = d
        .text("article_type")
        .unwrap_or_else(|| "Article".to_owned());
    node(
        &kind,
        [
            ("headline", s(d.or("headline", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            (
                "author",
                named("Person", d.or("author", &ctx.author), d.text("author_url")),
            ),
            (
                "publisher",
                named("Organization", d.or("publisher", &ctx.site_name), None),
            ),
            ("datePublished", s(d.or("date_published", &ctx.published))),
            ("dateModified", s(d.or("date_modified", &ctx.modified))),
            (
                "mainEntityOfPage",
                if ctx.url.is_empty() {
                    Value::Null
                } else {
                    json!({"@type": "WebPage", "@id": ctx.url})
                },
            ),
        ],
    )
}

/// The days of WordPress and schema.org's `dayOfWeek`.
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The opening hours of `lines` (`Monday 09:00-17:00`, `Mon-Fri 9:00-17:00`) as
/// `OpeningHoursSpecification` objects. A line that is not a day (or a range of days) and two
/// times is left out.
pub(crate) fn opening_hours(lines: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    for line in lines {
        let Some((days, times)) = line.rsplit_once(' ') else {
            continue;
        };
        let Some((opens, closes)) = times.split_once('-') else {
            continue;
        };
        let day_index = |name: &str| {
            let name = name.trim().to_ascii_lowercase();
            DAYS.iter()
                .position(|d| name.len() >= 3 && d.to_ascii_lowercase().starts_with(&name))
        };
        let selected: Vec<usize> = match days.split_once('-') {
            Some((a, b)) => match (day_index(a), day_index(b)) {
                (Some(a), Some(b)) if a <= b => (a..=b).collect(),
                _ => continue,
            },
            None => match day_index(days) {
                Some(i) => vec![i],
                None => continue,
            },
        };
        out.push(json!({
            "@type": "OpeningHoursSpecification",
            "dayOfWeek": selected.iter().map(|i| DAYS[*i]).collect::<Vec<_>>(),
            "opens": opens.trim(),
            "closes": closes.trim(),
        }));
    }
    out
}

fn local_business(row: &Data<'_>) -> Value {
    // A location of the Local SEO screen fills what the row leaves empty.
    let location = row
        .number("location")
        .and_then(|n| n.as_u64())
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| row.ctx.locations.get(n));
    let d = &Data {
        map: row.map,
        fallback: location,
        ctx: row.ctx,
    };
    let ctx = d.ctx;
    let kind = d
        .text("business_type")
        .unwrap_or_else(|| "LocalBusiness".to_owned());
    let address = {
        let parts = [
            ("streetAddress", d.text("street")),
            ("addressLocality", d.text("locality")),
            ("addressRegion", d.text("region")),
            ("postalCode", d.text("postal_code")),
            ("addressCountry", d.text("country")),
        ];
        if parts.iter().all(|(_, v)| v.is_none()) {
            Value::Null
        } else {
            let mut map = Map::new();
            map.insert("@type".into(), Value::String("PostalAddress".into()));
            for (key, value) in parts {
                if let Some(value) = value {
                    map.insert(key.into(), Value::String(value));
                }
            }
            Value::Object(map)
        }
    };
    let geo = match (d.number("latitude"), d.number("longitude")) {
        (Some(lat), Some(lng)) => node("GeoCoordinates", [("latitude", lat), ("longitude", lng)]),
        _ => Value::Null,
    };
    let hours: Vec<String> = d
        .lines("opening_hours")
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    node(
        &kind,
        [
            ("name", s(d.or("name", &ctx.site_name))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("url", s(d.or("url", &ctx.url))),
            ("logo", s(d.text("logo"))),
            ("sameAs", Value::Array(d.lines("same_as"))),
            ("telephone", s(d.text("telephone"))),
            ("email", s(d.text("email"))),
            ("priceRange", s(d.text("price_range"))),
            ("address", address),
            ("geo", geo),
            (
                "openingHoursSpecification",
                Value::Array(opening_hours(&hours)),
            ),
        ],
    )
}

fn service(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    node(
        "Service",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("serviceType", s(d.text("service_type"))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            (
                "provider",
                named(
                    "Organization",
                    d.or("provider", &ctx.site_name),
                    d.text("provider_url"),
                ),
            ),
            ("areaServed", s(d.text("area_served"))),
            (
                "offers",
                offer(
                    d.number("price"),
                    d.text("currency"),
                    None,
                    d.text("url"),
                    None,
                ),
            ),
            ("url", s(d.or("url", &ctx.url))),
        ],
    )
}

fn how_to(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let steps: Vec<Value> = d
        .rows("steps")
        .iter()
        .map(|step| {
            node(
                "HowToStep",
                [
                    ("name", s(step.text("name"))),
                    ("text", s(step.text("text"))),
                    ("image", s(step.text("image"))),
                    ("url", s(step.text("url"))),
                ],
            )
        })
        .collect();
    node(
        "HowTo",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("totalTime", s(d.text("total_time"))),
            ("step", Value::Array(steps)),
        ],
    )
}

fn faq(d: &Data<'_>) -> Value {
    let questions: Vec<Value> = d
        .rows("questions")
        .iter()
        .filter_map(|row| {
            let question = row.text("question")?;
            let answer = row.text("answer")?;
            Some(node(
                "Question",
                [
                    ("name", Value::String(question)),
                    (
                        "acceptedAnswer",
                        node("Answer", [("text", Value::String(answer))]),
                    ),
                ],
            ))
        })
        .collect();
    node("FAQPage", [("mainEntity", Value::Array(questions))])
}

fn course(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    node(
        "Course",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            (
                "provider",
                named(
                    "Organization",
                    d.or("provider", &ctx.site_name),
                    d.text("provider_url"),
                ),
            ),
            ("url", s(d.or("url", &ctx.url))),
        ],
    )
}

fn recipe(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let instructions: Vec<Value> = d
        .rows("instructions")
        .iter()
        .map(|row| node("HowToStep", [("text", s(row.text("text")))]))
        .collect();
    let nutrition = match d.text("calories") {
        Some(calories) => node(
            "NutritionInformation",
            [("calories", Value::String(calories))],
        ),
        None => Value::Null,
    };
    node(
        "Recipe",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("author", named("Person", d.or("author", &ctx.author), None)),
            ("datePublished", s(non_empty(&ctx.published))),
            ("prepTime", s(d.text("prep_time"))),
            ("cookTime", s(d.text("cook_time"))),
            ("totalTime", s(d.text("total_time"))),
            ("recipeYield", s(d.text("yield"))),
            ("recipeCategory", s(d.text("category"))),
            ("recipeCuisine", s(d.text("cuisine"))),
            ("nutrition", nutrition),
            ("recipeIngredient", Value::Array(d.lines("ingredients"))),
            ("recipeInstructions", Value::Array(instructions)),
            (
                "aggregateRating",
                aggregate_rating(d.number("rating_value"), d.number("rating_count")),
            ),
        ],
    )
}

fn non_empty(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_owned())
}

fn software(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let kind = d
        .text("app_type")
        .unwrap_or_else(|| "SoftwareApplication".to_owned());
    node(
        &kind,
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("operatingSystem", s(d.text("operating_system"))),
            ("applicationCategory", s(d.text("category"))),
            (
                "offers",
                offer(d.number("price"), d.text("currency"), None, None, None),
            ),
            (
                "aggregateRating",
                aggregate_rating(d.number("rating_value"), d.number("rating_count")),
            ),
        ],
    )
}

fn video(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    node(
        "VideoObject",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("thumbnailUrl", s(d.or("thumbnail_url", &ctx.image))),
            ("contentUrl", s(d.text("content_url"))),
            ("embedUrl", s(d.text("embed_url"))),
            ("uploadDate", s(d.or("upload_date", &ctx.published))),
            ("duration", s(d.text("duration"))),
        ],
    )
}

fn event(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let location = match (d.text("location_name"), d.text("location_address")) {
        (None, None) => Value::Null,
        (name, address) => node("Place", [("name", s(name)), ("address", s(address))]),
    };
    node(
        "Event",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("startDate", s(d.text("start_date"))),
            ("endDate", s(d.text("end_date"))),
            (
                "eventStatus",
                s(d.text("status").map(|v| format!("https://schema.org/{v}"))),
            ),
            (
                "eventAttendanceMode",
                s(d.text("attendance_mode")
                    .map(|v| format!("https://schema.org/{v}"))),
            ),
            ("location", location),
            (
                "organizer",
                named("Organization", d.text("organizer"), None),
            ),
            (
                "offers",
                offer(
                    d.number("price"),
                    d.text("currency"),
                    d.text("availability"),
                    d.text("ticket_url"),
                    None,
                ),
            ),
        ],
    )
}

fn product(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    node(
        "Product",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("sku", s(d.text("sku"))),
            ("gtin", s(d.text("gtin"))),
            ("mpn", s(d.text("mpn"))),
            ("brand", named("Brand", d.text("brand"), None)),
            (
                "offers",
                offer(
                    d.number("price"),
                    d.text("currency"),
                    d.text("availability"),
                    d.or("url", &ctx.url),
                    d.text("price_valid_until"),
                ),
            ),
            (
                "aggregateRating",
                aggregate_rating(d.number("rating_value"), d.number("rating_count")),
            ),
        ],
    )
}

fn job_posting(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let location = {
        let parts = [
            ("addressLocality", d.text("locality")),
            ("addressRegion", d.text("region")),
            ("addressCountry", d.text("country")),
        ];
        if parts.iter().all(|(_, v)| v.is_none()) {
            Value::Null
        } else {
            let mut address = Map::new();
            address.insert("@type".into(), Value::String("PostalAddress".into()));
            for (key, value) in parts {
                if let Some(value) = value {
                    address.insert(key.into(), Value::String(value));
                }
            }
            node("Place", [("address", Value::Object(address))])
        }
    };
    let salary = {
        let (min, max) = (d.number("salary_min"), d.number("salary_max"));
        if min.is_none() && max.is_none() {
            Value::Null
        } else {
            node(
                "MonetaryAmount",
                [
                    ("currency", s(d.text("salary_currency"))),
                    (
                        "value",
                        node(
                            "QuantitativeValue",
                            [
                                ("minValue", min.unwrap_or(Value::Null)),
                                ("maxValue", max.unwrap_or(Value::Null)),
                                ("unitText", s(d.text("salary_unit"))),
                            ],
                        ),
                    ),
                ],
            )
        }
    };
    node(
        "JobPosting",
        [
            ("title", s(d.or("title", &ctx.title))),
            ("description", s(d.or("description", &ctx.description))),
            ("datePosted", s(d.or("date_posted", &ctx.published))),
            ("validThrough", s(d.text("valid_through"))),
            ("employmentType", s(d.text("employment_type"))),
            (
                "hiringOrganization",
                named(
                    "Organization",
                    d.or("organization", &ctx.site_name),
                    d.text("organization_url"),
                ),
            ),
            ("jobLocation", location),
            ("jobLocationType", s(d.text("remote"))),
            ("baseSalary", salary),
        ],
    )
}

fn review(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let item_kind = d.text("item_type").unwrap_or_else(|| "Thing".to_owned());
    let rating = match d.number("rating_value") {
        None => Value::Null,
        Some(value) => node(
            "Rating",
            [
                ("ratingValue", value),
                ("bestRating", d.number("best_rating").unwrap_or(Value::Null)),
                (
                    "worstRating",
                    d.number("worst_rating").unwrap_or(Value::Null),
                ),
            ],
        ),
    };
    node(
        "Review",
        [
            (
                "itemReviewed",
                named(&item_kind, d.or("item_name", &ctx.title), None),
            ),
            ("author", named("Person", d.or("author", &ctx.author), None)),
            ("reviewRating", rating),
            ("datePublished", s(d.or("date_published", &ctx.published))),
            ("reviewBody", s(d.text("body"))),
        ],
    )
}

fn profile_page(d: &Data<'_>) -> Value {
    let ctx = d.ctx;
    let person = node(
        "Person",
        [
            ("name", s(d.or("name", &ctx.title))),
            ("jobTitle", s(d.text("job_title"))),
            ("description", s(d.or("description", &ctx.description))),
            ("image", s(d.or("image", &ctx.image))),
            ("sameAs", Value::Array(d.lines("same_as"))),
        ],
    );
    node(
        "ProfilePage",
        [
            ("dateCreated", s(d.or("date_created", &ctx.published))),
            ("dateModified", s(d.or("date_modified", &ctx.modified))),
            ("mainEntity", person),
        ],
    )
}

/// The author's JSON-LD: one object or a list of objects, the variables replaced in every text.
/// Text that is not valid JSON, or not an object or a list of objects, makes nothing.
fn custom(d: &Data<'_>) -> Value {
    let Some(Value::String(text)) = d.map.get("json") else {
        return Value::Null;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return Value::Null;
    };
    fn replace(value: Value, ctx: &SchemaContext) -> Value {
        match value {
            Value::String(text) => Value::String(ctx.expand(&text)),
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|v| replace(v, ctx)).collect())
            }
            Value::Object(map) => {
                Value::Object(map.into_iter().map(|(k, v)| (k, replace(v, ctx))).collect())
            }
            other => other,
        }
    }
    match replace(parsed, d.ctx) {
        Value::Object(map) => Value::Object(map),
        Value::Array(items) => {
            Value::Array(items.into_iter().filter(|item| item.is_object()).collect())
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_date_is_read_back_in_the_form_it_was_written() {
        let slug = schema_types()
            .iter()
            .find(|t| t.props.iter().any(|p| p.name == "date_posted"))
            .unwrap()
            .slug;
        let rows = rows_from_field(&json!([
            {"acf_fc_layout": slug, "date_posted": "20261115"},
            {"type": "faq", "data": {"questions": []}},
        ]));
        assert_eq!(rows[0].kind, slug);
        assert_eq!(rows[0].data["date_posted"], json!("2026-11-15"));
        // A row in the older shape is read as it was.
        assert_eq!(rows[1].kind, "faq");
    }

    fn ctx() -> SchemaContext {
        SchemaContext {
            site_name: "Site".into(),
            url: "https://example.test/hello/".into(),
            title: "Hello".into(),
            description: "About hello".into(),
            published: "2026-11-01T10:00:00+00:00".into(),
            author: "Ann".into(),
            ..SchemaContext::default()
        }
    }

    #[test]
    fn an_empty_article_takes_the_pages_values() {
        let rows = [SchemaRow::new("article", json!({}))];
        let schemas = build_schemas(&rows, &ctx());
        assert_eq!(schemas.len(), 1);
        let a = &schemas[0];
        assert_eq!(a["@context"], "https://schema.org");
        assert_eq!(a["@type"], "Article");
        assert_eq!(a["headline"], "Hello");
        assert_eq!(a["author"]["name"], "Ann");
        assert_eq!(a["publisher"]["name"], "Site");
        assert_eq!(a["@id"], "https://example.test/hello/#article");
    }

    #[test]
    fn zero_stays_and_empty_values_go() {
        let rows = [SchemaRow::new(
            "product",
            json!({"name": "P", "price": "0", "currency": "USD", "sku": "  "}),
        )];
        let p = &build_schemas(&rows, &ctx())[0];
        assert_eq!(p["offers"]["price"], 0);
        assert!(p.get("sku").is_none());
    }

    #[test]
    fn a_faq_needs_a_question_and_an_answer() {
        let rows = [SchemaRow::new(
            "faq",
            json!({"questions": [{"question": "Q1", "answer": "A1"}, {"question": "Q2"}]}),
        )];
        let f = &build_schemas(&rows, &ctx())[0];
        assert_eq!(f["@type"], "FAQPage");
        assert_eq!(f["mainEntity"].as_array().unwrap().len(), 1);
        assert_eq!(f["mainEntity"][0]["acceptedAnswer"]["text"], "A1");
    }

    #[test]
    fn a_schema_with_nothing_to_say_makes_nothing() {
        let rows = [SchemaRow::new("faq", json!({}))];
        assert!(build_schemas(&rows, &ctx()).is_empty());
    }

    #[test]
    fn the_custom_block_is_the_authors_json_with_variables() {
        let rows = [SchemaRow::new(
            "custom",
            json!({"json": "{\"@type\":\"Thing\",\"name\":\"%%post_title%%\"}"}),
        )];
        let c = &build_schemas(&rows, &ctx())[0];
        assert_eq!(c["name"], "Hello");
        let bad = [SchemaRow::new("custom", json!({"json": "{nope"}))];
        assert!(build_schemas(&bad, &ctx()).is_empty());
    }

    #[test]
    fn two_schemas_of_a_type_get_two_ids() {
        let rows = [
            SchemaRow::new(
                "faq",
                json!({"questions": [{"question": "a", "answer": "b"}]}),
            ),
            SchemaRow::new(
                "faq",
                json!({"questions": [{"question": "c", "answer": "d"}]}),
            ),
        ];
        let out = build_schemas(&rows, &ctx());
        assert_eq!(out[0]["@id"], "https://example.test/hello/#faq");
        assert_eq!(out[1]["@id"], "https://example.test/hello/#faq-2");
    }

    #[test]
    fn script_tags_cannot_close_the_tag() {
        let tags = script_tags(&[json!({"name": "</script><b>&"})]);
        assert!(!tags.contains("</script><b>"));
        assert!(tags.contains("\\u003c/script\\u003e"));
        let json = tags
            .trim_start_matches("<script type=\"application/ld+json\">")
            .trim_end()
            .trim_end_matches("</script>");
        let back: Value = serde_json::from_str(json).unwrap();
        assert_eq!(back["name"], "</script><b>&");
    }

    #[test]
    fn opening_hours_read_days_and_ranges() {
        let hours = opening_hours(&[
            "Monday 09:00-17:00".to_owned(),
            "Sat-Sun 10:00-14:00".to_owned(),
            "nonsense".to_owned(),
        ]);
        assert_eq!(hours.len(), 2);
        assert_eq!(hours[1]["dayOfWeek"], json!(["Saturday", "Sunday"]));
    }

    #[test]
    fn every_type_has_an_editor_and_unique_names() {
        for kind in schema_types() {
            let mut names: Vec<&str> = kind.props.iter().map(|p| p.name).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), kind.props.len(), "{}", kind.slug);
        }
        assert_eq!(schema_types().len(), 15);
        assert_eq!(schema_fields().len(), 1);
    }
}
