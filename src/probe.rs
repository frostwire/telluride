//! The central dead-link check (yt-dlp's `_check_formats`).
//!
//! Extractors do not probe, the core does: after an extractor has produced a
//! video, [`check_info`] asks every direct media link for its first bytes and drops
//! the ones the server refuses, so no extractor can offer a link that answers
//! 403 or 410 to a non-browser client (the plain MP4s of some adult video websites do).
//! It runs in [`crate::app::extract_video`], which the CLI and the JNI entry
//! points both use.
//!
//! The rules:
//! - Only direct files (http/https, not HLS or DASH) are probed, with a ranged
//!   GET (`Range: bytes=0-255`) carrying the format's own headers, the page's and
//!   the standard ones, as the downloader will send them.
//! - Only a definite client refusal drops a format: any 4xx except 429. A 2xx,
//!   a 429, a 5xx, a timeout or a dropped connection keeps it.
//! - The first bytes of the answer are sniffed ([`classify`]): a link that
//!   serves an HLS playlist or DASH manifest (KVS sites redirect `get_file/...`
//!   links to one) is replaced by the streams it lists, and one that serves a web
//!   page with a 2xx (a login or error page) is dropped like a 4xx.
//! - At most [`MAX_PROBED`] formats, the best ones (extractors list formats
//!   worst to best), are probed, all at once, each limited to
//!   [`PROBE_TIMEOUT`]: extraction never waits longer than that.
//! - A page that is itself the file (a direct link given by the user) is not
//!   probed, and neither are the extractors in [`EXEMPT`].
//! - If probing leaves nothing, the video is reported as unavailable, as yt-dlp
//!   does, instead of returning an empty format list.
//!
//! The decision logic is split into small pure functions ([`is_refusal`], [`is_direct`],
//! [`classify`]) so it can be tested without a network; [`probe_formats`] and [`check_info`] add
//! the I/O through a [`Fetcher`], so they run against fakes too (`tests/test_probe*.rs`).
//!
//! # Examples
//!
//! ```
//! use telluride::model::Format;
//! use telluride::probe::{classify, is_direct, is_refusal, Served};
//!
//! assert!(is_refusal(403) && is_refusal(410));
//! assert!(!is_refusal(429) && !is_refusal(503)); // rate limits and outages say nothing about the link
//!
//! assert!(is_direct(&Format::new("a", "https://cdn.example.com/a.mp4", "mp4")));
//! assert!(!is_direct(&Format::new("b", "https://cdn.example.com/b.m3u8", "m3u8")));
//!
//! // A login page served with 200 is not a video.
//! assert_eq!(classify(Some("text/html; charset=utf-8"), b"<!DOCTYPE html><html>"), Served::Page);
//! assert_eq!(classify(None, b"#EXTM3U\n#EXT-X-STREAM-INF:"), Served::Playlist);
//! assert_eq!(classify(Some("video/mp4"), b"\x00\x00\x00\x18ftypmp42"), Served::Media);
//! ```

use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::{Format, Info};
use std::collections::BTreeMap;
use std::time::Duration;

/// How many direct formats are probed per video, best first: a bound on the requests one
/// extraction can trigger (sites with dozens of formats would otherwise fire dozens at once).
pub const MAX_PROBED: usize = 12;

/// The longest any one probe may take; the probes run at the same time, so
/// this is also the longest the whole check waits.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Extractors whose links are never probed. One large video website validates its own links
/// (a TV-client probe in its extractor) and has dozens of formats per
/// video, so a second pass would only add latency.
pub const EXEMPT: &[&str] = &["Youtube"];

/// The message yt-dlp gives when no format survives; the text of the [`Error::Download`] that
/// [`check_info`] returns. FrostWire matches it, so do not reword it.
pub const NOT_AVAILABLE: &str = "Requested format is not available";

/// Whether a server answer means the link is dead: a client error other than
/// 429 (rate limiting says nothing about the link itself). Redirects, successes and server
/// errors are never a refusal.
pub fn is_refusal(status: u16) -> bool {
    (400..500).contains(&status) && status != 429
}

/// Whether `f` is a plain file this check can test: an `http(s)` URL whose protocol is plain
/// (`None`, `http` or `https`) and which does not look like an HLS or DASH manifest.
pub fn is_direct(f: &Format) -> bool {
    let plain_protocol = matches!(f.protocol.as_deref(), None | Some("http" | "https"));
    let lower = f.url.to_ascii_lowercase();
    plain_protocol
        && (lower.starts_with("http://") || lower.starts_with("https://"))
        && !lower.contains(".m3u8")
        && !lower.contains(".mpd")
}

/// What a direct link really serves, from its media type and first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// A media file (or something that cannot be told apart from one).
    Media,
    /// An HLS playlist: the link is a stream, not a file.
    Playlist,
    /// A DASH manifest.
    Dash,
    /// A web page or text, served with a 2xx: a login, consent or error page.
    Page,
}

