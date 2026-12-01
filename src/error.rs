//! The single error type of the library.
//!
//! Network bytes are untrusted, so no code path in this crate may panic on
//! them: every failure is one of these variants. `Display` renders the text
//! after `ERROR: ` in the line FrostWire's `TellurideParser` reports.

use std::fmt;

/// Everything that can go wrong while extracting or downloading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Bad command line.
    Usage(String),
    /// The URL could not be parsed.
    InvalidUrl(String),
    /// Connection, DNS, TLS or timeout failure.
    Network(String),
    /// The server answered with a non-success status.
    Http {
        /// HTTP status code.
        status: u16,
        /// The URL that was requested.
        url: String,
    },
    /// A page, manifest or API answer did not have the expected shape.
    Parse(String),
    /// No extractor handles this URL, or the site refuses without a login.
    Unsupported(String),
    /// An extractor knows why it failed (geo block, removed video, ...).
    Extractor {
        /// The extractor key, e.g. `Youtube`.
        extractor: &'static str,
        /// Human readable reason.
        message: String,
    },
    /// Filesystem failure while downloading.
    Io(String),
    /// A media transfer failed (HTTP refusal, retries exhausted, no usable
    /// format); the text is the whole message, as yt-dlp words it.
    Download(String),
    /// ffmpeg is missing or failed while merging or converting.
    Postprocessing(String),
    /// The embedded JavaScript engine failed.
    Js(String),
}

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Convenience constructor for an extractor-specific failure.
    pub fn extractor(extractor: &'static str, message: impl Into<String>) -> Self {
        Error::Extractor {
            extractor,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(m) => write!(f, "{m}"),
            Error::InvalidUrl(u) => write!(f, "'{u}' is not a valid URL"),
            Error::Network(m) => write!(f, "Unable to download webpage: {m}"),
            Error::Http { status, url } => write!(f, "HTTP Error {status}: {url}"),
            Error::Parse(m) => write!(f, "Unable to parse: {m}"),
            Error::Unsupported(m) => write!(f, "Unsupported URL: {m}"),
            Error::Extractor { extractor, message } => write!(f, "[{extractor}] {message}"),
            Error::Io(m) => write!(f, "I/O error: {m}"),
            Error::Download(m) => write!(f, "{m}"),
            Error::Postprocessing(m) => write!(f, "Postprocessing: {m}"),
            Error::Js(m) => write!(f, "JavaScript engine error: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Parse(format!("invalid JSON: {e}"))
    }
}
