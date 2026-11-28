//! The upload allowlist is WordPress's: the same extensions with the same MIME types, and an
//! extension outside the list is refused (the approach of `wp_check_filetype`).

use mission_control_core::media::{UploadError, allowed_mime_types, mime_type_for, validate};

const MAX: u64 = 1024 * 1024;

/// `get_allowed_mime_types()` of WordPress 7.1.3 for a user without `unfiltered_html`: the
/// entries of `wp_get_mime_types()`, one row per extension, less `swf`, `exe`, `htm`, `html`
/// and `js`.
const WORDPRESS_ALLOWED: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("jpe", "image/jpeg"),
    ("gif", "image/gif"),
    ("png", "image/png"),
    ("bmp", "image/bmp"),
    ("tiff", "image/tiff"),
    ("tif", "image/tiff"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("ico", "image/x-icon"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("heics", "image/heic-sequence"),
    ("heifs", "image/heif-sequence"),
    ("asf", "video/x-ms-asf"),
    ("asx", "video/x-ms-asf"),
    ("wmv", "video/x-ms-wmv"),
    ("wmx", "video/x-ms-wmx"),
    ("wm", "video/x-ms-wm"),
    ("avi", "video/avi"),
    ("divx", "video/divx"),
    ("flv", "video/x-flv"),
    ("mov", "video/quicktime"),
    ("qt", "video/quicktime"),
    ("mpeg", "video/mpeg"),
    ("mpg", "video/mpeg"),
    ("mpe", "video/mpeg"),
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("ogv", "video/ogg"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
    ("3gp", "video/3gpp"),
    ("3gpp", "video/3gpp"),
    ("3g2", "video/3gpp2"),
    ("3gp2", "video/3gpp2"),
    ("txt", "text/plain"),
    ("asc", "text/plain"),
    ("c", "text/plain"),
    ("cc", "text/plain"),
    ("h", "text/plain"),
    ("srt", "text/plain"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("ics", "text/calendar"),
    ("rtx", "text/richtext"),
    ("css", "text/css"),
    ("vtt", "text/vtt"),
    ("dfxp", "application/ttaf+xml"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mpeg"),
    ("m4b", "audio/mpeg"),
    ("aac", "audio/aac"),
    ("ra", "audio/x-realaudio"),
    ("ram", "audio/x-realaudio"),
    ("wav", "audio/wav"),
    ("x-wav", "audio/wav"),
    ("ogg", "audio/ogg"),
    ("oga", "audio/ogg"),
    ("flac", "audio/flac"),
    ("mid", "audio/midi"),
    ("midi", "audio/midi"),
    ("wma", "audio/x-ms-wma"),
    ("wax", "audio/x-ms-wax"),
    ("mka", "audio/x-matroska"),
    ("rtf", "application/rtf"),
    ("pdf", "application/pdf"),
    ("class", "application/java"),
    ("tar", "application/x-tar"),
    ("zip", "application/zip"),
    ("gz", "application/x-gzip"),
    ("gzip", "application/x-gzip"),
    ("rar", "application/rar"),
    ("7z", "application/x-7z-compressed"),
    ("psd", "application/octet-stream"),
    ("xcf", "application/octet-stream"),
    ("doc", "application/msword"),
    ("pot", "application/vnd.ms-powerpoint"),
    ("pps", "application/vnd.ms-powerpoint"),
    ("ppt", "application/vnd.ms-powerpoint"),
    ("wri", "application/vnd.ms-write"),
    ("xla", "application/vnd.ms-excel"),
    ("xls", "application/vnd.ms-excel"),
    ("xlt", "application/vnd.ms-excel"),
    ("xlw", "application/vnd.ms-excel"),
    ("mdb", "application/vnd.ms-access"),
    ("mpp", "application/vnd.ms-project"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("docm", "application/vnd.ms-word.document.macroEnabled.12"),
    (
        "dotx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    ),
    ("dotm", "application/vnd.ms-word.template.macroEnabled.12"),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("xlsm", "application/vnd.ms-excel.sheet.macroEnabled.12"),
    (
        "xlsb",
        "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
    ),
    (
        "xltx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    ),
    ("xltm", "application/vnd.ms-excel.template.macroEnabled.12"),
    ("xlam", "application/vnd.ms-excel.addin.macroEnabled.12"),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    (
        "pptm",
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
    ),
    (
        "ppsx",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    ),
    (
        "ppsm",
        "application/vnd.ms-powerpoint.slideshow.macroEnabled.12",
    ),
    (
        "potx",
        "application/vnd.openxmlformats-officedocument.presentationml.template",
    ),
    (
        "potm",
        "application/vnd.ms-powerpoint.template.macroEnabled.12",
    ),
    (
        "ppam",
        "application/vnd.ms-powerpoint.addin.macroEnabled.12",
    ),
    (
        "sldx",
        "application/vnd.openxmlformats-officedocument.presentationml.slide",
    ),
    (
        "sldm",
        "application/vnd.ms-powerpoint.slide.macroEnabled.12",
    ),
    ("onetoc", "application/onenote"),
    ("onetoc2", "application/onenote"),
    ("onetmp", "application/onenote"),
    ("onepkg", "application/onenote"),
    ("oxps", "application/oxps"),
    ("xps", "application/vnd.ms-xpsdocument"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odg", "application/vnd.oasis.opendocument.graphics"),
    ("odc", "application/vnd.oasis.opendocument.chart"),
    ("odb", "application/vnd.oasis.opendocument.database"),
    ("odf", "application/vnd.oasis.opendocument.formula"),
    ("wp", "application/wordperfect"),
    ("wpd", "application/wordperfect"),
    ("key", "application/vnd.apple.keynote"),
    ("numbers", "application/vnd.apple.numbers"),
    ("pages", "application/vnd.apple.pages"),
];

/// Extensions WordPress removes from its list: `swf` and `exe` always, `htm`, `html` and `js`
/// without `unfiltered_html`.
const WORDPRESS_REMOVED: &[&str] = &["swf", "exe", "htm", "html", "js"];

#[test]
fn the_allowlist_matches_wordpresss_list() {
    let ours: Vec<(&str, &str)> = allowed_mime_types().collect();
    assert_eq!(ours.len(), WORDPRESS_ALLOWED.len());
    for (extension, mime_type) in WORDPRESS_ALLOWED {
        assert_eq!(
            mime_type_for(extension),
            Some(*mime_type),
            "the extension {extension}"
        );
        assert!(ours.contains(&(*extension, *mime_type)), "{extension}");
    }
}

#[test]
fn extensions_match_in_any_letter_case() {
    assert_eq!(mime_type_for("JPG"), Some("image/jpeg"));
    assert!(mime_type_for("Docx").is_some());
}

#[test]
fn extensions_outside_the_list_have_no_type() {
    for extension in WORDPRESS_REMOVED.iter().chain(&[
        "svg", "sh", "py", "pl", "rb", "cgi", "asp", "jsp", "htaccess", "",
    ]) {
        assert_eq!(mime_type_for(extension), None, "{extension}");
    }
}

#[test]
fn a_file_of_an_allowed_type_is_accepted() {
    for (name, bytes, mime_type) in [
        ("main.c", &b"int main(void) { return 0; }"[..], "text/plain"),
        ("style.css", b"body { color: red }", "text/css"),
        (
            "captions.dfxp",
            b"<tt xmlns=\"http://www.w3.org/ns/ttml\"/>",
            "application/ttaf+xml",
        ),
        ("pack.zip", b"PK\x03\x04data", "application/zip"),
        ("pack.gz", b"\x1f\x8b\x08\0data", "application/x-gzip"),
        (
            "pack.7z",
            b"7z\xbc\xaf\x27\x1cdata",
            "application/x-7z-compressed",
        ),
        ("pack.rar", b"Rar!\x1a\x07\0data", "application/rar"),
        (
            "Macro.DOCM",
            b"PK\x03\x04data",
            "application/vnd.ms-word.document.macroEnabled.12",
        ),
        (
            "book.pages",
            b"PK\x03\x04data",
            "application/vnd.apple.pages",
        ),
        ("letter.wpd", b"\xffWPCdata", "application/wordperfect"),
        ("Hello.class", b"\xca\xfe\xba\xbe\0\0", "application/java"),
        (
            "icon.psd",
            b"8BPS\0\x01\0\0\0\0\0\0",
            "application/octet-stream",
        ),
    ] {
        let upload = validate(name, bytes, MAX).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(upload.mime_type, mime_type, "{name}");
    }
}

#[test]
fn a_file_of_a_type_outside_the_list_is_refused_whatever_its_bytes() {
    for (name, bytes) in [
        ("run.py", &b"print(1)"[..]),
        ("run.pl", b"print 1;"),
        ("run.rb", b"puts 1"),
        ("run.cgi", b"#!/bin/sh\necho"),
        ("run.asp", b"<% 1 %>"),
        ("run.jsp", b"<% 1 %>"),
        ("run.sh", b"echo 1"),
        ("setup.exe", b"MZ\x90\0"),
        ("movie.swf", b"FWS\x09"),
        ("page.html", b"<html></html>"),
        ("page.htm", b"<html></html>"),
        ("app.js", b"alert(1)"),
        ("logo.svg", b"<svg/>"),
        ("a.txt.py", b"hi"),
    ] {
        assert!(
            matches!(
                validate(name, bytes, MAX),
                Err(UploadError::TypeNotAllowed { .. })
            ),
            "{name}"
        );
    }
}

#[test]
fn bytes_that_are_not_the_claimed_type_are_refused_for_the_added_types() {
    for (name, bytes) in [
        ("pack.zip", &b"not a zip"[..]),
        ("pack.gz", b"not gzip"),
        ("Hello.class", b"not java"),
        ("macro.docm", b"MZ\x90\0"),
    ] {
        assert!(
            matches!(
                validate(name, bytes, MAX),
                Err(UploadError::ContentMismatch { .. })
            ),
            "{name}"
        );
    }
}
