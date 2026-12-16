//! Media from a local copy of `wp-content/uploads` (plan section 4, W7a).
//!
//! Rulings, where the plan leaves a choice open (the WordPress Importer, `process_attachment`
//! and `fetch_remote_file`, is the source of truth):
//! - The folder is `YYYY/MM` from `_wp_attached_file` when it starts with one (`rules::media_place`,
//!   `class-wp-import.php:941-950`). Otherwise it is the year and month of the attachment's own
//!   post date. Core's `create_attachment` files an upload under its parent's date instead, so
//!   this pass writes the row itself, with the folder the item gives.
//! - The source is `DIR/<_wp_attached_file>`. Only normal path parts are accepted, so the path
//!   cannot leave `DIR`; the WordPress path is never used as the destination.
//! - The bytes are copied unchanged. The type is checked from the bytes and the extension, and the
//!   size limit applies (`upload::validate`).
//! - A file that is missing, unreadable, unsafe, over the limit or refused writes no row. It is
//!   reported with its path and the reason, as WordPress skips it (`:965-975`).
//! - The file is written before its row, and the row with its meta before its ledger entry. If any
//!   of those fails, the row and its files are removed.
//! - The title is the item's title, or the file name without its extension when the item has none.
//!   The date is now, as `media_handle_upload` makes it; the item's own date is not kept.
//! - The ledger keys an attachment on its WXR ID. An ID whose row still exists is already imported.
//!   An ID whose row was deleted is imported again, and the ledger is relinked to the new row.
//!
//! The storage and image work is synchronous, as it is on the disk. The run calls it one item at a
//! time, so it blocks the runtime for the length of one copy.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use mission_control_core::content::{MetaError, NewPost, Post, PostStatus, set_post_meta_in};
use mission_control_core::media::{
    AttachmentError, AttachmentMetadata, ImageSizes, Storage, StorageError, UploadError,
    check_size, create_image_subsizes, sanitize_file_name, store, validate,
};
use orbit_orm::{Database, Error as OrmError, Model, Transaction};
use serde_json::json;

use crate::ledger::{self, LedgerError, SourceKind};
use crate::wp2mc::rules;

/// The post meta that holds the file's storage path.
const ATTACHED_FILE_META: &str = "_wp_attached_file";
/// The post meta that holds an image's metadata.
const METADATA_META: &str = "_wp_attachment_metadata";
/// The post meta that holds the alt text.
const ALT_META: &str = "_wp_attachment_image_alt";

/// Where the local copy of the uploads is, and where Mission Control keeps its files.
#[derive(Clone)]
pub struct LocalMedia {
    uploads: PathBuf,
    storage: Arc<dyn Storage>,
    sizes: Arc<ImageSizes>,
    max_bytes: u64,
}

impl LocalMedia {
    /// Reads from `uploads` (the folder that holds `wp-content/uploads`), writes to `storage`, makes
    /// the sizes in `sizes`, and refuses a file over `max_bytes` (`MC_UPLOAD_MAX_BYTES`).
    pub fn new(
        uploads: impl Into<PathBuf>,
        storage: Arc<dyn Storage>,
        sizes: Arc<ImageSizes>,
        max_bytes: u64,
    ) -> Self {
        Self {
            uploads: uploads.into(),
            storage,
            sizes,
            max_bytes,
        }
    }
}

/// One attachment from the WXR file.
#[derive(Debug, Clone, Copy)]
pub struct AttachmentItem<'a> {
    /// The WordPress attachment ID (`wp:post_id`).
    pub source_id: i64,
    /// The `_wp_attached_file` meta value, for example `2003/05/photo.jpg`.
    pub attached_file: &'a str,
    /// The attachment's own post date (`wp:post_date`), for the folder when `attached_file` has no
    /// `YYYY/MM` folder. Empty when the item has none.
    pub post_date: &'a str,
    /// The title (`title`). Empty means the file name, without its extension.
    pub title: &'a str,
    /// The caption (`excerpt:encoded`).
    pub caption: &'a str,
    /// The description (`content:encoded`).
    pub description: &'a str,
    /// The alt text (`_wp_attachment_image_alt` meta). Empty means none.
    pub alt: &'a str,
    /// The local post the attachment belongs to, if it has one and that post was imported.
    pub parent: Option<i64>,
    /// The local user who uploaded it.
    pub author: i64,
}

