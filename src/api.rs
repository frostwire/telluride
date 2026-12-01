//! In-process entry points for embedders (the Android app through JNI, other
//! hosts through a C ABI later). They return the same JSON the CLI prints,
//! without the banner, and never panic.
//!
//! The Android courier used to call two Python functions through Chaquopy;
//! these two mirror their contracts exactly:
//! - [`query_video_json`]: JSON text, or `None` on any error (Python: `None`);
//! - [`query_playlist_json`]: JSON text; on error `{"type":"error","message":...}`.

use crate::app::{extract_playlist, extract_video};
use crate::extractor::Context;
use crate::http::Fetcher;
use crate::model::MAX_PLAYLIST_ENTRIES;
use crate::url::percent_decode;

/// Metadata of one video as compact JSON, or `None` when extraction fails.
/// The URL may arrive percent-encoded as a whole, like the Python API accepted.
pub fn query_video_json(fetcher: &dyn Fetcher, page_url: &str) -> Option<String> {
    query_video_answer(fetcher, page_url).ok()
}

/// Like [`query_video_json`], but a failure carries its reason: the error as the CLI prints it
/// (without the `ERROR: ` prefix), so an embedding app can tell the user why nothing was found
/// ("tik.porn is protected by Cloudflare's bot check ...") instead of showing an empty list.
///
/// # Errors
/// The text of the error that stopped the extraction.
pub fn query_video_answer(
    fetcher: &dyn Fetcher,
    page_url: &str,
) -> std::result::Result<String, String> {
    let ctx = Context {
        fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };
    let info = extract_video(&ctx, &percent_decode(page_url)).map_err(|e| e.to_string())?;
    serde_json::to_string(&info).map_err(|e| e.to_string())
}

/// A playlist or channel (at most 50 entries) as compact JSON; failures are
/// reported as a JSON error object, never as `None`.
pub fn query_playlist_json(fetcher: &dyn Fetcher, page_url: &str) -> String {
    let ctx = Context {
        fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };
    match extract_playlist(&ctx, &percent_decode(page_url)) {
        Ok(playlist) => {
            serde_json::to_string(&playlist).unwrap_or_else(|e| error_json(&e.to_string()))
        }
        Err(e) => error_json(&e.to_string()),
    }
}

/// `{"type":"error","message":...}` with the message JSON-escaped.
pub fn error_json(message: &str) -> String {
    serde_json::json!({ "type": "error", "message": message }).to_string()
}

/// The Telluride build, e.g. `49`.
pub fn version() -> String {
    format!(
        "telluride-rs {} (build {})",
        env!("CARGO_PKG_VERSION"),
        crate::app::BUILD
    )
}

/// Makes the first YouTube query fast: finds the current player, and when its preprocessed form
/// is not in the cache yet, downloads it and solves one throwaway challenge, which stores it.
/// That is the 2.3 s (on a laptop; several times that on a phone) a cold query pays once per
/// player version. Call it from a background thread some seconds after start-up. Returns the
/// player id, `None` when YouTube could not be reached or there is no solver in this build.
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
