//! What a schema reads from the page it is for, and the `%%variables%%` of its texts.
//!
//! The variables are SEOPress's dynamic variables of the same names, so a schema written for
//! SEOPress keeps working: `%%post_title%%`, `%%post_url%%`, `%%post_excerpt%%`,
//! `%%post_date%%`, `%%post_date_iso8601%%`, `%%post_modified_date%%`,
//! `%%post_modified_iso8601%%`, `%%post_author%%`, `%%post_category%%`, `%%post_tag%%`,
//! `%%post_thumbnail_url%%`, `%%sitetitle%%`, `%%tagline%%`, `%%siteurl%%`,
//! `%%_category_title%%` and `%%_category_description%%` (a term's name and description). A name
//! that is not one of these is replaced with nothing, and a `0` stays a `0`.

/// What the page the schemas are for knows: the site, the page and the business's locations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SchemaContext {
    /// The site's title.
    pub site_name: String,
    /// The site's tagline.
    pub site_description: String,
    /// The site's address, with a trailing slash.
    pub site_url: String,
    /// The page's address.
    pub url: String,
    /// The post's title, or the term's name.
    pub title: String,
    /// The post's excerpt as plain text, or the term's description.
    pub description: String,
    /// The featured image's address, or empty.
    pub image: String,
    /// When the post was published, ISO 8601 (RFC 3339); empty for a term.
    pub published: String,
    /// When the post last changed, ISO 8601; empty for a term.
    pub modified: String,
    /// The post's date as the site shows it (`December 5, 2026`).
    pub date: String,
    /// The post's modified date as the site shows it.
    pub modified_date: String,
    /// The author's display name.
    pub author: String,
    /// The names of the post's categories.
    pub categories: Vec<String>,
    /// The names of the post's tags.
    pub tags: Vec<String>,
    /// Whether the page is a term's archive, not a post.
    pub is_term: bool,
    /// Whether the page is the site's front page.
    pub is_front_page: bool,
    /// The separator of the titles (`%%sep%%`), from SEO > Titles and metas.
    pub separator: String,
    /// The name of the post's primary category (`_seopress_robots_primary_cat`), or empty: it
    /// is the first of `%%category%%` then.
    pub primary_category: String,
    /// The business's locations (Local SEO): for each, the values of a LocalBusiness schema, by
    /// the schema editor's field names. Read when a LocalBusiness schema or the front page needs
    /// them.
    pub locations: Vec<serde_json::Map<String, serde_json::Value>>,
}

impl SchemaContext {
    /// The value of the variable `name`, or empty for a name that is not one.
    pub fn variable(&self, name: &str) -> String {
        match name {
            "post_title" => self.title.clone(),
            "post_url" => self.url.clone(),
            "post_excerpt" => self.description.clone(),
            "post_date" => self.date.clone(),
            "post_date_iso8601" => self.published.clone(),
            "post_modified_date" => self.modified_date.clone(),
            "post_modified_iso8601" => self.modified.clone(),
            "post_author" => self.author.clone(),
            "post_category" => self.categories.join(", "),
            "post_tag" => self.tags.join(", "),
            // The names of the SEO title templates (SEOPress's `%%title%%`, `%%sep%%` ...).
            "title" => self.title.clone(),
            "sitename" => self.site_name.clone(),
            "sitedesc" => self.site_description.clone(),
            "sep" => self.separator.clone(),
            "excerpt" => self.description.clone(),
            "date" => self.date.clone(),
            "category" => {
                if self.primary_category.is_empty() {
                    self.categories.join(", ")
                } else {
                    self.primary_category.clone()
                }
            }
            "tag" => self.tags.join(", "),
            "term_title" => self.title.clone(),
            "term_description" => self.description.clone(),
            "currentyear" => chrono::Utc::now().format("%Y").to_string(),
            "currentmonth" => chrono::Utc::now().format("%B").to_string(),
            "currentday" => chrono::Utc::now().format("%-d").to_string(),
            "currentdate" => chrono::Utc::now().format("%B %-d, %Y").to_string(),
            "post_thumbnail_url" => self.image.clone(),
            "sitetitle" => self.site_name.clone(),
            "tagline" => self.site_description.clone(),
            "siteurl" => self.site_url.trim_end_matches('/').to_owned(),
            "_category_title" => self.title.clone(),
            "_category_description" => self.description.clone(),
            _ => String::new(),
        }
    }

    /// `text` with each `%%variable%%` replaced by its value.
    pub fn expand(&self, text: &str) -> String {
        if !text.contains("%%") {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("%%") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            match after.find("%%") {
                Some(end)
                    if end > 0
                        && after[..end]
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
                {
                    out.push_str(&self.variable(&after[..end]));
                    rest = &after[end + 2..];
                }
                _ => {
                    out.push_str("%%");
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_replaced_and_unknown_ones_are_empty() {
        let ctx = SchemaContext {
            title: "Hello".into(),
            site_name: "Site".into(),
            ..SchemaContext::default()
        };
        assert_eq!(ctx.expand("%%post_title%% | %%sitetitle%%"), "Hello | Site");
        assert_eq!(ctx.expand("a %%nope%% b"), "a  b");
        assert_eq!(ctx.expand("100%% sure %% x"), "100%% sure %% x");
        assert_eq!(ctx.expand("0"), "0");
    }
}
