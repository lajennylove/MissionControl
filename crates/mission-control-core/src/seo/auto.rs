//! Automatic schemas: rules that give schemas to every post or term they match, without editing
//! each one.
//!
//! A rule has a title, an on/off switch, conditions and the schemas it gives (the same rows the
//! post editor holds). The conditions are an or-list of and-groups, as a field group's location:
//! the rule applies when any group has all its conditions true. A condition is a parameter, an
//! operator and a value:
//!
//! | Parameter | Value | True for |
//! | --- | --- | --- |
//! | `post_type` | a post type, `post` | a post of that type |
//! | `taxonomy` | a taxonomy, `category` | a post with a term of it; a term archive of it |
//! | `term` | `taxonomy:slug`, `category:news` | a post with that term; that term's archive |
//! | `post` | a post id | that post |
//!
//! `is` and `is not` as ACF's location rules: a parameter the page does not have (`post_type` on a
//! term archive) is false with either operator. A rule with no group, or an empty group, never
//! applies. The rules are the option [`RULES_OPTION`].
//!
//! A schema the post or term holds itself replaces the automatic one of the same type (a
//! custom block is never replaced).

use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use super::front::{Subject, readable};
use super::schema::SchemaRow;
use crate::content::{Taxonomy, get_option};
use crate::types::Registry;

/// The option that holds the rules.
pub const RULES_OPTION: &str = "mc_seo_schema_rules";

/// What a condition tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// The post's type.
    PostType,
    /// A taxonomy of the post, or of the term archive.
    Taxonomy,
    /// A term of the post, or the term archive.
    Term,
    /// The post's id.
    Post,
}

impl Param {
    /// The parameter named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "post_type" => Self::PostType,
            "taxonomy" => Self::Taxonomy,
            "term" => Self::Term,
            "post" => Self::Post,
            _ => return None,
        })
    }
}

/// One condition: `param` is (or is not) `value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    /// What it tests.
    pub param: Param,
    /// Whether the test is negated (`is not`).
    pub negated: bool,
    /// The value tested.
    pub value: String,
}

/// An automatic schema rule.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// The rule's title, for the list of rules.
    pub title: String,
    /// Whether the rule is in use.
    pub active: bool,
    /// The or-list of and-groups.
    pub groups: Vec<Vec<Condition>>,
    /// The schemas the rule gives.
    pub schemas: Vec<SchemaRow>,
}

/// What the rules test: the page's post, or term archive, and the terms of the post.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The post's id, for a post.
    pub post_id: Option<i64>,
    /// The post's type, for a post.
    pub post_type: Option<String>,
    /// The terms: the post's, or the one of a term archive, as `(taxonomy, slug)`.
    pub terms: Vec<(String, String)>,
    /// Whether the page is a term archive.
    pub is_term: bool,
}

impl Condition {
    fn evaluate(&self, page: &Page) -> bool {
        let result = match self.param {
            Param::PostType => match &page.post_type {
                Some(post_type) => *post_type == self.value,
                None => return false,
            },
            Param::Post => match page.post_id {
                Some(id) => self.value.trim().parse::<i64>().is_ok_and(|v| v == id),
                None => return false,
            },
            Param::Taxonomy => {
                if page.post_id.is_none() && !page.is_term {
                    return false;
                }
                page.terms
                    .iter()
                    .any(|(taxonomy, _)| *taxonomy == self.value)
            }
            Param::Term => {
                if page.post_id.is_none() && !page.is_term {
                    return false;
                }
                let Some((taxonomy, slug)) = self.value.split_once(':') else {
                    return false;
                };
                page.terms
                    .iter()
                    .any(|(t, s)| t == taxonomy.trim() && s == slug.trim())
            }
        };
        result != self.negated
    }
}

impl Rule {
    /// Whether the rule applies to `page`.
    pub fn applies(&self, page: &Page) -> bool {
        self.active
            && self
                .groups
                .iter()
                .any(|group| !group.is_empty() && group.iter().all(|c| c.evaluate(page)))
    }

    /// Whether a condition needs the terms of the page.
    fn needs_terms(&self) -> bool {
        self.groups
            .iter()
            .flatten()
            .any(|c| matches!(c.param, Param::Taxonomy | Param::Term))
    }