/// Classifies an answer by its `Content-Type` and its first bytes. The first
/// bytes win over the type, which servers get wrong or leave out. Only the first 256 bytes are
/// looked at; a BOM and leading whitespace are skipped. A `text/plain` or `application/json`
/// answer counts as [`Served::Page`] (an API error is not media), and anything unrecognized
/// counts as [`Served::Media`] so an odd but real file is never dropped.
pub fn classify(content_type: Option<&str>, head: &[u8]) -> Served {
    let ct = content_type
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let text = String::from_utf8_lossy(&head[..head.len().min(256)]);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("#extm3u") {
        return Served::Playlist;
    }
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        return Served::Page;
    }
    if lower.contains("<mpd") && lower.starts_with("<") {
        return Served::Dash;
    }
    match ct.as_str() {
        "application/vnd.apple.mpegurl"
        | "application/x-mpegurl"
        | "audio/mpegurl"
        | "audio/x-mpegurl" => Served::Playlist,
        "application/dash+xml" => Served::Dash,
        "text/html" | "application/xhtml+xml" | "text/plain" | "application/json" => Served::Page,
        _ => Served::Media,
    }
}

/// What the check decided about one direct link (private: only [`probe_formats`] consumes it).
enum Verdict {
    /// Keep it.
    Alive,
    /// Drop it.
    Dead,
    /// It is a stream or manifest: list these formats instead.
    Replace(Vec<Format>),
}

/// How many leading bytes of a link's answer are read to tell what it is.
const SNIFF_BYTES: u64 = 256;

/// Asks the link for its first bytes and decides what to do with it. Any transport failure keeps
/// the link: a flaky network must not make good links vanish.
fn check_link(fetcher: &dyn Fetcher, f: &Format, base: &BTreeMap<String, String>) -> Verdict {
    let headers = crate::download::transfer::merge_headers(base, &f.http_headers);
    let mut req = Request::get(&f.url).timeout(PROBE_TIMEOUT);
    for (k, v) in &headers {
        req = req.header(k, v);
    }
    let req = req.header("Range", &format!("bytes=0-{}", SNIFF_BYTES - 1));
    // `open`, not `fetch`: a server that ignores `Range` would otherwise send
    // the whole file. Only the first bytes are read, the rest is dropped unread.
    let stream = match fetcher.open(&req) {
        Ok(stream) => stream,
        Err(_) => return Verdict::Alive,
    };
    if is_refusal(stream.status) {
        return Verdict::Dead;
    }
    if !(200..300).contains(&stream.status) {
        return Verdict::Alive;
    }
    let mut head = Vec::new();
    {
        use std::io::Read;
        let _ = stream.reader.take(SNIFF_BYTES).read_to_end(&mut head);
    }
    match classify(
        stream.headers.get("content-type").map(String::as_str),
        &head,
    ) {
        Served::Media => Verdict::Alive,
        Served::Page => Verdict::Dead,
        Served::Playlist => {
            // the format's own headers (the standard ones are sent anyway)
            let std = crate::http::std_headers();
            let own: Vec<(&str, &str)> = headers
                .iter()
                .filter(|(k, v)| std.get(*k) != Some(*v))
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let formats =
                crate::scrape::hls_formats_headers(fetcher, &f.url, Some("hls"), false, &own);
            Verdict::Replace(formats)
        }
        Served::Dash => Verdict::Replace(crate::scrape::dash_formats(fetcher, &f.url, "dash")),
    }
}

/// Checks the [`MAX_PROBED`] best direct `formats`: drops the dead links and
/// swaps a link that serves a playlist or manifest for the streams it lists.
/// `base` holds the headers every format inherits (the page's and the
/// standard ones); each format's own win. The probes run in parallel threads (hence the
/// `Sync` bound on [`Fetcher`]), so the whole call takes about one [`PROBE_TIMEOUT`] at most.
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
    let verdicts: BTreeMap<usize, Verdict> = std::thread::scope(|scope| {
        let handles: Vec<_> = probed
            .iter()
            .map(|&i| {
                let f = &formats[i];
                (i, scope.spawn(move || check_link(fetcher, f, base)))
            })
            .collect();
        handles
            .into_iter()
            .map(|(i, h)| (i, h.join().unwrap_or(Verdict::Alive)))
            .collect()
    });
    if verdicts.values().all(|v| matches!(v, Verdict::Alive)) {
        return;
    }
    let mut verdicts = verdicts;
    let mut out: Vec<Format> = Vec::with_capacity(formats.len());
    let mut replaced_urls: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (i, f) in std::mem::take(formats).into_iter().enumerate() {
        match verdicts.remove(&i) {
            None | Some(Verdict::Alive) => out.push(f),
            Some(Verdict::Dead) => {}
            Some(Verdict::Replace(list)) => {
                // two links that lead to the same playlist list its streams once
                for r in list {
                    if replaced_urls.insert(r.url.clone()) {
                        out.push(r);
                    }
                }
            }
        }
    }
    *formats = out;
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
