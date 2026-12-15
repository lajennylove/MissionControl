//! The SEO texts over REST (Mission Control's own routes, with no WordPress equivalent):
//! `/mc-json/mc/v2/seo/llms`, the text `/llms.txt` serves. Read and written by a user with
//! `manage_options`, as the settings are; anyone else gets `rest_forbidden`. The text is the one
//! the SEO > llms.txt screen saves, so either side sees the other's change.

use orbit_orm::Database;
use serde_json::{Value, json};

use super::params::Params;
use super::shared::authorization_status;
use super::{RestError, RestResponse};
use crate::seo::llms;
use crate::seo::robots::{self, Settings as RobotsSettings};
use crate::users::{UserCaps, can};

/// One request to the SEO texts controller.
pub struct SeoTextsController<'a> {
    /// The database.
    pub db: &'a Database,
    /// The current user's capabilities: a visitor's (id 0, no role) when nobody signed in.
    pub user: &'a UserCaps,
    /// The admin's address (`/mc-admin`), for robots.txt's default.
    pub admin_path: &'a str,
}

impl SeoTextsController<'_> {
    /// `GET /mc/v2/seo/llms`: the saved text (`saved` true), or the default the file serves.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, or `rest_database_error` (500).
    pub async fn llms_get(&self) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        self.llms_body().await
    }

    /// `POST` or `PUT /mc/v2/seo/llms` with `text`: saves it (empty goes back to the default),
    /// then answers as [`llms_get`](Self::llms_get).
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, `rest_invalid_param` (400) when `text` is not a
    /// string, or `rest_database_error` (500).
    pub async fn llms_update(&self, params: &Params) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let Some(Value::String(text)) = params.get("text") else {
            return Err(RestError::new(
                "rest_invalid_param",
                "Invalid parameter(s): text",
                400,
            ));
        };
        llms::save_text(self.db, text).await.map_err(|_| {
            RestError::new("rest_database_error", "The text could not be saved.", 500)
        })?;
        self.llms_body().await
    }

    /// `GET /mc/v2/seo/robots`: the saved text (`saved` true), or the default `/robots.txt` serves.
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, or `rest_database_error` (500).
    pub async fn robots_get(&self) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        self.robots_body().await
    }

    /// `POST` or `PUT /mc/v2/seo/robots` with `text`: saves it with `\n` line breaks (empty goes
    /// back to the default), then answers as [`robots_get`](Self::robots_get).
    ///
    /// # Errors
    ///
    /// `rest_forbidden` without `manage_options`, `rest_invalid_param` (400) when `text` is not a
    /// string, or `rest_database_error` (500).
    pub async fn robots_update(&self, params: &Params) -> Result<RestResponse, RestError> {
        self.check_permission()?;
        let Some(Value::String(text)) = params.get("text") else {
            return Err(RestError::new(
                "rest_invalid_param",
                "Invalid parameter(s): text",
                400,
            ));
        };
        let mut settings = RobotsSettings::load(self.db).await.map_err(|_| {
            RestError::new("rest_database_error", "The text could not be read.", 500)
        })?;
        settings.robots_txt = robots::normalize(text);
        settings.save(self.db).await.map_err(|_| {
            RestError::new("rest_database_error", "The text could not be saved.", 500)
        })?;
        self.robots_body().await
    }

    async fn robots_body(&self) -> Result<RestResponse, RestError> {
        let saved = RobotsSettings::load(self.db)
            .await
            .map_err(|_| RestError::new("rest_database_error", "The text could not be read.", 500))?
            .robots_txt;
        let saved_now = !saved.trim().is_empty();
        let text = robots::robots_txt(self.db, self.admin_path)
            .await
            .map_err(|_| {
                RestError::new("rest_database_error", "The text could not be read.", 500)
            })?;
        Ok(RestResponse::ok(json!({"text": text, "saved": saved_now})))
    }

    async fn llms_body(&self) -> Result<RestResponse, RestError> {
        let saved = llms::saved_text(self.db).await.map_err(|_| {
            RestError::new("rest_database_error", "The text could not be read.", 500)
        })?;
        let saved_now = !saved.trim().is_empty();
        let text = if saved_now {
            saved
        } else {
            llms::llms_txt(self.db).await.map_err(|_| {
                RestError::new("rest_database_error", "The text could not be read.", 500)
            })?
        };
        Ok(RestResponse::ok(json!({"text": text, "saved": saved_now})))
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