    /// The rule as the option stores it.
    pub fn to_value(&self) -> Value {
        json!({
            "title": self.title,
            "disabled": !self.active,
            "conditions": self.groups.iter().map(|group| json!({
                "rules": group.iter().map(|c| json!({
                    "param": match c.param {
                        Param::PostType => "post_type",
                        Param::Taxonomy => "taxonomy",
                        Param::Term => "term",
                        Param::Post => "post",
                    },
                    "operator": if c.negated { "is_not" } else { "is" },
                    "value": c.value,
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>(),
            "schemas": self.schemas.iter().map(SchemaRow::to_value).collect::<Vec<_>>(),
        })
    }

    /// A rule read from the option's JSON, or `None` when it is not an object. A condition with
    /// a parameter this build does not know is left out, so its group is smaller (a group
    /// emptied this way never applies).
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let text = |v: Option<&Value>| match v {
            Some(Value::String(s)) => s.trim().to_owned(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let disabled = match object.get("disabled") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => matches!(s.as_str(), "1" | "true" | "on"),
            Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
            _ => false,
        };
        let active = !disabled;
        let groups = object
            .get("conditions")
            .and_then(Value::as_array)
            .map(|groups| {
                groups
                    .iter()
                    .map(|group| {
                        group
                            .get("rules")
                            .and_then(Value::as_array)
                            .map(|rules| {
                                rules
                                    .iter()
                                    .filter_map(|rule| {
                                        Some(Condition {
                                            param: Param::parse(&text(rule.get("param")))?,
                                            negated: text(rule.get("operator")) == "is_not",
                                            value: text(rule.get("value")),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            title: text(object.get("title")),
            active,
            groups,
            schemas: object
                .get("schemas")
                .map(SchemaRow::from_value)
                .unwrap_or_default(),
        })
    }
}

/// The rules of the option.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn load_rules(db: &Database) -> Result<Vec<Rule>, Error> {
    let stored = readable(get_option(db, RULES_OPTION).await)?;
    let Some(Value::Array(items)) = stored else {
        return Ok(Vec::new());
    };
    Ok(items.iter().filter_map(Rule::from_value).collect())
}

/// The terms of the post `id` of type `post_type`, as `(taxonomy, slug)`: categories, tags and
/// the custom taxonomies of the type.
async fn post_terms(
    db: &Database,
    registry: Option<&Registry>,
    id: i64,
    post_type: &str,
) -> Result<Vec<(String, String)>, Error> {
    use crate::content::Post;
    use orbit_orm::Model;
    let Some(post) = Post::query().find(db, id).await? else {
        return Ok(Vec::new());
    };
    let mut taxonomies = vec![Taxonomy::CATEGORY, Taxonomy::POST_TAG];
    if let Some(registry) = registry {
        taxonomies.extend(
            registry
                .all_taxonomies()
                .iter()
                .filter(|def| def.object_type.iter().any(|t| t == post_type))
                .map(|def| def.to_taxonomy()),
        );
    }
    let mut out = Vec::new();
    for taxonomy in taxonomies.iter().filter(|t| t.is_for(post_type)) {
        for term in post.terms(db, taxonomy).await? {
            out.push((term.taxonomy, term.slug));
        }
    }
    Ok(out)
}

/// The term of the term archive `term_id` of `taxonomy`.
async fn archive_term(
    db: &Database,
    taxonomy: &str,
    term_id: i64,
) -> Result<Vec<(String, String)>, Error> {
    let taxonomy = Taxonomy::builtin(taxonomy)
        .unwrap_or_else(|| Taxonomy::new(taxonomy.to_owned(), false, Vec::new()));
    Ok(crate::content::terms_by_term_id(db, &taxonomy, &[term_id])
        .await?
        .into_iter()
        .map(|t| (t.taxonomy, t.slug))
        .collect())
}

/// The schemas the rules give to `subject`: those of each rule that applies, in order. The
/// terms are read only when a rule asks about them.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn rows_for(
    db: &Database,
    registry: Option<&Registry>,
    subject: &Subject,
) -> Result<Vec<SchemaRow>, Error> {
    if matches!(subject, Subject::Other) {
        return Ok(Vec::new());
    }
    let rules = load_rules(db).await?;
    let active: Vec<&Rule> = rules.iter().filter(|r| r.active).collect();
    if active.is_empty() {
        return Ok(Vec::new());
    }
    let mut page = Page::default();
    match subject {
        Subject::Post { id, post_type } => {
            page.post_id = Some(*id);
            page.post_type = Some(post_type.clone());
            if active.iter().any(|r| r.needs_terms()) {
                page.terms = post_terms(db, registry, *id, post_type).await?;
            }
        }
        Subject::Term { term_id, taxonomy } => {
            page.is_term = true;
            if active.iter().any(|r| r.needs_terms()) {
                page.terms = archive_term(db, taxonomy, *term_id).await?;
            }
        }
        Subject::Other => {}
    }
    Ok(active
        .into_iter()
        .filter(|rule| rule.applies(&page))
        .flat_map(|rule| rule.schemas.clone())
        .collect())
}

/// `manual` with the automatic `auto` rows added: an automatic schema is left out when the
/// post or term has one of its type itself (a custom block is always added).
pub fn merge(manual: Vec<SchemaRow>, auto: Vec<SchemaRow>) -> Vec<SchemaRow> {
    let mut rows = manual;
    let held: Vec<String> = rows.iter().map(|r| r.kind.clone()).collect();
    rows.extend(
        auto.into_iter()
            .filter(|row| row.kind == "custom" || !held.contains(&row.kind)),
    );
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(param: Param, negated: bool, value: &str) -> Condition {
        Condition {
            param,
            negated,
            value: value.to_owned(),
        }
    }

    fn post(post_type: &str, terms: &[(&str, &str)]) -> Page {
        Page {
            post_id: Some(7),
            post_type: Some(post_type.to_owned()),
            terms: terms
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
            is_term: false,
        }
    }

    fn rule(groups: Vec<Vec<Condition>>) -> Rule {
        Rule {
            title: "r".into(),
            active: true,
            groups,
            schemas: Vec::new(),
        }
    }

    #[test]
    fn and_inside_a_group_or_between_groups() {
        let r = rule(vec![
            vec![
                cond(Param::PostType, false, "post"),
                cond(Param::Term, false, "category:news"),
            ],
            vec![cond(Param::PostType, false, "page")],
        ]);
        assert!(r.applies(&post("post", &[("category", "news")])));
        assert!(!r.applies(&post("post", &[("category", "sport")])));
        assert!(r.applies(&post("page", &[])));
        assert!(!r.applies(&post("book", &[])));
    }

    #[test]
    fn is_not_and_a_parameter_the_page_lacks() {
        let r = rule(vec![vec![cond(Param::PostType, true, "page")]]);
        assert!(r.applies(&post("post", &[])));
        assert!(!r.applies(&post("page", &[])));
        let archive = Page {
            is_term: true,
            terms: vec![("category".into(), "news".into())],
            ..Page::default()
        };
        assert!(
            !r.applies(&archive),
            "no post type on an archive: false either way"
        );
        let r = rule(vec![vec![cond(Param::Taxonomy, false, "category")]]);
        assert!(r.applies(&archive));
        assert!(!rule(Vec::new()).applies(&archive));
        assert!(!rule(vec![Vec::new()]).applies(&archive));
    }

    #[test]
    fn rules_round_trip_through_the_option() {
        let r = Rule {
            title: "News".into(),
            active: true,
            groups: vec![vec![cond(Param::Term, true, "category:news")]],
            schemas: vec![SchemaRow::new("faq", json!({}))],
        };
        assert_eq!(Rule::from_value(&r.to_value()), Some(r));
    }

    #[test]
    fn a_manual_schema_replaces_the_automatic_one_of_its_type() {
        let merged = merge(
            vec![SchemaRow::new("article", json!({"headline": "mine"}))],
            vec![
                SchemaRow::new("article", json!({})),
                SchemaRow::new("faq", json!({})),
                SchemaRow::new("custom", json!({})),
            ],
        );
        let kinds: Vec<&str> = merged.iter().map(|r| r.kind.as_str()).collect();
        assert_eq!(kinds, ["article", "faq", "custom"]);
        assert_eq!(merged[0].data["headline"], "mine");
    }
}
