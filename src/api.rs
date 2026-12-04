//! In-process entry points for embedders.
//!
//! The Android app calls these through JNI (`jni/src/lib.rs`, class
//! `com.frostwire.android.core.TellurideNative`); other hosts could call them
//! through a C ABI. They return the **same JSON the CLI prints, without the
//! banner**, and they **never panic**: a failure is a value, not an unwind
//! across the FFI boundary.
//!
//! The Android courier used to call two Python functions through Chaquopy;
//! these mirror their contracts exactly:
//!
//! - [`query_video_json`]: JSON text, or `None` on any error (Python: `None`);
//! - [`query_playlist_json`]: JSON text; on error `{"type":"error","message":...}`.
//!
//! [`query_video_answer`] is the same as the first but keeps the reason of a
//! failure, for apps that want to tell the user *why* nothing was found.
//!
//! Every function takes the [`Fetcher`] to use, so a host chooses its own
//! network stack (the JNI library passes a shared [`UreqFetcher`](crate::http::UreqFetcher))
//! and tests pass a fake.
//!
//! # Examples
//!
//! A failure to extract is a value, here with a fetcher that is always offline:
//!
//! ```
//! use telluride::api;
//! use telluride::error::{Error, Result};
//! use telluride::http::{Fetcher, Request, Response, Stream};
//!
//! struct Offline;
//! impl Fetcher for Offline {
//!     fn fetch(&self, _: &Request) -> Result<Response> {
//!         Err(Error::Network("no route to host".into()))
//!     }
//!     fn open(&self, _: &Request) -> Result<Stream> {
//!         Err(Error::Network("no route to host".into()))
//!     }
//! }
//!
//! assert_eq!(api::query_video_json(&Offline, "https://example.com/v"), None);
//! let why = api::query_video_answer(&Offline, "https://example.com/v").unwrap_err();
//! assert!(why.contains("no route to host"));
//! let playlist = api::query_playlist_json(&Offline, "https://example.com/list");
//! let v: serde_json::Value = serde_json::from_str(&playlist).unwrap();
//! assert_eq!(v["type"], "error");
//! ```

use crate::app::{extract_playlist, extract_video};
use crate::extractor::Context;
use crate::http::Fetcher;
use crate::model::MAX_PLAYLIST_ENTRIES;
use crate::url::percent_decode;

/// Metadata of one video as compact JSON, or `None` when extraction fails.
///
/// The URL may arrive percent-encoded as a whole (`https%3A%2F%2F...`), as the
/// Python API accepted. The JSON is a serialized [`Info`](crate::model::Info):
/// the keys FrostWire's `TellurideJSONResult` reads, pinned by
/// `tests/test_output_contract.rs`. Use [`query_video_answer`] when the reason
/// for a failure matters.
///
/// # Examples
///
/// ```no_run
/// use telluride::{api, http::UreqFetcher};
///
/// let fetcher = UreqFetcher::new(false);
/// if let Some(json) = api::query_video_json(&fetcher, "https://video.example.com/watch?v=ID") {
///     let v: serde_json::Value = serde_json::from_str(&json).unwrap();
///     println!("{}", v["title"]);
/// }
/// ```
pub fn query_video_json(fetcher: &dyn Fetcher, page_url: &str) -> Option<String> {
    query_video_answer(fetcher, page_url).ok()
}

/// Like [`query_video_json`], but a failure carries its reason: the error as the CLI prints it
/// (without the `ERROR: ` prefix), so an embedding app can tell the user why nothing was found
/// ("the site is protected by Cloudflare's bot check ...") instead of showing an empty list.
///
/// # Errors
/// The `Display` text of the [`Error`](crate::Error) that stopped the extraction.
///
/// # Examples
///
/// ```no_run
/// use telluride::{api, http::UreqFetcher};
///
/// let fetcher = UreqFetcher::new(false);
/// match api::query_video_answer(&fetcher, "https://example.com/gone") {
///     Ok(json) => println!("{json}"),
///     Err(reason) => eprintln!("could not extract: {reason}"),
/// }
/// ```
pub fn query_video_answer(
    fetcher: &dyn Fetcher,
    page_url: &str,
) -> std::result::Result<String, String> {
    let ctx = Context {
        fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };
    let info = extract_video(&ctx, &unwrap_encoded_url(page_url)).map_err(|e| e.to_string())?;
    serde_json::to_string(&info).map_err(|e| e.to_string())
}

