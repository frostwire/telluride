//! The data model, serialized to exactly the JSON that FrostWire's
//! `TellurideJSONResult` / `TellurideJSONPlaylist` classes read (see
//! `rs/tests/test_output_contract.rs`, which pins every key).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a codec field holds when the stream has none, as in yt-dlp.
pub const NO_CODEC: &str = "none";

/// What a codec field holds when the extractor does not know it. yt-dlp leaves
/// the key `null` then, and FrostWire's `noCodec()` treats `null` like `"none"`,
/// so the JSON must say `null` to produce the same result list.
pub const UNKNOWN_CODEC: &str = "unknown";

fn ser_codec<S: serde::Serializer>(codec: &str, s: S) -> std::result::Result<S::Ok, S::Error> {
    if codec == UNKNOWN_CODEC || codec.is_empty() {
        s.serialize_none()
    } else {
        s.serialize_str(codec)
    }
}

fn de_codec<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let v: Option<String> = Option::deserialize(d)?;
    Ok(v.unwrap_or_else(|| UNKNOWN_CODEC.to_string()))
}

/// One downloadable stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Format {
    /// Extractor-specific identifier (`18`, `hls-720p`, ...).
    pub format_id: String,
    /// Direct media URL (or manifest URL for HLS/DASH formats).
    pub url: String,
    /// Container extension: `mp4`, `webm`, `m4a`, ...
    pub ext: String,
    /// Audio codec, `"none"`, or `"unknown"` (printed as JSON `null`, like yt-dlp).
    #[serde(serialize_with = "ser_codec", deserialize_with = "de_codec")]
    pub acodec: String,
    /// Video codec, `"none"`, or `"unknown"` (printed as JSON `null`, like yt-dlp).
    #[serde(serialize_with = "ser_codec", deserialize_with = "de_codec")]
    pub vcodec: String,
    /// Exact size in bytes when the server told us.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesize: Option<u64>,
    /// Estimated size in bytes (from bitrate × duration).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesize_approx: Option<u64>,
    /// Frame height in pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Frame width in pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Frames per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    /// Total bitrate in kbit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tbr: Option<f64>,
    /// Audio bitrate in kbit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abr: Option<f64>,
    /// Video bitrate in kbit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vbr: Option<f64>,
    /// `https`, `m3u8_native`, `http_dash_segments`, ...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// Free text such as `720p` or `medium`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_note: Option<String>,
    /// Headers the media server expects (User-Agent, Referer, ...).
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub http_headers: BTreeMap<String, String>,
    /// Download in ranged requests of this many bytes (yt-dlp's
    /// `http_chunk_size`), for hosts that throttle one long request.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub http_chunk_size: Option<u64>,
}

impl Format {
    /// A format that carries both audio and video unless told otherwise.
    pub fn new(
        format_id: impl Into<String>,
        url: impl Into<String>,
        ext: impl Into<String>,
    ) -> Self {
        Format {
            format_id: format_id.into(),
            url: url.into(),
            ext: ext.into(),
            acodec: "unknown".into(),
            vcodec: "unknown".into(),
            ..Format::default()
        }
    }

    /// True when the stream has a video track.
    pub fn has_video(&self) -> bool {
        self.vcodec != NO_CODEC
    }

    /// True when the stream has an audio track.
    pub fn has_audio(&self) -> bool {
        self.acodec != NO_CODEC
    }
}

/// A playlist link an extractor found next to plain file links and left unexpanded: fetching it
/// costs a round trip, and it is only needed when a plain file turns out dead (see
/// [`crate::app::extract_video`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeferredPlaylist {
    /// The master playlist.
    pub url: String,
    /// The headers its CDN insists on (`Referer`, ...), sent for it and recorded in its formats.
    pub headers: Vec<(String, String)>,
}

/// Metadata of one video or audio page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Info {
    /// Playlists to expand only if a plain file is found dead. Never serialized.
    #[serde(skip)]
    pub deferred_playlists: Vec<DeferredPlaylist>,
    /// Site-specific id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Default container extension.
    pub ext: String,
    /// Extractor name as shown to the user (`Youtube`).
    pub extractor: String,
    /// Same, as yt-dlp's `extractor_key`.
    pub extractor_key: String,
    /// Canonical page URL.
    pub webpage_url: String,
    /// `YYYYMMDD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_date: Option<String>,
    /// Best thumbnail URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Length in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    /// Description text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Uploader or channel name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    /// View count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view_count: Option<u64>,
    /// All streams, worst to best.
    pub formats: Vec<Format>,
    /// Default headers for requests to the media servers.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub http_headers: BTreeMap<String, String>,
}

/// One row of a playlist or channel listing (flat: nothing is resolved).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Entry {
    /// Site-specific id.
    pub id: String,
    /// Title.
    pub title: String,
    /// URL to hand back to Telluride to resolve this entry.
    pub url: String,
    /// Canonical page URL.
    pub webpage_url: String,
    /// Thumbnail URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Length in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    /// `YYYYMMDD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_date: Option<String>,
    /// View count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view_count: Option<u64>,
    /// At most 200 characters of the description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A playlist or channel page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Playlist {
    /// Always `"playlist"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Title.
    pub title: String,
    /// Extractor key.
    pub extractor: String,
    /// Entries, at most [`MAX_PLAYLIST_ENTRIES`].
    pub entries: Vec<Entry>,
}

/// How many entries `-p` returns, as in telluride.py (`playlist_items 1-50`).
pub const MAX_PLAYLIST_ENTRIES: usize = 50;

/// What an extractor produces for a URL.
#[derive(Debug, Clone, PartialEq)]
pub enum Extracted {
    /// A single video or audio page.
    Video(Box<Info>),
    /// A playlist or channel.
    Playlist(Playlist),
}
