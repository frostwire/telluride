//! DASH segment downloading (`http_dash_segments`): re-reads the manifest the
//! format came from, finds the representation by `format_id` and fetches its
//! initialization and media fragments. Mirrors `yt_dlp/downloader/dash.py`.
//!
//! The extractor's [`Format`] for a fragmented DASH stream carries the
//! *manifest* URL (see [`crate::formats::mpd::MpdFormat`]), not media bytes:
//! `format_id` is the key that finds the representation again.
//!
//! ```text
//!   Format{url: manifest, format_id} ─fetch─▶ parse_mpd ─▶ pick by format_id
//!                                                             │
//!                         Vec<FragmentJob> (init first) ◀─────┘
//! ```
//!
//! Static (VOD) manifests only: live (`type="dynamic"`) and DRM protected
//! streams are refused with a message FrostWire can show.

use super::fragments::FragmentJob;
use super::hls::fetch_text;
use crate::error::{Error, Result};
use crate::formats::mpd::{parse_mpd, MpdFormat, MpdOptions};
use crate::http::Fetcher;
use crate::model::Format;
use crate::url::Url;
use std::collections::BTreeMap;

/// `dash-video_1` and `video_1` name the same representation: the prefix is
/// whatever `mpd_id` the extractor passed.
fn same_representation(wanted: &str, candidate: &str) -> bool {
    let tail = |s: &str| {
        s.split_once('-')
            .map_or(s.to_string(), |(_, t)| t.to_string())
    };
    wanted == candidate || tail(wanted) == tail(candidate)
}

/// The representation to download: an exact `format_id` match, else the one
/// whose id matches after dropping the `mpd_id` prefix.
fn pick<'a>(formats: &'a [MpdFormat], wanted: &Format) -> Option<&'a MpdFormat> {
    formats
        .iter()
        .find(|f| f.format.format_id == wanted.format_id)
        .or_else(|| {
            formats
                .iter()
                .find(|f| same_representation(&wanted.format_id, &f.format.format_id))
        })
}

/// Fetches the manifest at `fmt.url` and plans the fragments of `fmt`.
///
/// The jobs come back in download order: the initialization segment first
/// (flagged `is_init`, so its loss is fatal), then the media segments. They
/// are never encrypted (`decrypt` is `None`): CENC DRM is refused instead.
///
/// # Errors
/// [`Error::Download`] when the manifest cannot be fetched, is live or DRM
/// protected, or does not contain the format.
pub fn plan(
    fetcher: &dyn Fetcher,
    fmt: &Format,
    headers: &BTreeMap<String, String>,
) -> Result<Vec<FragmentJob>> {
    let (final_url, text) = fetch_text(fetcher, &fmt.url, headers, "MPD")?;
    let base = Url::parse(&final_url)?;
    let mpd = parse_mpd(&text, &base, &MpdOptions::default())
        .map_err(|e| Error::Download(format!("Unable to download MPD information: {e}")))?;
    if mpd.is_dynamic {
        return Err(Error::Download(
            "Live DASH streams are not supported by Telluride's native downloader".into(),
        ));
    }
    let chosen = pick(&mpd.formats, fmt).ok_or_else(|| {
        Error::Download(format!(
            "The manifest has no representation {}",
            fmt.format_id
        ))
    })?;
    if chosen.extra.has_drm {
        return Err(Error::Download("This video is DRM protected".into()));
    }
    if chosen.fragments.is_empty() {
        return Err(Error::Download(format!(
            "Representation {} has no fragments to download",
            fmt.format_id
        )));
    }
    Ok(chosen
        .fragments
        .iter()
        .map(|f| FragmentJob {
            url: f.url.clone(),
            byte_range: f.byte_range,
            decrypt: None,
            is_init: f.is_init,
        })
        .collect())
}