/// Undoes percent-encoding only when the *whole* URL was encoded (`https%3A%2F%2Fhost%2Fp`), which
/// the old Python API tolerated and callers may still send. A normal URL, recognised by its
/// literal `://`, is returned untouched: decoding it would change its meaning (`?q=a%26b` would
/// become `?q=a&b`, `%20` a literal space).
///
/// # Examples
///
/// ```
/// use telluride::api::unwrap_encoded_url;
///
/// assert_eq!(unwrap_encoded_url("https%3A%2F%2Fexample.com%2Fa%2Fb.mp4"), "https://example.com/a/b.mp4");
/// assert_eq!(unwrap_encoded_url("https://example.com/?q=a%26b"), "https://example.com/?q=a%26b");
/// ```
pub fn unwrap_encoded_url(page_url: &str) -> String {
    if page_url.contains("://") {
        page_url.to_string()
    } else {
        percent_decode(page_url)
    }
}

/// A playlist or channel (at most [`MAX_PLAYLIST_ENTRIES`] entries) as compact JSON; failures are
/// reported as a JSON error object (see [`error_json`]), never as `None`.
///
/// The success shape is a serialized [`Playlist`](crate::model::Playlist) with
/// `"type":"playlist"`; entries are flat (nothing is resolved), and each
/// entry's `url` is what to pass back to [`query_video_json`].
///
/// # Examples
///
/// ```no_run
/// use telluride::{api, http::UreqFetcher};
///
/// let fetcher = UreqFetcher::new(false);
/// let json = api::query_playlist_json(&fetcher, "https://video.example.com/channel/NAME");
/// let v: serde_json::Value = serde_json::from_str(&json).unwrap();
/// if v["type"] == "error" {
///     eprintln!("{}", v["message"]);
/// }
/// ```
pub fn query_playlist_json(fetcher: &dyn Fetcher, page_url: &str) -> String {
    let ctx = Context {
        fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };
    match extract_playlist(&ctx, &unwrap_encoded_url(page_url)) {
        Ok(playlist) => {
            serde_json::to_string(&playlist).unwrap_or_else(|e| error_json(&e.to_string()))
        }
        Err(e) => error_json(&e.to_string()),
    }
}

/// `{"type":"error","message":...}` with the message JSON-escaped.
///
/// The playlist call's error shape, which the Android code distinguishes from
/// a playlist by its `type`.
///
/// # Examples
///
/// ```
/// let json = telluride::api::error_json("bad \"quote\"");
/// let v: serde_json::Value = serde_json::from_str(&json).unwrap();
/// assert_eq!(v["type"], "error");
/// assert_eq!(v["message"], "bad \"quote\"");
/// ```
pub fn error_json(message: &str) -> String {
    serde_json::json!({ "type": "error", "message": message }).to_string()
}

/// The Telluride version line, e.g. `telluride-rs 49.0.0 (build 49)`: the crate
/// version and the build number ([`BUILD`](crate::app::BUILD)) FrostWire shows in its about
/// box and logs.
///
/// # Examples
///
/// ```
/// assert!(telluride::api::version().contains("build"));
/// ```
pub fn version() -> String {
    format!(
        "telluride-rs {} (build {})",
        env!("CARGO_PKG_VERSION"),
        crate::app::BUILD
    )
}

/// Makes the first query to a site that needs a player challenge fast: finds the current player, and when its preprocessed form
/// is not in the cache yet, downloads it and solves one throwaway challenge, which stores it.
/// That is the 2.3 s (on a laptop; several times that on a phone) a cold query pays once per
/// player version. Call it from a background thread some seconds after start-up. Returns the
/// player id, `None` when the site could not be reached or there is no solver in this build
/// (the `js` cargo feature is off).
///
/// # Examples
///
/// ```no_run
/// use telluride::{api, http::UreqFetcher};
///
/// std::thread::spawn(|| {
///     let fetcher = UreqFetcher::new(false);
///     if let Some(player) = api::warm_up(&fetcher) {
///         println!("player {player} is cached");
///     }
/// });
/// ```
pub fn warm_up(fetcher: &dyn Fetcher) -> Option<String> {
    use crate::extractor::youtube::challenges::{
        fetch_iframe_player_id, needs_download_for_id, player_url_for_id, solve, Cache,
    };
    use crate::extractor::youtube::formats::Challenges;
    if !cfg!(feature = "js") {
        return None;
    }
    let id = fetch_iframe_player_id(fetcher)?;
    let cache = Cache::system();
    if needs_download_for_id(&cache, &id) {
        let mut needs = Challenges::default();
        needs.n.insert("telluridewarmup".to_string());
        solve(fetcher, &cache, &player_url_for_id(&id), None, &needs);
    }
    Some(id)
}
