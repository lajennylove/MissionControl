//! The allowlist of upload types: WordPress's own approach, as one list.
//!
//! WordPress has no list of refused names. It keeps a list of allowed types and refuses a file whose
//! extension is not in it. This is that list: the entries of `wp_get_mime_types()` (WordPress 7.1.3,
//! the `functions` file of `wp-includes`), less what `get_allowed_mime_types()` removes in the same file for a
//! user without the `unfiltered_html` capability (`htm|html` and `js`) and always (`swf` and `exe`).
//! The match of a file name to an entry is `wp_check_filetype()` of the same file: the extension
//! after the last dot, in any letter case, against the alternatives of an entry.
//!
//! Each entry also says how the bytes of the type are checked ([`Check`]), because Mission Control
//! stores nothing whose bytes are not the type its name claims (WordPress checks the bytes of
//! images only, `wp_check_filetype_and_ext`).
//!
//! The test `tests/mime_types.rs` lists every extension with its MIME type and compares it with
//! WordPress's list.

/// How the bytes of a type are checked.
pub(super) enum Check {
    /// The magic numbers must be detected as one of these MIME types.
    Magic(&'static [&'static str]),
    /// The file starts with one of these byte strings.
    Prefix(&'static [&'static [u8]]),
    /// A legacy Office file: an OLE compound file holding one of these
    /// streams at its root (`WordDocument`, `Workbook`, ...). Checked by the
    /// stream rather than the root class id, which writers other than
    /// Microsoft Office often leave empty; an MSI installer, also an OLE
    /// file, has none of these streams.
    Ole(&'static [&'static str]),
    /// Any OLE compound file (a type with no stream name that is the same in every writer).
    OleFile,
    /// No reliable magic numbers: the bytes must be UTF-8 text without NUL
    /// that is not another text format (HTML, XML, a shell script).
    Text,
    /// UTF-8 text without NUL, in any text format (a format that is XML itself).
    Utf8,
    /// The type has no magic numbers and no text form to check.
    Unchecked,
}

/// One allowed type: its extensions, the MIME type stored for it, and how
/// its bytes are checked.
pub(super) struct FileType {
    pub(super) extensions: &'static [&'static str],
    pub(super) mime_type: &'static str,
    pub(super) check: Check,
}

/// MIME types `infer` reports for ISO base media files (MP4, QuickTime,
/// 3GP, M4A), which share one container and are told apart only loosely.
const ISO_MEDIA: &[&str] = &["video/mp4", "video/x-m4v", "video/quicktime", "audio/m4a"];

/// MIME types `infer` reports for Matroska files (MKV, WebM, MKA).
const MATROSKA: &[&str] = &["video/x-matroska", "video/webm"];

/// The start of a ZIP archive, and of every file built on one (Office Open XML, OpenDocument, XPS,
/// iWork).
const ZIP: &[&[u8]] = &[b"PK\x03\x04", b"PK\x05\x06"];

/// A type of the list.
macro_rules! file_type {
    ([$($ext:literal),+], $mime:literal, $check:expr) => {
        FileType {
            extensions: &[$($ext),+],
            mime_type: $mime,
            check: $check,
        }
    };
}

