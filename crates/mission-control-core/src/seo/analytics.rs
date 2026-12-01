//! The Google Analytics tracking code on the front end (SEOPress PRO's feature 16), printed the way
//! SEOPress prints it: the gtag.js loader, the `dataLayer` and `gtag` functions, the cross-domain
//! linker, the 404 event on an error page, then the `gtag('config')` call for the measurement ID
//! (`G-…`) saved on SEO > Google. [`register_head`] prints it through `mc_head()`, so every theme
//! gets it. Nothing is printed without a valid measurement ID.
//!
//! The settings are the Google record's own keys (`measurement_id`, `linker_domains`,
//! `not_found_tracking`), kept with the Search Console and Analytics reports on the same screen.

use std::sync::Arc;

use orbit_orm::{Database, Error};
use serde_json::{Value, json};

use crate::content::{MetaError, get_option};
use crate::front::HeadArgs;
use crate::hooks::names::MC_HEAD;
use crate::hooks::{Hooks, Owner};

/// The option the Google screen keeps its record in; the tracking settings are read from it.
pub const OPTION: &str = "mc_seo_google";

/// The priority of the tracking code's `mc_head` callback: after the robots tag (1) and the
/// titles and metas (2), before the feeds and the structured data (10), as SEOPress prints its
/// tag early in the head.
pub const HEAD_PRIORITY: i32 = 9;

/// The tracking settings of the Google record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tracking {
    /// The measurement ID (`G-` and letters and digits). Empty when tracking is off.
    pub measurement_id: String,
    /// The other domains of the cross-domain linker, in the order they were saved.
    pub linker_domains: Vec<String>,
    /// Whether a 404 page sends a `page_not_found` event (off by default, as in SEOPress).
    pub not_found_tracking: bool,
}

impl Tracking {
    /// The settings of a stored Google record.
    pub fn from_record(record: &Value) -> Self {
        let text = |key: &str| {
            record
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        Self {
            measurement_id: text("measurement_id"),
            linker_domains: parse_domains(&text("linker_domains")),
            not_found_tracking: record
                .get("not_found_tracking")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    /// The settings saved on SEO > Google; the defaults (tracking off) when none are saved.
    ///
    /// # Errors
    ///
    /// Fails with the database's error; a stored value that is not JSON gives the defaults.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        match get_option(db, OPTION).await {
            Ok(Some(record)) => Ok(Self::from_record(&record)),
            Ok(None) | Err(MetaError::InvalidJson(_)) => Ok(Self::default()),
            Err(MetaError::Database(e)) => Err(e),
        }
    }

    /// The tracking code for a page, or nothing when no valid measurement ID is saved. The
    /// `page_not_found` event is set only when `not_found` is true (the page is a 404) and the
    /// option is on; it is set before the config call, so it labels the page view.
    pub fn snippet(&self, not_found: bool) -> String {
        if !valid_measurement_id(&self.measurement_id) {
            return String::new();
        }
        let mut out = format!(
            "<script async src=\"https://www.googletagmanager.com/gtag/js?id={}\"></script>\n\
             <script>\n\
             window.dataLayer = window.dataLayer || [];\n\
             function gtag(){{dataLayer.push(arguments);}}\n",
            self.measurement_id
        );
        if !self.linker_domains.is_empty() {
            out.push_str(&format!(
                "gtag('set', 'linker', {});\n",
                script_json(&json!({"domains": self.linker_domains}).to_string())
            ));
        }
        out.push_str("gtag('js', new Date());\n");
        if not_found && self.not_found_tracking {
            out.push_str("gtag('set', {\"page_not_found\":\"true\"});\n");
        }
        out.push_str(&format!(
            "gtag('config', {});\n</script>",
            script_json(&json!(self.measurement_id).to_string())
        ));
        out
    }
}

/// Whether `id` is a Google Analytics 4 measurement ID: `G-` and up to 30 letters and digits.
pub fn valid_measurement_id(id: &str) -> bool {
    id.len() > 2
        && id.len() <= 32
        && id.starts_with("G-")
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The domains of the cross-domain linker, one or more per line or comma: each is trimmed,
/// lower-cased, and kept once, in order, when it is a host name (letters, digits, `.` and `-`).
/// Anything else is dropped.
pub fn parse_domains(text: &str) -> Vec<String> {
    let mut domains: Vec<String> = Vec::new();
    for part in text.split(['\n', ',']) {
        let domain = part.trim().to_ascii_lowercase();
        let is_host = !domain.is_empty()
            && domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        if is_host && !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    domains
}

/// A JSON value written into a script: the angle brackets and ampersands are escaped, so no
/// value can close the script element.
fn script_json(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

/// Registers the tracking code as an `mc_head` callback, owned by [`Owner::Frontend`]. A
/// database error is logged and prints nothing, as a callback cannot fail the page.
pub fn register_head(hooks: &Hooks, db: Arc<Database>) {
    hooks.mc_add_action_as(
        Owner::Frontend,
        MC_HEAD,
        move |args: Arc<HeadArgs>| {
            let db = Arc::clone(&db);
            async move {
                match Tracking::load(&db).await {
                    Ok(tracking) => args.out.print(tracking.snippet(args.page.is.not_found)),
                    Err(e) => {
                        log::error!("the Google Analytics tag of {} failed: {e}", args.page.path)
                    }
                }
            }
        },
        HEAD_PRIORITY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_measurement_id_is_accepted() {
        assert!(valid_measurement_id("G-TEST123"));
        assert!(!valid_measurement_id(""));
        assert!(!valid_measurement_id("G-"));
        assert!(!valid_measurement_id("UA-12345-1"));
        assert!(!valid_measurement_id("G-X\");alert(1);//"));
    }

    #[test]
    fn domains_are_trimmed_lower_cased_and_kept_once() {
        assert_eq!(
            parse_domains(" Shop.test, store.test\n  blog.test \n\nshop.test<script>"),
            vec!["shop.test", "store.test", "blog.test"]
        );
        assert!(parse_domains(" \n , ").is_empty());
    }

    #[test]
    fn no_snippet_without_a_valid_id() {
        assert_eq!(Tracking::default().snippet(true), "");
        let bad = Tracking {
            measurement_id: "G-x\");alert(1)".to_owned(),
            ..Tracking::default()
        };
        assert_eq!(bad.snippet(false), "");
    }

    #[test]
    fn linker_domains_cannot_close_the_script() {
        let tracking = Tracking {
            measurement_id: "G-TEST123".to_owned(),
            linker_domains: vec!["a.test".to_owned()],
            not_found_tracking: false,
        };
        let snippet = tracking.snippet(false);
        assert!(snippet.contains("gtag('set', 'linker', {\"domains\":[\"a.test\"]});"));
        assert_eq!(snippet.matches("</script>").count(), 2);
    }
}
