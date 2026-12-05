//! The single error type of the library.
//!
//! Network bytes are untrusted, so no code path in this crate may panic on
//! them: every failure is one of the [`Error`] variants. The `Display` text of
//! an error is what follows `ERROR: ` in the line FrostWire's `TellurideParser`
//! reports (see `tests/test_output_contract.rs`), so the wording of these
//! messages is part of the user interface: most of them mimic yt-dlp's.
//!
//! The crate deliberately has no `thiserror`/`anyhow` dependency; [`Error`] is a
//! plain enum with hand-written [`Display`](std::fmt::Display), and it
//! implements [`std::error::Error`] so it works with `?` and `Box<dyn Error>`
//! in application code.
//!
//! # Examples
//!
//! Matching on the failure class and printing the line FrostWire would see:
//!
//! ```
//! use telluride::Error;
//!
//! let err = Error::Http { status: 404, url: "https://example.com/v/1".into() };
//! assert_eq!(format!("ERROR: {err}"), "ERROR: HTTP Error 404: https://example.com/v/1");
//!
//! match err {
//!     Error::Http { status: 404 | 410, .. } => println!("the video is gone"),
//!     other => println!("something else: {other}"),
//! }
//! ```
//!
//! Errors raised by `?` on `std::io` and `serde_json` results are converted
//! automatically:
//!
//! ```
//! use telluride::Error;
//!
//! fn parse(text: &str) -> telluride::Result<serde_json::Value> {
//!     Ok(serde_json::from_str(text)?)
//! }
//! assert!(matches!(parse("{"), Err(Error::Parse(_))));
//! ```

use std::fmt;

/// Everything that can go wrong while extracting or downloading.
///
/// One variant per failure *class*, so a caller can decide what to do (retry a
/// [`Network`](Error::Network) error, tell the user about an
/// [`Extractor`](Error::Extractor) one) without parsing text. Messages never
/// embed raw response bodies, which can carry live tokens; they are cut with
/// [`util::truncate_for_log`](crate::util::truncate_for_log) first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Bad command line (no URL given, ...). Displays as the bare message.
    Usage(String),
    /// The URL could not be parsed. Carries the (truncated) offending text.
    InvalidUrl(String),
    /// Connection, DNS, TLS or timeout failure: the server was never heard
    /// from. Often worth retrying.
    Network(String),
    /// The server answered with a non-success status.
    Http {
        /// HTTP status code.
        status: u16,
        /// The URL that was requested (truncated for logging).
        url: String,
    },
    /// A page, manifest or API answer did not have the expected shape: the
    /// site changed, or the answer was not what the extractor expects.
    Parse(String),
    /// No extractor handles this URL, or the site refuses without a login.
    Unsupported(String),
    /// An extractor knows why it failed (geo block, removed video, a site's
    /// bot check, ...). Displays as `[Key] message`, like yt-dlp.
    Extractor {
        /// The extractor key, e.g. `Generic`.
        extractor: &'static str,
        /// Human readable reason, safe to show to the user.
        message: String,
    },
    /// Filesystem failure while downloading.
    Io(String),
    /// A media transfer failed (HTTP refusal, retries exhausted, no usable
    /// format); the text is the whole message, as yt-dlp words it.
    Download(String),
    /// Merging, rewrapping or copying audio out of a media file failed (the container code refused
    /// the streams or the file is corrupt).
    Postprocessing(String),
    /// The embedded JavaScript engine failed (it only exists with the `js`
    /// feature, but the variant is always present so matches are portable).
    Js(String),
}

/// Result alias used across the crate: `Result<T>` is `Result<T, Error>`.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Builds an [`Error::Extractor`], the usual way for a site extractor to
    /// say *why* it found nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::Error;
    ///
    /// let e = Error::extractor("Example", "This video is private");
    /// assert_eq!(e.to_string(), "[Example] This video is private");
    /// ```
    pub fn extractor(extractor: &'static str, message: impl Into<String>) -> Self {
        Error::Extractor {
            extractor,
            message: message.into(),
        }
    }
}

/// Renders the text that follows `ERROR: ` in Telluride's output.
///
/// The prefixes ("Unable to download webpage:", "HTTP Error", ...) follow
/// yt-dlp so FrostWire's pattern matching on error text keeps working.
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

/// Filesystem errors become [`Error::Io`]; only the message is kept, which is
/// what keeps [`Error`] `Clone + Eq`.
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

/// JSON syntax errors become [`Error::Parse`].
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Parse(format!("invalid JSON: {e}"))
    }
}
