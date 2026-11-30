//! The central dead-link check (yt-dlp's `_check_formats`).
//!
//! Extractors do not probe, the core does: after an extractor has produced a
//! video, [`check_info`] asks every direct media link for one byte and drops
//! the ones the server refuses, so no extractor can offer a link that answers
//! 403 or 410 to a non-browser client (xHamster's and YouPorn's plain MP4s do).
//! It runs in [`crate::app::extract_video`], which the CLI and the JNI entry
//! points both use.
//!
//! The rules:
//! - Only direct files (http/https, not HLS or DASH) are probed, with a ranged
//!   GET (`Range: bytes=0-0`) carrying the format's own headers, the page's and
//!   the standard ones, as the downloader will send them.
//! - Only a definite client refusal drops a format: any 4xx except 429. A 2xx,
//!   a 429, a 5xx, a timeout or a dropped connection keeps it.
//! - At most [`MAX_PROBED`] formats, the best ones (extractors list formats
//!   worst to best), are probed, all at once, each limited to
//!   [`PROBE_TIMEOUT`]: extraction never waits longer than that.
//! - A page that is itself the file (a direct link given by the user) is not
//!   probed, and neither are the extractors in [`EXEMPT`].
//! - If probing leaves nothing, the video is reported as unavailable, as yt-dlp
//!   does, instead of returning an empty format list.

use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::{Format, Info};
use std::collections::BTreeMap;
use std::time::Duration;

/// How many direct formats are probed per video, best first.
pub const MAX_PROBED: usize = 12;

/// The longest any one probe may take; the probes run at the same time, so
/// this is also the longest the whole check waits.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(6);

/// Extractors whose links are never probed. YouTube validates its own links
/// (the TV-client probe in `extractor::youtube`) and has dozens of formats per
/// video, so a second pass would only add latency.
pub const EXEMPT: &[&str] = &["Youtube"];

/// The message yt-dlp gives when no format survives.
pub const NOT_AVAILABLE: &str = "Requested format is not available";

/// Whether a server answer means the link is dead: a client error other than
/// 429 (rate limiting says nothing about the link itself).
pub fn is_refusal(status: u16) -> bool {
    (400..500).contains(&status) && status != 429
}

/// Whether `f` is a plain file this check can test.
fn is_direct(f: &Format) -> bool {
    let plain_protocol = matches!(f.protocol.as_deref(), None | Some("http" | "https"));
    let lower = f.url.to_ascii_lowercase();
    plain_protocol
        && (lower.starts_with("http://") || lower.starts_with("https://"))
        && !lower.contains(".m3u8")
        && !lower.contains(".mpd")
}

/// Whether the link answers a one-byte request.
fn is_alive(fetcher: &dyn Fetcher, f: &Format, base: &BTreeMap<String, String>) -> bool {
    let headers = crate::download::transfer::merge_headers(base, &f.http_headers);
    let mut req = Request::get(&f.url).timeout(PROBE_TIMEOUT);
    for (k, v) in &headers {
        req = req.header(k, v);
    }
    let req = req.header("Range", "bytes=0-0");
    // `open`, not `fetch`: a server that ignores `Range` would otherwise send
    // the whole file. The stream is dropped unread.
    match fetcher.open(&req) {
        Ok(stream) => !is_refusal(stream.status),
        Err(_) => true,
    }
}

/// Drops the dead links among the [`MAX_PROBED`] best direct `formats`.
/// `base` holds the headers every format inherits (the page's and the
/// standard ones); each format's own win.
pub fn probe_formats(
    fetcher: &dyn Fetcher,
    formats: &mut Vec<Format>,
    base: &BTreeMap<String, String>,
) {
    let probed: Vec<usize> = formats
        .iter()
        .enumerate()
        .filter(|(_, f)| is_direct(f))
        .map(|(i, _)| i)
        .rev()
        .take(MAX_PROBED)
        .collect();
    if probed.is_empty() {
        return;
    }
    let dead: Vec<usize> = std::thread::scope(|scope| {
        let handles: Vec<_> = probed
            .iter()
            .map(|&i| {
                let f = &formats[i];
                (i, scope.spawn(move || is_alive(fetcher, f, base)))
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|(i, h)| (!h.join().unwrap_or(true)).then_some(i))
            .collect()
    });
    if dead.is_empty() {
        return;
    }
    let mut index = 0;
    formats.retain(|_| {
        let keep = !dead.contains(&index);
        index += 1;
        keep
    });
}

/// The central step: removes the dead direct links of `info`.
///
/// # Errors
/// [`Error::Download`] with yt-dlp's "Requested format is not available" when
/// the video had formats and none is left.
pub fn check_info(fetcher: &dyn Fetcher, info: &mut Info) -> Result<()> {
    if EXEMPT.contains(&info.extractor_key.as_str()) || info.formats.is_empty() {
        return Ok(());
    }
    // The user pasted the file itself: nothing to second-guess.
    if info.formats.len() == 1 && info.formats[0].url == info.webpage_url {
        return Ok(());
    }
    let base =
        crate::download::transfer::merge_headers(&crate::http::std_headers(), &info.http_headers);
    probe_formats(fetcher, &mut info.formats, &base);
    if info.formats.is_empty() {
        return Err(Error::Download(NOT_AVAILABLE.into()));
    }
    Ok(())
}
