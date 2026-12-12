//! Pure rules of the import: statuses, post types, meta keys, user nicenames and media paths.
//! Nothing here touches a database or the disk.

use std::fmt;

/// Why a rule refused an item. The report prints these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    /// `auto-draft` is never imported; WordPress does not export them either.
    AutoDraft,
    UnknownStatus(String),
    UnknownPostType(String),
    /// Menu items wait for menus (plan 9.4).
    MenuItemsNeedMenus,
    NicenameEmpty,
    /// The login has characters outside ASCII. Transliterating them as WordPress does needs a
    /// table this importer does not have yet.
    NicenameNotAscii,
    FileNameUnusable(&'static str),
    FileNameTooLong {
        len: usize,
    },
    PostDateInvalid(String),
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AutoDraft => write!(f, "auto-drafts are not imported"),
            Self::UnknownStatus(s) => write!(f, "unknown status {s:?}"),
            Self::UnknownPostType(t) => write!(f, "post type {t:?} is not known"),
            Self::MenuItemsNeedMenus => write!(f, "menu items need menus, not yet supported"),
            Self::NicenameEmpty => write!(f, "the login gives an empty nicename"),
            Self::NicenameNotAscii => write!(f, "the login has non-ASCII characters"),
            Self::FileNameUnusable(why) => write!(f, "the file name is unusable: {why}"),
            Self::FileNameTooLong { len } => write!(f, "the file name is {len} bytes long"),
            Self::PostDateInvalid(d) => write!(f, "the post date {d:?} is not a date"),
        }
    }
}

impl std::error::Error for RuleError {}

/// A post status both systems have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Publish,
    Draft,
    Pending,
    Private,
    Future,
    Trash,
    Inherit,
}

/// Maps a WXR `wp:status`. Each value that Mission Control has maps to itself.
pub fn post_status(raw: &str) -> Result<Status, RuleError> {
    match raw {
        "publish" => Ok(Status::Publish),
        "draft" => Ok(Status::Draft),
        "pending" => Ok(Status::Pending),
        "private" => Ok(Status::Private),
        "future" => Ok(Status::Future),
        "trash" => Ok(Status::Trash),
        "inherit" => Ok(Status::Inherit),
        "auto-draft" => Err(RuleError::AutoDraft),
        other => Err(RuleError::UnknownStatus(other.to_string())),
    }
}

/// Accepts a post type the caller knows, and refuses the rest. `nav_menu_item` has its own
/// reason, since it is known but waits for menus.
pub fn post_type(raw: &str, known: &[&str]) -> Result<(), RuleError> {
    if known.contains(&raw) {
        return Ok(());
    }
    if raw == "nav_menu_item" {
        return Err(RuleError::MenuItemsNeedMenus);
    }
    Err(RuleError::UnknownPostType(raw.to_string()))
}

/// What the importer does with a meta row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaRule {
    Copy,
    Skip,
    /// `_edit_last` holds a user ID: replaced by the new ID of that user.
    EditLast,
    /// `_thumbnail_id` holds an attachment ID: remapped after the attachments exist.
    ThumbnailId,
}

/// The meta keys WordPress's importer does not copy. `_edit_last` and `_thumbnail_id` are
/// copied with their IDs replaced.
pub fn meta_rule(key: &str) -> MetaRule {
    match key {
        // The importer skips these (WordPress Importer, `is_valid_meta_key`): the media path and
        // metadata are regenerated, the root ID is not remapped, the font file is not imported,
        // and the edit lock is per session.
        ""
        | "_wp_attached_file"
        | "_wp_attachment_metadata"
        | "_wp_attachment_edit_root_id"
        | "_wp_font_face_file"
        | "_edit_lock" => MetaRule::Skip,
        "_edit_last" => MetaRule::EditLast,
        "_thumbnail_id" => MetaRule::ThumbnailId,
        _ => MetaRule::Copy,
    }
}