/// What happened to one attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaOutcome {
    /// The file was copied and its row written.
    Imported {
        /// The new attachment's post ID.
        local_id: i64,
        /// The storage path, for example `2003/05/photo.jpg` (or `photo-1.jpg` after a clash).
        path: String,
        /// How many sizes were made.
        sizes: usize,
        /// The ledger had a row for this item whose attachment was deleted, so it was imported
        /// again and the ledger now points at the new row.
        relinked: bool,
    },
    /// The ledger has an attachment for this item and it still exists. Nothing was touched.
    AlreadyImported {
        /// The existing attachment's post ID.
        local_id: i64,
    },
    /// No file and no row. `path` is the WordPress path, which the report lists with the ID.
    Skipped {
        /// The `_wp_attached_file` value.
        path: String,
        /// Why.
        reason: MediaSkip,
    },
}

/// Why an attachment's file was not imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaSkip {
    /// No file at the path under the uploads folder.
    Missing,
    /// The path is absolute, empty, or has a `..`, `.` or `\` part, so it is not read.
    UnsafePath,
    /// The file is there but could not be read, or is not a file.
    Unreadable(String),
    /// The file is over the size limit, empty, not an allowed type, or its bytes are not its type,
    /// or no safe name could be made for it.
    Refused(String),
}

impl fmt::Display for MediaSkip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "the file is not in the uploads folder"),
            Self::UnsafePath => write!(f, "the path leaves the uploads folder"),
            Self::Unreadable(why) => write!(f, "the file could not be read: {why}"),
            Self::Refused(why) => write!(f, "the file was refused: {why}"),
        }
    }
}

