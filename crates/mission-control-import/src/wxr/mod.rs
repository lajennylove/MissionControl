//! WordPress eXtended RSS (WXR 1.2): the model and the streaming reader.

mod model;
mod parse;

pub use model::*;
pub use parse::{parse_reader, parse_str};

/// Why a WXR file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WxrError {
    /// Not well-formed XML. `line` is the line where the reader stopped.
    Xml { line: u64, message: String },
    /// Well-formed XML, but not a WordPress export (no `wp` namespace, or not an RSS document).
    NotWxr { message: String },
    /// A WordPress export of another version. Only 1.2 is read.
    UnsupportedVersion { version: String },
    /// A value that must be a number is not one.
    InvalidValue {
        line: u64,
        element: String,
        value: String,
    },
    /// The input could not be read.
    Io { message: String },
}

impl std::fmt::Display for WxrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Xml { line, message } => write!(f, "line {line}: {message}"),
            Self::NotWxr { message } => write!(f, "not a WordPress export: {message}"),
            Self::UnsupportedVersion { version } => {
                write!(f, "unsupported WXR version {version}; only 1.2 is read")
            }
            Self::InvalidValue {
                line,
                element,
                value,
            } => {
                write!(f, "line {line}: {element} is not a number: {value:?}")
            }
            Self::Io { message } => write!(f, "cannot read the file: {message}"),
        }
    }
}

impl std::error::Error for WxrError {}