/// The allowed types, in the order of `wp_get_mime_types()`.
pub(super) const ALLOWED_TYPES: &[FileType] = &[
    // Image formats.
    file_type!(
        ["jpg", "jpeg", "jpe"],
        "image/jpeg",
        Check::Magic(&["image/jpeg"])
    ),
    file_type!(["gif"], "image/gif", Check::Magic(&["image/gif"])),
    file_type!(["png"], "image/png", Check::Magic(&["image/png"])),
    file_type!(["bmp"], "image/bmp", Check::Magic(&["image/bmp"])),
    file_type!(["tiff", "tif"], "image/tiff", Check::Magic(&["image/tiff"])),
    file_type!(["webp"], "image/webp", Check::Magic(&["image/webp"])),
    file_type!(["avif"], "image/avif", Check::Magic(&["image/avif"])),
    file_type!(
        ["ico"],
        "image/x-icon",
        Check::Magic(&["image/vnd.microsoft.icon"])
    ),
    file_type!(["heic"], "image/heic", Check::Magic(&["image/heif"])),
    file_type!(["heif"], "image/heif", Check::Magic(&["image/heif"])),
    file_type!(
        ["heics"],
        "image/heic-sequence",
        Check::Magic(&["image/heif"])
    ),
    file_type!(
        ["heifs"],
        "image/heif-sequence",
        Check::Magic(&["image/heif"])
    ),
    // Video formats.
    file_type!(
        ["asf", "asx"],
        "video/x-ms-asf",
        Check::Magic(&["video/x-ms-wmv"])
    ),
    file_type!(["wmv"], "video/x-ms-wmv", Check::Magic(&["video/x-ms-wmv"])),
    file_type!(["wmx"], "video/x-ms-wmx", Check::Magic(&["video/x-ms-wmv"])),
    file_type!(["wm"], "video/x-ms-wm", Check::Magic(&["video/x-ms-wmv"])),
    file_type!(["avi"], "video/avi", Check::Magic(&["video/x-msvideo"])),
    file_type!(["divx"], "video/divx", Check::Magic(&["video/x-msvideo"])),
    file_type!(["flv"], "video/x-flv", Check::Magic(&["video/x-flv"])),
    file_type!(["mov", "qt"], "video/quicktime", Check::Magic(ISO_MEDIA)),
    file_type!(
        ["mpeg", "mpg", "mpe"],
        "video/mpeg",
        Check::Magic(&["video/mpeg"])
    ),
    file_type!(["mp4", "m4v"], "video/mp4", Check::Magic(ISO_MEDIA)),
    file_type!(["ogv"], "video/ogg", Check::Magic(&["audio/ogg"])),
    file_type!(["webm"], "video/webm", Check::Magic(MATROSKA)),
    file_type!(["mkv"], "video/x-matroska", Check::Magic(MATROSKA)),
    file_type!(["3gp", "3gpp"], "video/3gpp", Check::Magic(ISO_MEDIA)),
    file_type!(["3g2", "3gp2"], "video/3gpp2", Check::Magic(ISO_MEDIA)),
    // Text formats.
    file_type!(
        ["txt", "asc", "c", "cc", "h", "srt"],
        "text/plain",
        Check::Text
    ),
    file_type!(["csv"], "text/csv", Check::Text),
    file_type!(["tsv"], "text/tab-separated-values", Check::Text),
    file_type!(["ics"], "text/calendar", Check::Text),
    file_type!(["rtx"], "text/richtext", Check::Text),
    file_type!(["css"], "text/css", Check::Text),
    file_type!(["vtt"], "text/vtt", Check::Text),
    file_type!(["dfxp"], "application/ttaf+xml", Check::Utf8),
    // Audio formats.
    file_type!(["mp3"], "audio/mpeg", Check::Magic(&["audio/mpeg"])),
    file_type!(["m4a", "m4b"], "audio/mpeg", Check::Magic(ISO_MEDIA)),
    file_type!(["aac"], "audio/aac", Check::Magic(&["audio/aac"])),
    file_type!(["ra", "ram"], "audio/x-realaudio", Check::Unchecked),
    file_type!(
        ["wav", "x-wav"],
        "audio/wav",
        Check::Magic(&["audio/x-wav"])
    ),
    file_type!(
        ["ogg", "oga"],
        "audio/ogg",
        Check::Magic(&["audio/ogg", "audio/opus"])
    ),
    file_type!(["flac"], "audio/flac", Check::Magic(&["audio/x-flac"])),
    file_type!(["mid", "midi"], "audio/midi", Check::Magic(&["audio/midi"])),
    file_type!(["wma"], "audio/x-ms-wma", Check::Magic(&["video/x-ms-wmv"])),
    file_type!(["wax"], "audio/x-ms-wax", Check::Utf8),
    file_type!(["mka"], "audio/x-matroska", Check::Magic(MATROSKA)),
    // Misc application formats.
    file_type!(
        ["rtf"],
        "application/rtf",
        Check::Magic(&["application/rtf"])
    ),
    file_type!(
        ["pdf"],
        "application/pdf",
        Check::Magic(&["application/pdf"])
    ),
    file_type!(
        ["class"],
        "application/java",
        Check::Prefix(&[b"\xCA\xFE\xBA\xBE"])
    ),
    file_type!(
        ["tar"],
        "application/x-tar",
        Check::Magic(&["application/x-tar"])
    ),
    file_type!(["zip"], "application/zip", Check::Prefix(ZIP)),
    file_type!(
        ["gz", "gzip"],
        "application/x-gzip",
        Check::Prefix(&[b"\x1F\x8B"])
    ),
    file_type!(
        ["rar"],
        "application/rar",
        Check::Prefix(&[b"Rar!\x1A\x07"])
    ),
    file_type!(
        ["7z"],
        "application/x-7z-compressed",
        Check::Prefix(&[b"7z\xBC\xAF\x27\x1C"])
    ),
    file_type!(
        ["psd"],
        "application/octet-stream",
        Check::Magic(&["image/vnd.adobe.photoshop"])
    ),
    file_type!(
        ["xcf"],
        "application/octet-stream",
        Check::Prefix(&[b"gimp xcf "])
    ),
    // MS Office formats.
    file_type!(["doc"], "application/msword", Check::Ole(&["WordDocument"])),
    file_type!(
        ["pot", "pps", "ppt"],
        "application/vnd.ms-powerpoint",
        Check::Ole(&["PowerPoint Document"])
    ),
    file_type!(
        ["wri"],
        "application/vnd.ms-write",
        Check::Prefix(&[b"\x31\xBE", b"\x32\xBE"])
    ),
    file_type!(
        ["xla", "xls", "xlt", "xlw"],
        "application/vnd.ms-excel",
        Check::Ole(&["Workbook", "Book"])
    ),
    file_type!(
        ["mdb"],
        "application/vnd.ms-access",
        Check::Prefix(&[
            b"\x00\x01\x00\x00Standard Jet DB",
            b"\x00\x01\x00\x00Standard ACE DB"
        ])
    ),
    file_type!(["mpp"], "application/vnd.ms-project", Check::OleFile),
    file_type!(
        ["docx"],
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Check::Magic(&["application/vnd.openxmlformats-officedocument.wordprocessingml.document"])
    ),
    file_type!(
        ["docm"],
        "application/vnd.ms-word.document.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["dotx"],
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["dotm"],
        "application/vnd.ms-word.template.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["xlsx"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Check::Magic(&["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"])
    ),
    file_type!(
        ["xlsm"],
        "application/vnd.ms-excel.sheet.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["xlsb"],
        "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["xltx"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["xltm"],
        "application/vnd.ms-excel.template.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["xlam"],
        "application/vnd.ms-excel.addin.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["pptx"],
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Check::Magic(&[
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        ])
    ),
    file_type!(
        ["pptm"],
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["ppsx"],
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["ppsm"],
        "application/vnd.ms-powerpoint.slideshow.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["potx"],
        "application/vnd.openxmlformats-officedocument.presentationml.template",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["potm"],
        "application/vnd.ms-powerpoint.template.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["ppam"],
        "application/vnd.ms-powerpoint.addin.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["sldx"],
        "application/vnd.openxmlformats-officedocument.presentationml.slide",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["sldm"],
        "application/vnd.ms-powerpoint.slide.macroEnabled.12",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["onetoc", "onetoc2", "onetmp", "onepkg"],
        "application/onenote",
        Check::Unchecked
    ),
    file_type!(["oxps"], "application/oxps", Check::Prefix(ZIP)),
    file_type!(
        ["xps"],
        "application/vnd.ms-xpsdocument",
        Check::Prefix(ZIP)
    ),
    // OpenOffice formats.
    file_type!(
        ["odt"],
        "application/vnd.oasis.opendocument.text",
        Check::Magic(&["application/vnd.oasis.opendocument.text"])
    ),
    file_type!(
        ["odp"],
        "application/vnd.oasis.opendocument.presentation",
        Check::Magic(&["application/vnd.oasis.opendocument.presentation"])
    ),
    file_type!(
        ["ods"],
        "application/vnd.oasis.opendocument.spreadsheet",
        Check::Magic(&["application/vnd.oasis.opendocument.spreadsheet"])
    ),
    file_type!(
        ["odg"],
        "application/vnd.oasis.opendocument.graphics",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["odc"],
        "application/vnd.oasis.opendocument.chart",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["odb"],
        "application/vnd.oasis.opendocument.database",
        Check::Prefix(ZIP)
    ),
    file_type!(
        ["odf"],
        "application/vnd.oasis.opendocument.formula",
        Check::Prefix(ZIP)
    ),
    // WordPerfect formats.
    file_type!(
        ["wp", "wpd"],
        "application/wordperfect",
        Check::Prefix(&[b"\xFFWPC"])
    ),
    // iWork formats.
    file_type!(["key"], "application/vnd.apple.keynote", Check::Prefix(ZIP)),
    file_type!(
        ["numbers"],
        "application/vnd.apple.numbers",
        Check::Prefix(ZIP)
    ),
    file_type!(["pages"], "application/vnd.apple.pages", Check::Prefix(ZIP)),
];

/// The allowed type for an extension, in any letter case (`wp_check_filetype`).
pub(super) fn allowed_type(extension: &str) -> Option<&'static FileType> {
    ALLOWED_TYPES.iter().find(|file_type| {
        file_type
            .extensions
            .iter()
            .any(|ext| ext.eq_ignore_ascii_case(extension))
    })
}

/// The MIME type an allowed extension is stored with, or `None` when the
/// extension is not allowed.
pub fn mime_type_for(extension: &str) -> Option<&'static str> {
    allowed_type(extension).map(|file_type| file_type.mime_type)
}

/// Every allowed extension with its MIME type, in the order of the list.
pub fn allowed_mime_types() -> impl Iterator<Item = (&'static str, &'static str)> {
    ALLOWED_TYPES.iter().flat_map(|file_type| {
        file_type
            .extensions
            .iter()
            .map(|extension| (*extension, file_type.mime_type))
    })
}