/// A failure that stops this item, so the run rolls it back and records it. Files that are simply
/// not usable are not errors: they are [`MediaOutcome::Skipped`].
#[derive(Debug)]
pub enum MediaError {
    /// The ledger could not be read or written.
    Ledger(LedgerError),
    /// The database refused a row or meta value.
    Database(OrmError),
    /// The attachment could not be read or its meta is bad.
    Attachment(AttachmentError),
    /// Storage failed while the file was being copied or resized.
    Storage(StorageError),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => e.fmt(f),
            Self::Attachment(e) => e.fmt(f),
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MediaError {}

impl From<LedgerError> for MediaError {
    fn from(e: LedgerError) -> Self {
        Self::Ledger(e)
    }
}

impl From<OrmError> for MediaError {
    fn from(e: OrmError) -> Self {
        Self::Database(e)
    }
}

impl From<AttachmentError> for MediaError {
    fn from(e: AttachmentError) -> Self {
        Self::Attachment(e)
    }
}

/// Copies one attachment's file from the local uploads and writes its row, its meta and its
/// ledger entry. `site` is the WordPress site address the ledger keys on.
///
/// # Errors
///
/// Fails with a [`MediaError`] when the ledger, the database or storage fails. A missing or refused
/// file is `Ok` with [`MediaOutcome::Skipped`]; nothing is written for it.
pub async fn import_attachment(
    db: &Database,
    site: &str,
    media: &LocalMedia,
    item: &AttachmentItem<'_>,
) -> Result<MediaOutcome, MediaError> {
    db.transaction(async |tx| import_attachment_in(tx, site, media, item).await)
        .await
}

/// [`import_attachment`] on the transaction `tx`, which the caller holds. The row, its meta and its
/// ledger entry commit or roll back with the caller's writes; the files are removed here when the
/// item fails, since a rollback cannot reach them.
///
/// # Errors
///
/// As [`import_attachment`].
pub async fn import_attachment_in(
    tx: &mut Transaction,
    site: &str,
    media: &LocalMedia,
    item: &AttachmentItem<'_>,
) -> Result<MediaOutcome, MediaError> {
    let relink = match ledger::find(&mut *tx, SourceKind::Attachment, site, item.source_id).await? {
        Some(local_id) => {
            if attachment_exists(tx, local_id).await? {
                return Ok(MediaOutcome::AlreadyImported { local_id });
            }
            true
        }
        None => false,
    };

    let Some(source) = source_path(&media.uploads, item.attached_file) else {
        return Ok(skip(item, MediaSkip::UnsafePath));
    };
    let bytes = match read_source(&source, media.max_bytes) {
        Ok(bytes) => bytes,
        Err(reason) => return Ok(skip(item, reason)),
    };
    let place = match rules::media_place(item.attached_file, item.post_date, sanitize_file_name) {
        Ok(place) => place,
        Err(e) => return Ok(skip(item, MediaSkip::Refused(e.to_string()))),
    };
    let upload = match validate(&place.name, &bytes, media.max_bytes) {
        Ok(upload) => upload,
        Err(e) => return Ok(skip(item, MediaSkip::Refused(e.to_string()))),
    };
    let Some(date) = folder_date(&place.folder) else {
        return Ok(skip(
            item,
            MediaSkip::Refused(format!("no folder for {:?}", place.folder)),
        ));
    };

    let path = match store(&*media.storage, &upload, date) {
        Ok(path) => path,
        Err(UploadError::Storage(e)) => return Err(MediaError::Storage(e)),
        Err(e) => return Ok(skip(item, MediaSkip::Refused(e.to_string()))),
    };
    let metadata = match create_image_subsizes(&*media.storage, &path, &media.sizes) {
        Ok(metadata) => metadata,
        Err(e) => {
            remove_files(&*media.storage, &path, None);
            return Err(MediaError::Storage(e));
        }
    };

    let title = if item.title.is_empty() {
        place
            .name
            .rsplit_once('.')
            .map_or(place.name.as_str(), |(stem, _)| stem)
            .to_owned()
    } else {
        item.title.to_owned()
    };
    let new = NewPost {
        status: PostStatus::Inherit,
        title,
        excerpt: item.caption.to_owned(),
        content: item.description.to_owned(),
        parent_id: item.parent,
        published_at: Some(Utc::now().naive_utc()),
        mime_type: upload.mime_type.to_owned(),
        ..NewPost::new(item.author, "attachment")
    };
    let post = match Post::create_with_steps_in(tx, new).await {
        Ok(post) => post,
        Err(e) => {
            remove_files(&*media.storage, &path, metadata.as_ref());
            return Err(MediaError::Database(e));
        }
    };

    let finished: Result<(), MediaError> = async {
        write_meta(tx, post.id, &path, metadata.as_ref(), item.alt).await?;
        if relink {
            ledger::relink(
                &mut *tx,
                SourceKind::Attachment,
                site,
                item.source_id,
                post.id,
            )
            .await?;
        } else {
            ledger::record(
                &mut *tx,
                SourceKind::Attachment,
                site,
                item.source_id,
                post.id,
            )
            .await?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = finished {
        // The row and its meta roll back with the caller's savepoint; the files do not.
        remove_files(&*media.storage, &path, metadata.as_ref());
        return Err(e);
    }

    Ok(MediaOutcome::Imported {
        local_id: post.id,
        path,
        sizes: metadata.as_ref().map_or(0, |m| m.sizes.len()),
        relinked: relink,
    })
}

/// Checks an attachment's file the way [`import_attachment`] would, and writes nothing. A dry run
/// uses it. `Ok` means the file would be copied; `Err` is the reason it would be skipped. The row
/// and the ledger are not checked here.
pub fn probe(media: &LocalMedia, attached_file: &str, post_date: &str) -> Result<(), MediaSkip> {
    let source = source_path(&media.uploads, attached_file).ok_or(MediaSkip::UnsafePath)?;
    let bytes = read_source(&source, media.max_bytes)?;
    let place = rules::media_place(attached_file, post_date, sanitize_file_name)
        .map_err(|e| MediaSkip::Refused(e.to_string()))?;
    validate(&place.name, &bytes, media.max_bytes)
        .map_err(|e| MediaSkip::Refused(e.to_string()))?;
    folder_date(&place.folder)
        .ok_or_else(|| MediaSkip::Refused(format!("no folder for {:?}", place.folder)))?;
    Ok(())
}

/// The skip outcome for `item`.
fn skip(item: &AttachmentItem<'_>, reason: MediaSkip) -> MediaOutcome {
    MediaOutcome::Skipped {
        path: item.attached_file.to_owned(),
        reason,
    }
}

/// The file under the uploads folder named by `attached`. Only normal parts are accepted, so the
/// result stays inside `uploads`. `None` for an empty, absolute or `..` path.
fn source_path(uploads: &Path, attached: &str) -> Option<PathBuf> {
    if attached.is_empty() || attached.contains(['\0', '\\']) {
        return None;
    }
    let mut path = uploads.to_path_buf();
    for part in attached.split('/') {
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => path.push(part),
            _ => return None,
        }
    }
    Some(path)
}

/// The bytes of the source file, refusing a missing file, a non-file and one over `max_bytes`
/// before it is read.
fn read_source(path: &Path, max_bytes: u64) -> Result<Vec<u8>, MediaSkip> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(MediaSkip::Missing),
        Err(e) => return Err(MediaSkip::Unreadable(e.to_string())),
    };
    if !meta.is_file() {
        return Err(MediaSkip::Unreadable("it is not a file".to_string()));
    }
    check_size(meta.len(), max_bytes).map_err(|e| MediaSkip::Refused(e.to_string()))?;
    fs::read(path).map_err(|e| MediaSkip::Unreadable(e.to_string()))
}

