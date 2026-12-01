//! The SEO titles and metas, and the XML sitemap settings, over REST (Mission Control's own
//! routes, with no WordPress equivalent): `/mc-json/mc/v2/seo/titles` (`GET` and `PUT`) and
//! `/mc-json/mc/v2/seo/sitemaps` (`GET`). They are the records SEO > Titles and metas and SEO >
//! XML sitemaps keep, so either side sees the other's change. Only a user with `manage_options`
//! may read or write them.

use orbit_orm::Database;
use serde_json::{Value, json};

use super::params::Params;
use super::shared::authorization_status;
use super::{RestError, RestResponse};
use crate::content::{sanitize_text_field, set_option};
use crate::seo::meta::{OPTION as TITLES_OPTION, Titles};
use crate::seo::sitemaps::Settings as SitemapSettings;
use crate::users::{UserCaps, can};

/// One request to the SEO settings controller.
pub struct SeoSettingsController<'a> {
    /// The database.
    pub db: &'a Database,
    /// The current user's capabilities: a visitor's (id 0, no role) when nobody signed in.
    pub user: &'a UserCaps,
}

impl SeoSettingsController<'_> {
    /// `GET /mc/v2/seo/titles`: the titles and metas, as SEO > Titles and metas keeps them.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, or `rest_database_error` (500).
    pub async fn titles(&self) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let titles = Titles::load(self.db).await.map_err(database_error)?;
        Ok(RestResponse::ok(titles_json(&titles)))
    }

    /// `PUT /mc/v2/seo/titles`: updates the fields the parameters send (`template`,
    /// `description`, `separator`, `og_image`, `twitter_card_size` and `search_noindex`); the
    /// others keep their values. Answers as [`titles`](Self::titles).
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, `rest_invalid_param` (400) when a field is not
    /// of its type (nothing is saved), or `rest_database_error` (500).
    pub async fn update_titles(&self, params: &Params) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        // Every field is checked before anything is read or saved.
        let text = |name: &str| -> Result<Option<String>, RestError> {
            match params.get(name) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(sanitize_text_field(s))),
                Some(_) => Err(invalid(name)),
            }
        };
        let template = text("template")?;
        let description = text("description")?;
        let separator = text("separator")?;
        let og_image = text("og_image")?;
        let twitter_card_size = text("twitter_card_size")?;
        let search_noindex = match params.get("search_noindex") {
            None => None,
            Some(Value::Bool(flag)) => Some(*flag),
            Some(_) => return Err(invalid("search_noindex")),
        };

        let mut titles = Titles::load(self.db).await.map_err(database_error)?;
        for (field, value) in [
            (&mut titles.template, template),
            (&mut titles.description, description),
            (&mut titles.separator, separator),
            (&mut titles.og_image, og_image),
            (&mut titles.twitter_card_size, twitter_card_size),
        ] {
            if let Some(value) = value {
                *field = value;
            }
        }
        if let Some(flag) = search_noindex {
            titles.search_noindex = flag;
        }
        // The stored value is read back the way the screen reads it, so an empty template or an
        // unknown card size gets the default, as it does on the screen.
        let titles = Titles::from_value(Some(&titles.to_value()));
        set_option(self.db, TITLES_OPTION, &titles.to_value())
            .await
            .map_err(|_| {
                RestError::new(
                    "rest_database_error",
                    "The settings could not be saved.",
                    500,
                )
            })?;
        Ok(RestResponse::ok(titles_json(&titles)))
    }

    /// `GET /mc/v2/seo/sitemaps`: the XML sitemap settings, as SEO > XML sitemaps keeps them.
    /// They are read here, not written.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, or `rest_database_error` (500).
    pub async fn sitemaps(&self) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let settings = SitemapSettings::load(self.db)
            .await
            .map_err(database_error)?;
        Ok(RestResponse::ok(settings.to_value()))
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

fn invalid(field: &str) -> RestError {
    RestError::new(
        "rest_invalid_param",
        format!("Invalid parameter(s): {field}"),
        400,
    )
}

fn database_error(_: orbit_orm::Error) -> RestError {
    RestError::new(
        "rest_database_error",
        "The settings could not be read.",
        500,
    )
}

fn titles_json(titles: &Titles) -> Value {
    let mut value = titles.to_value();
    value["saved"] = json!(titles.saved);
    value
}
