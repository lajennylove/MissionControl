//! What the post editor's script reads from the server, as `post.php` writes it into the page
//! (see `mission_control::admin::post_tools` for the routes): Ignite's form is generic, so the
//! boxes WordPress adds to the edit screen are made by `assets/editor/post-tools.js` from this
//! data.
//!
//! - **The sample permalink** ([`sample_permalink`], [`sample_permalink_html`]):
//!   `get_sample_permalink` and `get_sample_permalink_html`, the line under the title that
//!   reads "Permalink: <link> Edit". The link holds the slug as `%postname%` until it is
//!   filled, so the script can turn the slug into a text box. A type whose links have no
//!   `%postname%` (the plain `?p=ID` links) has nothing to edit, and shows the link alone.
//! - **The preview link** ([`preview_link`]): `get_preview_post_link`, `?p=ID&preview=true`
//!   (`?page_id=` for a page, `?post_type=...&p=` for another type).
//! - **The revisions** ([`revisions`]): the Revisions box's list, newest first, each with its
//!   age, date and author (`wp_list_post_revisions`).
//! - **The defaults of a new post** ([`new_post_defaults`]): the field groups' default values,
//!   which Ignite's New form (a blank [`FormInput`](ignite_core::FormInput)) does not apply.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDateTime, Utc};
use orbit_orm::{Database, Error, Model};
use serde_json::{Value, json};

use crate::content::{
    PermalinkStructure, Post, PostStatus, Revision, get_option, get_post_revisions, gmt_offset,
    make_slug, unique_slug_for,
};
use crate::front::{post_links, site_address};
use crate::text::escape_html;
use crate::types::{PostTypeDef, Registry, ScreenContext, custom_field_name};
use crate::users::profile::display_names;

/// The slug's place in a sample permalink (`%postname%`), which the script swaps for a text box.
pub const SLUG_PLACEHOLDER: &str = "%postname%";

/// The slug is shortened in the line when longer than this (`mb_strlen( $post_name ) > 34`).
const ABRIDGED_FROM: usize = 34;

/// The site's address and permalink structure, which links are made from.
#[derive(Debug, Clone)]
pub struct SiteLinks {
    /// The `permalink_structure` option; plain when unset or not valid.
    pub structure: PermalinkStructure,
    /// The `home` option without a trailing slash; empty when unset (links from the root).
    pub home: String,
}

impl SiteLinks {
    /// Reads the two options.
    ///
    /// # Errors
    ///
    /// The database's error.
    pub async fn load(db: &Database) -> Result<Self, Error> {
        let text = |value: Option<Value>| value.and_then(|v| v.as_str().map(str::to_owned));
        let read = async |name: &str| match get_option(db, name).await {
            Ok(value) => Ok(text(value).unwrap_or_default()),
            Err(crate::content::MetaError::Database(e)) => Err(e),
            Err(crate::content::MetaError::InvalidJson(_)) => Ok(String::new()),
        };
        let structure = read("permalink_structure")
            .await?
            .parse()
            .unwrap_or_else(|_| PermalinkStructure::plain());
        Ok(Self {
            structure,
            home: site_address(&read("home").await?),
        })
    }

    /// `post`'s link as `get_permalink` gives it, with the site address.
    async fn link(&self, db: &Database, post: &Post) -> Result<String, Error> {
        let paths = post_links(db, &self.structure, std::slice::from_ref(post)).await?;
        Ok(format!(
            "{}{}",
            self.home,
            paths.into_iter().next().unwrap_or_default()
        ))
    }
}

/// A post's sample permalink: its link with `%postname%` where the slug goes, and the slug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamplePermalink {
    /// The link, `https://example.com/%postname%/` (or without the placeholder when the link
    /// has no slug to edit).
    pub link: String,
    /// The slug shown in the placeholder's place.
    pub slug: String,
}

/// `get_sample_permalink( $post, $new_title, $new_slug )`: the link `post` has once published,
/// with its slug as [`SLUG_PLACEHOLDER`]. A draft or pending post is made a published one for
/// the link, with a slug from its title when it has none; `new_slug` replaces the slug (an
/// empty one means "from the title"), and the slug is made unique as `wp_unique_post_slug`
/// does, as the save will.
///
/// # Errors
///
/// The database's error.
pub async fn sample_permalink(
    db: &Database,
    site: &SiteLinks,
    post: &Post,
    hierarchical: bool,
    new_title: Option<&str>,
    new_slug: Option<&str>,
) -> Result<SamplePermalink, Error> {
    let mut sample = post.clone();
    let title = new_title.unwrap_or(&post.title);
    if matches!(
        post.status,
        PostStatus::Draft | PostStatus::Pending | PostStatus::Future | PostStatus::AutoDraft
    ) {
        sample.status = PostStatus::Publish;
        let from = if post.slug.is_empty() {
            title
        } else {
            &post.slug
        };
        sample.slug = make_slug(from);
    }
    if let Some(wanted) = new_slug {
        let from = if wanted.trim().is_empty() {
            title
        } else {
            wanted
        };
        sample.slug = make_slug(from);
    }
    sample.slug = unique_slug_for(
        db,
        &post.post_type,
        hierarchical,
        post.parent_id,
        &sample.slug,
        Some(post.id),
    )
    .await?;
    let slug = sample.slug.clone();
    // The link with the placeholder where the slug goes; a page's ancestors stay in its path.
    sample.slug = SLUG_PLACEHOLDER.to_owned();
    let link = site.link(db, &sample).await?;
    Ok(SamplePermalink { link, slug })
}