/// The first day of a `YYYY/MM` folder, as the date [`store`] takes.
fn folder_date(folder: &str) -> Option<NaiveDate> {
    let (year, month) = folder.split_once('/')?;
    NaiveDate::from_ymd_opt(year.parse().ok()?, month.parse().ok()?, 1)
}

/// Writes the attachment's meta, as `wp_insert_attachment` and `wp_update_attachment_metadata` do.
async fn write_meta(
    tx: &mut Transaction,
    id: i64,
    path: &str,
    metadata: Option<&AttachmentMetadata>,
    alt: &str,
) -> Result<(), MediaError> {
    let meta_error = |e: MetaError| MediaError::Attachment(AttachmentError::from(e));
    set_post_meta_in(tx, id, ATTACHED_FILE_META, &json!(path))
        .await
        .map_err(meta_error)?;
    if let Some(metadata) = metadata {
        let value = serde_json::to_value(metadata).expect("the metadata serialises to JSON");
        set_post_meta_in(tx, id, METADATA_META, &value)
            .await
            .map_err(meta_error)?;
    }
    if !alt.is_empty() {
        set_post_meta_in(tx, id, ALT_META, &json!(alt))
            .await
            .map_err(meta_error)?;
    }
    Ok(())
}

/// Whether the post `id` still exists and is an attachment, on the transaction.
pub async fn attachment_exists(tx: &mut Transaction, id: i64) -> Result<bool, OrmError> {
    let post: Option<Post> = Post::query().find(&mut *tx, id).await?;
    Ok(post.is_some_and(|post| post.post_type == "attachment"))
}

/// Removes `path` and the sub-sizes in `metadata`. Failures are ignored: the caller is already
/// failing, and a file left behind is named in no row.
fn remove_files(storage: &dyn Storage, path: &str, metadata: Option<&AttachmentMetadata>) {
    let folder = path.rsplit_once('/').map(|(folder, _)| folder);
    let sub_sizes = metadata
        .into_iter()
        .flat_map(|metadata| metadata.sizes.values())
        .map(|size| match folder {
            Some(folder) => format!("{folder}/{}", size.file),
            None => size.file.clone(),
        });
    for file in std::iter::once(path.to_owned()).chain(sub_sizes) {
        let _ = storage.delete(&file);
    }
}
