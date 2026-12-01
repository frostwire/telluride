//! HLS (`m3u8_native`) downloading: fetch the playlist (picking the best
//! variant when handed a master), turn segments, `EXT-X-MAP` sections and
//! AES-128 keys into [`FragmentJob`]s and let [`super::fragments`] fetch them.
//!
//! Mirrors `yt_dlp/downloader/hls.py` for VOD playlists. Live playlists and
//! SAMPLE-AES are refused with a clear message (yt-dlp hands those to ffmpeg).
//!
//! ```text
//!   url ─fetch─▶ master? ─yes─▶ parse_master ─▶ sort ─▶ best variant URL ─┐
//!                  │ no (media playlist)                       (max 3 hops)│
//!                  ▼                                                       │
//!              parse_media ◀───────────────────────────────────────────────┘
//!                  │ jobs_of
//!                  ▼
//!   [init?] seg0 seg1 ...  as Vec<FragmentJob> (key + IV per encrypted segment)
//! ```
//!
//! # Example
//!
//! ```
//! use telluride::download::hls::jobs_of;
//! use telluride::formats::m3u8::parse_media;
//! use telluride::url::Url;
//!
//! let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.ts\n#EXTINF:4,\nb.ts\n#EXT-X-ENDLIST\n";
//! let base = Url::parse("https://cdn.example/v/index.m3u8").unwrap();
//! let jobs = jobs_of(&parse_media(text, &base).unwrap()).unwrap();
//! assert_eq!(jobs.len(), 2);
//! assert_eq!(jobs[0].url, "https://cdn.example/v/a.ts");
//!
//! // A live playlist (no ENDLIST) is refused, not half-downloaded.
//! let live = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.ts\n";
//! assert!(jobs_of(&parse_media(live, &base).unwrap()).is_err());
//! ```

use super::fragments::{Decrypt, FragmentJob};
use super::transfer::reason;
use crate::error::{Error, Result};
use crate::formats::m3u8::{
    is_media_playlist, parse_master, parse_media, KeyMethod, M3u8Options, MediaPlaylist, Segment,
};
use crate::formats::sort::sort_by_preference;
use crate::formats::sort::SortSpec;
use crate::http::{Fetcher, Request};
use crate::url::Url;
use std::collections::BTreeMap;

/// How many master-to-media hops are followed (a master pointing at a master
/// would otherwise loop forever).
const MAX_HOPS: usize = 3;

/// Fetches a text resource (a manifest), returning `(final url, body)`.
///
/// The final URL, after redirects, is the base for resolving relative
/// references. `what` names the resource in the error (`m3u8`, `MPD`) in
/// yt-dlp's wording. Any non-2xx status is an error.
pub(crate) fn fetch_text(
    fetcher: &dyn Fetcher,
    url: &str,
    headers: &BTreeMap<String, String>,
    what: &str,
) -> Result<(String, String)> {
    let mut req = Request::get(url);
    req.headers = headers.clone();
    let resp = fetcher
        .fetch(&req)
        .map_err(|e| Error::Download(format!("Unable to download {what} information: {e}")))?;
    if !(200..300).contains(&resp.status) {
        return Err(Error::Download(format!(
            "Unable to download {what} information: HTTP Error {}: {}",
            resp.status,
            reason(resp.status)
        )));
    }
    Ok((resp.final_url.clone(), resp.text()))
}

/// Resolves `url` to a media playlist, following a master to its best variant
/// (the last format after sorting with the default [`SortSpec`]) for at most
/// [`MAX_HOPS`] hops.
fn media_playlist(
    fetcher: &dyn Fetcher,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Result<MediaPlaylist> {
    let mut target = url.to_string();
    for _ in 0..MAX_HOPS {
        let (final_url, text) = fetch_text(fetcher, &target, headers, "m3u8")?;
        let base = Url::parse(&final_url)?;
        if is_media_playlist(&text) {
            return parse_media(&text, &base);
        }
        let mut master = parse_master(&text, &base, &M3u8Options::default())?;
        if master.has_drm {
            return Err(drm());
        }
        sort_by_preference(&mut master.formats, &SortSpec::default());
        target = master
            .formats
            .last()
            .map(|f| f.format.url.clone())
            .ok_or_else(|| {
                Error::Download(
                    "Unable to download m3u8 information: the playlist lists no streams".into(),
                )
            })?;
    }
    Err(Error::Download(
        "Unable to download m3u8 information: too many nested playlists".into(),
    ))
}

/// The error for DRM-protected streams (FairPlay, PlayReady, Flash Access).
fn drm() -> Error {
    Error::Download("This video is DRM protected".into())
}

/// Turns one segment into a job, attaching AES-128 decryption (key URL and
/// IV, RFC 8216 section 5.2) when a supported key covers it.
fn job_for(playlist: &MediaPlaylist, seg: &Segment, is_init: bool) -> Result<FragmentJob> {
    let decrypt = match playlist.key_for(seg) {
        None => None,
        Some(k) if k.method == KeyMethod::Aes128 && k.is_supported() => {
            let key_url = k.uri.clone().ok_or_else(|| {
                Error::Download("unable to download video data: an AES-128 key has no URI".into())
            })?;
            let iv = playlist.iv_for(seg).unwrap_or([0; 16]);
            Some(Decrypt { key_url, iv })
        }
        Some(_) => return Err(sample_aes()),
    };
    Ok(FragmentJob {
        url: seg.url.clone(),
        byte_range: seg.byte_range,
        decrypt,
        is_init,
    })
}

/// The error for encryption methods we cannot undo.
fn sample_aes() -> Error {
    Error::Download(
        "unable to download video data: this stream uses SAMPLE-AES (or another unsupported) encryption, which Telluride cannot decrypt"
            .into(),
    )
}

/// The ordered fragment list of a media playlist: init sections where they
/// change, then segments.
///
/// Pure (no network): the playlist is already parsed. Each job carries its own
/// key and IV, so key rotation needs no special handling downstream.
///
/// # Errors
/// [`Error::Download`] for live, DRM, unsupported encryption or empty playlists.
pub fn jobs_of(playlist: &MediaPlaylist) -> Result<Vec<FragmentJob>> {
    if playlist.has_drm {
        return Err(drm());
    }
    if playlist.unsupported_encryption {
        return Err(sample_aes());
    }
    if playlist.live {
        return Err(Error::Download(
            "Live HLS streams are not supported by Telluride's native downloader".into(),
        ));
    }
    if playlist.segments.is_empty() {
        return Err(Error::Download(
            "Unable to download m3u8 information: the playlist has no segments".into(),
        ));
    }
    let mut jobs = Vec::with_capacity(playlist.segments.len() + 1);
    if let Some(init) = &playlist.init {
        jobs.push(job_for(playlist, init, true)?);
    }
    for seg in &playlist.segments {
        if let Some(o) = &seg.init_override {
            jobs.push(job_for(playlist, o, true)?);
        }
        jobs.push(job_for(playlist, seg, false)?);
    }
    Ok(jobs)
}

/// Fetches the playlist at `url` (master or media) and plans its download.
///
/// # Errors
/// [`Error::Download`] when the playlist cannot be fetched or used.
pub fn plan(
    fetcher: &dyn Fetcher,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Result<Vec<FragmentJob>> {
    jobs_of(&media_playlist(fetcher, url, headers)?)
}