/// `get_preview_post_link`: `post`'s link with `preview=true`.
///
/// # Errors
///
/// The database's error.
pub async fn preview_link(db: &Database, site: &SiteLinks, post: &Post) -> Result<String, Error> {
    let link = site.link(db, post).await?;
    let joined = if link.contains('?') { '&' } else { '?' };
    Ok(format!("{link}{joined}preview=true"))
}

/// Where the Permalink line links to, as `get_sample_permalink_html` picks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewLink {
    /// The address.
    pub url: String,
    /// Whether it opens in the post's preview window (`wp-preview-<id>`): a draft's, or a post
    /// with no slug yet.
    pub preview: bool,
}

/// The link the Permalink line shows for `post`, or `None` when the user may not read it:
/// a draft, or a post with no slug, links to its preview; a published post to its permalink;
/// another status (private, future) to the sample with the stored slug, when it has one.
///
/// # Errors
///
/// The database's error.
pub async fn view_link(
    db: &Database,
    site: &SiteLinks,
    post: &Post,
    sample: &SamplePermalink,
) -> Result<ViewLink, Error> {
    if post.status == PostStatus::Draft || post.slug.is_empty() {
        return Ok(ViewLink {
            url: preview_link(db, site, post).await?,
            preview: true,
        });
    }
    let url = if post.status == PostStatus::Publish {
        site.link(db, post).await?
    } else {
        sample.link.replace(SLUG_PLACEHOLDER, &post.slug)
    };
    Ok(ViewLink {
        url,
        preview: false,
    })
}

/// `get_sample_permalink_html`: the line under the title, as the script and the slug endpoint
/// put it in the page. Every value is escaped.
///
/// - With a `%postname%` in the link: "Permalink:", the link with the slug in
///   `<span id="editable-post-name">` (abridged to its first and last 16 characters when it is
///   over 34), the Edit button, and the full slug in `<span id="editable-post-name-full">`.
/// - Without one: "Permalink:" and the link alone, and, for a user who can manage options on a
///   site with plain permalinks, the "Change Permalink Structure" button.
///
/// `view` is `None` when the user may not read the post: the link is then not a link.
pub fn sample_permalink_html(
    sample: &SamplePermalink,
    view: Option<&ViewLink>,
    post_id: i64,
    change_structure: Option<&str>,
) -> String {
    let target = view
        .filter(|v| v.preview)
        .map(|_| format!(" target=\"wp-preview-{post_id}\""))
        .unwrap_or_default();
    let view_url = view.map(|v| v.url.as_str());
    let mut out = String::from("<strong>Permalink:</strong>\n");
    if !sample.link.contains(SLUG_PLACEHOLDER) {
        let shown = view_url.unwrap_or(&sample.link);
        match view_url {
            Some(url) => out.push_str(&format!(
                "<a id=\"sample-permalink\" href=\"{}\"{target}>{}</a>\n",
                escape_html(url),
                escape_html(&percent_decoded(shown)),
            )),
            None => out.push_str(&format!(
                "<span id=\"sample-permalink\">{}</span>\n",
                escape_html(&sample.link)
            )),
        }
        if let Some(settings) = change_structure {
            out.push_str(&format!(
                "<span id=\"change-permalinks\"><a href=\"{}\" class=\"button button-small\">\
                 Change Permalink Structure</a></span>\n",
                escape_html(settings)
            ));
        }
        return out;
    }
    let abridged = if sample.slug.chars().count() > ABRIDGED_FROM {
        let chars: Vec<char> = sample.slug.chars().collect();
        format!(
            "{}\u{2026}{}",
            chars[..16].iter().collect::<String>(),
            chars[chars.len() - 16..].iter().collect::<String>()
        )
    } else {
        sample.slug.clone()
    };
    let name_html = format!(
        "<span id=\"editable-post-name\">{}</span>",
        escape_html(&abridged)
    );
    let display = escape_html(&percent_decoded(&sample.link))
        .replace(&escape_html(SLUG_PLACEHOLDER), &name_html);
    let href = view_url.unwrap_or_default();
    out.push_str(&format!(
        "<span id=\"sample-permalink\"><a href=\"{}\"{target}>{display}</a></span>\n",
        escape_html(href)
    ));
    // Fixes the display of bi-directional text.
    out.push('\u{200e}');
    out.push_str(
        "<span id=\"edit-slug-buttons\"><button type=\"button\" class=\"edit-slug button \
         button-small hide-if-no-js\" aria-label=\"Edit permalink\">Edit</button></span>\n",
    );
    out.push_str(&format!(
        "<span id=\"editable-post-name-full\">{}</span>\n",
        escape_html(&sample.slug)
    ));
    out
}

