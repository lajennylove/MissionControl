//! The redirect rules over REST (Mission Control's own routes, with no WordPress equivalent):
//! `/mc-json/mc/v2/seo/redirects`. Administrators (`manage_options`) list the rules, add one, and
//! delete one. The rules are the ones SEO > Redirections keeps; the front end applies them.

use orbit_orm::Database;
use serde_json::{Value, json};

use super::params::Params;
use super::shared::authorization_status;
use super::{RestError, RestResponse};
use crate::seo::redirects::{self, MatchType, NewRedirect, Redirect};
use crate::users::{UserCaps, can};

/// One request to the redirect rules controller.
pub struct SeoRedirectsController<'a> {
    /// The database.
    pub db: &'a Database,
    /// The current user's capabilities: a visitor's (id 0, no role) when nobody signed in.
    pub user: &'a UserCaps,
}

impl SeoRedirectsController<'_> {
    /// `GET /mc/v2/seo/redirects`: every rule, in the order they were made.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, or `rest_database_error` (500).
    pub async fn list(&self) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let rules = redirects::all(self.db).await.map_err(database_error)?;
        Ok(RestResponse::ok(Value::Array(
            rules.iter().map(rule_json).collect(),
        )))
    }

    /// `POST /mc/v2/seo/redirects`: adds the rule the parameters describe, and answers 201 with
    /// it. `source` is required; `target`, `status` (301 by default), `match_type` (`exact` by
    /// default), `category` and `enabled` (true by default) are optional.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, `rest_invalid_param` (400) for a rule that is
    /// not valid (the message names its problems), or `rest_database_error` (500).
    pub async fn create(&self, params: &Params) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let new = new_from(params)?;
        let problems = new.problems();
        if !problems.is_empty() {
            let message = problems
                .iter()
                .map(|(field, message)| format!("{field}: {message}"))
                .collect::<Vec<_>>()
                .join(" ");
            return Err(RestError::new(
                "rest_invalid_param",
                format!("Invalid parameter(s): {message}"),
                400,
            ));
        }
        let id = redirects::insert(self.db, &new)
            .await
            .map_err(database_error)?;
        let rule = redirects::find(self.db, id)
            .await
            .map_err(database_error)?
            .ok_or_else(RestError::internal)?;
        Ok(RestResponse {
            status: 201,
            body: rule_json(&rule),
            headers: Vec::new(),
        })
    }

    /// `DELETE /mc/v2/seo/redirects/{id}`: deletes the rule, and answers `deleted` true.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, `rest_not_found` (404) when there is no such
    /// rule, or `rest_database_error` (500).
    pub async fn delete(&self, id: i64) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        if !redirects::delete(self.db, id)
            .await
            .map_err(database_error)?
        {
            return Err(RestError::new(
                "rest_not_found",
                "The redirect was not found.",
                404,
            ));
        }
        Ok(RestResponse::ok(json!({"deleted": true, "id": id})))
    }

    /// `manage_options`, or `rest_forbidden`.
    fn check_permission(&self) -> Result<(), RestError> {
        if can(self.user, "manage_options", None) {
            Ok(())
        } else {
            Err(RestError::new(
                "rest_forbidden",
                "Sorry, you are not allowed to do that.",
                authorization_status(self.user),
            ))
        }
    }
}

fn database_error(_: orbit_orm::Error) -> RestError {
    RestError::new(
        "rest_database_error",
        "The redirect could not be read or saved.",
        500,
    )
}

fn rule_json(rule: &Redirect) -> Value {
    json!({
        "id": rule.id,
        "source": rule.source,
        "match_type": rule.match_type.slug(),
        "target": rule.target,
        "status": rule.status,
        "category": rule.category,
        "enabled": rule.enabled,
        "hits": rule.hits,
    })
}

/// The rule the parameters describe, with each field checked for its type.
fn new_from(params: &Params) -> Result<NewRedirect, RestError> {
    let invalid = |field: &str| {
        RestError::new(
            "rest_invalid_param",
            format!("Invalid parameter(s): {field}"),
            400,
        )
    };
    let text = |field: &str| -> Result<String, RestError> {
        match params.get(field) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(_) => Err(invalid(field)),
        }
    };
    let status = match params.get("status") {
        None | Some(Value::Null) => 301,
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| invalid("status"))?,
        Some(Value::String(s)) => s.trim().parse().map_err(|_| invalid("status"))?,
        Some(_) => return Err(invalid("status")),
    };
    let match_type = match params.get("match_type") {
        None | Some(Value::Null) => MatchType::Exact,
        Some(Value::String(s)) => MatchType::parse(s).ok_or_else(|| invalid("match_type"))?,
        Some(_) => return Err(invalid("match_type")),
    };
    let enabled = match params.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("enabled")),
    };
    Ok(NewRedirect {
        source: text("source")?,
        match_type,
        target: text("target")?,
        status,
        category: text("category")?,
        enabled,
    })
}