/// The nicename WordPress gives a user created without one: `sanitize_title` of the first 50
/// characters of the login (`wp_insert_user`, `wp-includes/user.php:2377-2383`).
pub fn user_nicename(login: &str) -> Result<String, RuleError> {
    if !login.is_ascii() {
        return Err(RuleError::NicenameNotAscii);
    }
    let head: String = login.chars().take(50).collect();
    let nicename = sanitize_title_ascii(&head);
    if nicename.is_empty() {
        return Err(RuleError::NicenameEmpty);
    }
    Ok(nicename)
}

/// `sanitize_title` in the save context, for ASCII input (`wp-includes/formatting.php:2234`,
/// and its filter `sanitize_title_with_dashes` at `:2290-2420`).
fn sanitize_title_ascii(text: &str) -> String {
    let lower = text.to_ascii_lowercase().replace('/', "-");
    let stripped = strip_entities(&lower);
    let kept: String = stripped
        .replace('.', "-")
        .chars()
        .filter(|c| matches!(c, '%' | 'a'..='z' | '0'..='9' | ' ' | '_' | '-'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect();
    let mut out = String::with_capacity(kept.len());
    for c in kept.chars() {
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    out.trim_matches('-').to_string()
}

/// `preg_replace('/&.+?;/', '', $title)`: removes `&`, at least one character, and the next
/// `;`. An `&` with no such `;` is kept.
fn strip_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let first_len = after.chars().next().map_or(0, char::len_utf8);
        match after.get(first_len..).and_then(|tail| tail.find(';')) {
            Some(p) => rest = &after[first_len + p + 1..],
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Longest file name Mission Control keeps: the usual filesystem limit, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;

/// Where an attachment's file goes: `YYYY/MM` and the sanitised name, both relative to the
/// uploads root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPlace {
    pub folder: String,
    pub name: String,
}

/// Works out where an attachment's file goes (plan section 4).
///
/// `attached_file` is the `_wp_attached_file` meta value. If it starts with `YYYY/MM/`, that
/// folder is kept, as WordPress's importer does (`class-wp-import.php:941-950`). Otherwise the
/// folder comes from `post_date` (`YYYY-MM-DD ...`). Only the last component of the path is
/// used for the name, and `sanitize` (the 7.2 sanitiser, passed in) must leave a name that
/// is safe as one path component. The source path is never used as a destination.
pub fn media_place(
    attached_file: &str,
    post_date: &str,
    sanitize: impl Fn(&str) -> String,
) -> Result<MediaPlace, RuleError> {
    let folder = match year_month_prefix(attached_file) {
        Some(folder) => folder,
        None => year_month_of_date(post_date)?,
    };
    let base = attached_file.rsplit(['/', '\\']).next().unwrap_or("");
    let name = sanitize(base);
    check_file_name(&name)?;
    Ok(MediaPlace { folder, name })
}

/// `YYYY/MM` when the value starts with `YYYY/MM/`.
fn year_month_prefix(path: &str) -> Option<String> {
    let b = path.as_bytes();
    let shape = b.len() >= 8
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'/'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'/';
    shape.then(|| path[..7].to_string())
}

/// `YYYY/MM` from `YYYY-MM-DD ...`, with the month 01 to 12.
fn year_month_of_date(post_date: &str) -> Result<String, RuleError> {
    let b = post_date.as_bytes();
    let shape = b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-';
    let month_ok = shape
        && post_date[5..7]
            .parse::<u8>()
            .is_ok_and(|m| (1..=12).contains(&m));
    if !month_ok {
        return Err(RuleError::PostDateInvalid(post_date.to_string()));
    }
    Ok(format!("{}/{}", &post_date[..4], &post_date[5..7]))
}

/// A name that is one path component, not empty, not a dot-name, with no NUL, and within the
/// byte limit.
fn check_file_name(name: &str) -> Result<(), RuleError> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(RuleError::FileNameUnusable("empty or a dot name"));
    }
    if name.contains(['/', '\\']) {
        return Err(RuleError::FileNameUnusable("contains a path separator"));
    }
    if name.contains('\0') {
        return Err(RuleError::FileNameUnusable("contains a NUL byte"));
    }
    if name.len() > MAX_FILE_NAME_BYTES {
        return Err(RuleError::FileNameTooLong { len: name.len() });
    }
    Ok(())
}