/// `urldecode`, for the link as it is displayed: `%xx` octets decoded; text that is not valid
/// UTF-8 once decoded is left as it is.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octet = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| {
                text.get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            })
            .flatten();
        match octet {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// One revision in the Revisions box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionItem {
    /// The revision's id.
    pub id: i64,
    /// The author's display name.
    pub author: String,
    /// How long ago, as `human_time_diff` says it: "5 mins".
    pub ago: String,
    /// The date, in the site's time zone: "November 28, 2026 at 1:23 pm".
    pub date: String,
}

/// The saved revisions of post `post_id` (autosaves are left out), newest first, with their
/// authors and dates in the site's time zone, as `wp_list_post_revisions` lists them.
///
/// # Errors
///
/// The database's error.
pub async fn revisions(db: &Database, post_id: i64) -> Result<Vec<RevisionItem>, Error> {
    revisions_at(db, post_id, Utc::now().naive_utc()).await
}

/// [`revisions`], with the ages counted from `now`.
///
/// # Errors
///
/// The database's error.
pub async fn revisions_at(
    db: &Database,
    post_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<RevisionItem>, Error> {
    let found: Vec<Revision> = get_post_revisions(db, post_id)
        .await?
        .into_iter()
        .filter(|r| !r.is_autosave())
        .collect();
    let authors: Vec<i64> = found.iter().map(|r| r.author_id).collect();
    let names = display_names(db, &authors).await?;
    let offset = gmt_offset(db).await?;
    Ok(found
        .iter()
        .map(|r| {
            let at = r.published_at.unwrap_or(r.modified_at);
            let local = DateTime::<Utc>::from_naive_utc_and_offset(at, Utc).with_timezone(&offset);
            RevisionItem {
                id: r.id,
                author: names.get(&r.author_id).cloned().unwrap_or_default(),
                ago: human_time_diff(at, now),
                date: local.format("%B %-d, %Y at %-I:%M %P").to_string(),
            }
        })
        .collect())
}

/// One revision's content, for the read-only view: `wp_get_post_revision`'s title, content and
/// excerpt, with the revision's author and date. `None` when `revision_id` is not a revision of
/// post `post_id` (an autosave is one).
///
/// # Errors
///
/// The database's error.
pub async fn revision_view(
    db: &Database,
    post_id: i64,
    revision_id: i64,
) -> Result<Option<Value>, Error> {
    let Some(revision) = Post::query()
        .find(db, revision_id)
        .await?
        .filter(|p| p.post_type == "revision" && p.parent_id == Some(post_id))
    else {
        return Ok(None);
    };
    let names = display_names(db, &[revision.author_id]).await?;
    let offset = gmt_offset(db).await?;
    let at = revision.published_at.unwrap_or(revision.modified_at);
    let local = DateTime::<Utc>::from_naive_utc_and_offset(at, Utc).with_timezone(&offset);
    Ok(Some(json!({
        "id": revision.id,
        "title": revision.title,
        "content": revision.content,
        "excerpt": revision.excerpt,
        "author": names.get(&revision.author_id).cloned().unwrap_or_default(),
        "date": local.format("%B %-d, %Y at %-I:%M %P").to_string(),
    })))
}

/// `human_time_diff`: the gap between `from` and `now` as a count of mins, hours, days, weeks,
/// months or years, whichever is the largest unit it fills ("1 min" for less than a minute).
pub fn human_time_diff(from: NaiveDateTime, now: NaiveDateTime) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;
    let diff = (now - from).num_seconds().abs();
    let (count, unit) = if diff < HOUR {
        ((diff / MINUTE).max(1), "min")
    } else if diff < DAY {
        ((diff / HOUR).max(1), "hour")
    } else if diff < WEEK {
        ((diff / DAY).max(1), "day")
    } else if diff < MONTH {
        ((diff / WEEK).max(1), "week")
    } else if diff < YEAR {
        ((diff / MONTH).max(1), "month")
    } else {
        ((diff / YEAR).max(1), "year")
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// The values a new post's form starts with: the default value of each field of the field
/// groups shown on `def`'s screens, by the form's field name, as text (a true/false as `1` or
/// `0`). A field with no default is left out. Ignite's New form is blank; the editor script
/// fills them in on the New screen only, and only into a field still empty.
pub fn new_post_defaults(registry: &Registry, def: &PostTypeDef) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for group in registry.groups_for(&ScreenContext::post(&def.slug)) {
        for field in group.fields {
            let Some(name) = custom_field_name(&field.key) else {
                continue;
            };
            let text = match &field.default_value {
                Value::Null => continue,
                Value::String(s) if s.is_empty() => continue,
                Value::String(s) => s.clone(),
                Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
                other => other.to_string(),
            };
            out.insert(name, text);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(link: &str, slug: &str) -> SamplePermalink {
        SamplePermalink {
            link: link.to_owned(),
            slug: slug.to_owned(),
        }
    }

    fn at(minutes_ago: i64) -> (NaiveDateTime, NaiveDateTime) {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 11, 28)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        (now - chrono::Duration::minutes(minutes_ago), now)
    }

    #[test]
    fn time_differences_read_as_wordpresss_do() {
        let say = |minutes| {
            let (from, now) = at(minutes);
            human_time_diff(from, now)
        };
        assert_eq!(say(0), "1 min");
        assert_eq!(say(5), "5 mins");
        assert_eq!(say(61), "1 hour");
        assert_eq!(say(60 * 30), "1 day");
        assert_eq!(say(60 * 24 * 10), "1 week");
        assert_eq!(say(60 * 24 * 45), "1 month");
        assert_eq!(say(60 * 24 * 800), "2 years");
    }

    #[test]
    fn a_link_with_a_slug_to_edit_has_the_edit_button() {
        let view = ViewLink {
            url: "https://e.test/hello/".to_owned(),
            preview: false,
        };
        let html = sample_permalink_html(
            &sample("https://e.test/%postname%/", "hello"),
            Some(&view),
            5,
            None,
        );
        assert!(html.starts_with("<strong>Permalink:</strong>\n"), "{html}");
        assert!(
            html.contains(
                "<span id=\"sample-permalink\"><a href=\"https://e.test/hello/\">\
                 https://e.test/<span id=\"editable-post-name\">hello</span>/</a></span>"
            ),
            "{html}"
        );
        assert!(html.contains("class=\"edit-slug button button-small hide-if-no-js\""));
        assert!(html.contains("aria-label=\"Edit permalink\">Edit</button>"));
        assert!(html.contains("<span id=\"editable-post-name-full\">hello</span>"));
        assert!(!html.contains("target="), "{html}");
    }

    #[test]
    fn a_draft_links_to_its_preview_in_a_window_of_its_own() {
        let view = ViewLink {
            url: "https://e.test/?p=5&preview=true".to_owned(),
            preview: true,
        };
        let html = sample_permalink_html(
            &sample("https://e.test/%postname%/", "my-draft"),
            Some(&view),
            5,
            None,
        );
        assert!(
            html.contains(
                "<a href=\"https://e.test/?p=5&amp;preview=true\" target=\"wp-preview-5\">"
            ),
            "{html}"
        );
    }

    #[test]
    fn a_long_slug_is_abridged_in_the_line_and_whole_in_the_data() {
        let slug = "a-very-long-slug-that-goes-on-and-on-and-on";
        let html =
            sample_permalink_html(&sample("https://e.test/%postname%/", slug), None, 5, None);
        assert!(
            html.contains(
                "<span id=\"editable-post-name\">a-very-long-slug\u{2026}on-and-on-and-on</span>"
            ),
            "{html}"
        );
        assert!(html.contains(&format!(
            "<span id=\"editable-post-name-full\">{slug}</span>"
        )));
    }

    #[test]
    fn plain_permalinks_have_no_edit_button_but_a_way_to_change_them() {
        let view = ViewLink {
            url: "https://e.test/?p=5&preview=true".to_owned(),
            preview: true,
        };
        let html = sample_permalink_html(
            &sample("https://e.test/?p=5", ""),
            Some(&view),
            5,
            Some("/mc-admin/options-permalink"),
        );
        assert!(!html.contains("edit-slug"), "{html}");
        assert!(html.contains("<a id=\"sample-permalink\""), "{html}");
        assert!(
            html.contains("<a href=\"/mc-admin/options-permalink\" class=\"button button-small\">Change Permalink Structure</a>"),
            "{html}"
        );
        // Not offered to a user who may not manage options.
        let html = sample_permalink_html(&sample("https://e.test/?p=5", ""), Some(&view), 5, None);
        assert!(!html.contains("Change Permalink Structure"), "{html}");
    }

    #[test]
    fn every_value_is_escaped() {
        let html = sample_permalink_html(
            &sample("https://e.test/%postname%/", "<b>x</b>"),
            None,
            5,
            None,
        );
        assert!(!html.contains("<b>"), "{html}");
        assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"), "{html}");
    }
}
