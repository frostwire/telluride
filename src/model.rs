//! The data model, serialized to exactly the JSON that FrostWire's
//! `TellurideJSONResult` / `TellurideJSONPlaylist` classes read (see
//! `tests/test_output_contract.rs`, which pins every key).
//!
//! These types are what an [`Extractor`](crate::extractor::Extractor) produces and what the
//! rest of the pipeline (probe, sorting, download) consumes:
//!
//! | Type | Meaning | JSON |
//! |------|---------|------|
//! | [`Info`] | one video or audio page and all its [`Format`]s | the `-m` output |
//! | [`Format`] | one downloadable stream | an element of `formats` |
//! | [`Playlist`] / [`Entry`] | a flat listing of pages | the `-p` output |
//! | [`Extracted`] | an extractor's answer: either of the above | (not serialized) |
//!
//! The JSON keys are yt-dlp's (`format_id`, `acodec`, `webpage_url`, ...) so FrostWire's parser
//! keeps working across the Python-to-Rust switch. Optional fields are omitted when `None`,
//! exactly as yt-dlp omits them.
//!
//! # Examples
//!
//! Building a video by hand and serializing it:
//!
//! ```
//! use telluride::model::{Format, Info};
//!
//! let mut hd = Format::new("hd", "https://cdn.example.com/v.mp4", "mp4");
//! hd.height = Some(1080);
//! let info = Info {
//!     id: "abc".into(),
//!     title: "A clip".into(),
//!     extractor_key: "Generic".into(),
//!     formats: vec![hd],
//!     ..Info::default()
//! };
//! let json = serde_json::to_value(&info).unwrap();
//! assert_eq!(json["title"], "A clip");
//! assert_eq!(json["formats"][0]["height"], 1080);
//! // `unknown` codecs print as JSON null, like yt-dlp.
//! assert!(json["formats"][0]["vcodec"].is_null());
//! // Unset optionals are left out entirely.
//! assert!(json.get("duration").is_none());
//! ```

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a codec field holds when the stream has none (an audio-only stream's `vcodec`), as in
/// yt-dlp. [`Format::has_video`] and [`Format::has_audio`] test against it.
pub const NO_CODEC: &str = "none";

/// What a codec field holds when the extractor does not know it. yt-dlp leaves
/// the key `null` then, and FrostWire's `noCodec()` treats `null` like `"none"`,
/// so the JSON must say `null` to produce the same result list. On the way in, `null` (or a
/// missing key) becomes this value again, so a [`Format`] survives a JSON round trip.
pub const UNKNOWN_CODEC: &str = "unknown";

/// Serializes a codec: `unknown` (or empty) as JSON `null`, anything else as a string.
fn ser_codec<S: serde::Serializer>(codec: &str, s: S) -> std::result::Result<S::Ok, S::Error> {
    if codec == UNKNOWN_CODEC || codec.is_empty() {
        s.serialize_none()
    } else {
        s.serialize_str(codec)
    }
}

/// Inverse of [`ser_codec`]: `null` becomes [`UNKNOWN_CODEC`].
fn de_codec<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let v: Option<String> = Option::deserialize(d)?;
    Ok(v.unwrap_or_else(|| UNKNOWN_CODEC.to_string()))
}

/// One downloadable stream: a single file, or an HLS/DASH manifest URL that
/// the downloader expands.
///
/// An [`Info`] lists its formats **worst to best**, so the last one is the
/// default choice (see [`formats::sort`](crate::formats::sort)). Only `format_id`, `url` and
/// `ext` are always meaningful; every measurement is optional because most sites
/// give only some of them. Build one with [`Format::new`] and set what is known.
///
/// # Examples
///
/// ```
/// use telluride::model::Format;
///
/// let mut f = Format::new("hls-720p", "https://cdn.example.com/720.m3u8", "mp4");
/// f.height = Some(720);
/// f.protocol = Some("m3u8_native".into());
/// assert!(f.has_video() && f.has_audio()); // codecs unknown: assumed present
///
/// let mut audio = Format::new("m4a", "https://cdn.example.com/a.m4a", "m4a");
/// audio.vcodec = "none".into();
/// assert!(!audio.has_video());
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Format {
    /// Extractor-specific identifier (`18`, `hls-720p`, ...), unique within one [`Info`]
    /// ([`scrape::dedupe_format_ids`](crate::scrape::dedupe_format_ids) guarantees it).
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
    /// A format with the three fields that identify it; every other field is empty and both
    /// codecs are `"unknown"` (so it counts as carrying audio **and** video unless told
    /// otherwise, which is what you want for a progressive MP4 of unknown codecs).
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::model::Format;
    ///
    /// let f = Format::new("18", "https://cdn.example.com/v.mp4", "mp4");
    /// assert_eq!(f.format_id, "18");
    /// assert_eq!(f.acodec, "unknown");
    /// assert!(f.height.is_none());
    /// ```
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

    /// True unless `vcodec` is exactly `"none"`: an *unknown* codec counts as a video track,
    /// because most unlabeled streams are muxed video.
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::model::{Format, NO_CODEC};
    ///
    /// let mut f = Format::new("a", "https://e.com/a.m4a", "m4a");
    /// assert!(f.has_video());
    /// f.vcodec = NO_CODEC.into();
    /// assert!(!f.has_video());
    /// ```
    pub fn has_video(&self) -> bool {
        self.vcodec != NO_CODEC
    }

    /// True unless `acodec` is exactly `"none"` (the mirror of [`Format::has_video`]).
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::model::{Format, NO_CODEC};
    ///
    /// let mut f = Format::new("v", "https://e.com/v.mp4", "mp4");
    /// f.acodec = NO_CODEC.into();
    /// assert!(!f.has_audio());
    /// ```
    pub fn has_audio(&self) -> bool {
        self.acodec != NO_CODEC
    }
}

/// A playlist link an extractor found next to plain file links and left unexpanded: fetching it
/// costs a round trip, and it is only needed when a plain file turns out dead (see
/// [`crate::app::extract_video`]). Lives in [`Info::deferred_playlists`] and is never serialized.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeferredPlaylist {
    /// The master playlist.
    pub url: String,
    /// The headers its CDN insists on (`Referer`, ...), sent for it and recorded in its formats.
    pub headers: Vec<(String, String)>,
}

/// Metadata of one video or audio page: what `telluride -m URL` prints.
///
/// The JSON keys are the ones FrostWire's `TellurideJSONResult` reads; see
/// `tests/test_output_contract.rs`. Extractors fill what the site gives and leave the rest
/// `None`; [`scrape::new_info`](crate::scrape::new_info) and
/// [`scrape::finish`](crate::scrape::finish) are the usual start and end of that.
///
/// # Examples
///
/// ```
/// use telluride::model::{Format, Info};
///
/// let info = Info {
///     title: "Song".into(),
///     duration: Some(215),
///     formats: vec![Format::new("m4a", "https://cdn.example.com/s.m4a", "m4a")],
///     ..Info::default()
/// };
/// let text = serde_json::to_string(&info).unwrap();
/// let back: Info = serde_json::from_str(&text).unwrap();
/// assert_eq!(back.duration, Some(215));
/// assert_eq!(back.formats.len(), 1);
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Info {
    /// Playlists to expand only if a plain file is found dead. Never serialized.
    #[serde(skip)]
    pub deferred_playlists: Vec<DeferredPlaylist>,
    /// Site-specific id (YouTube's 11 characters, ...).
    pub id: String,
    /// Title.
    pub title: String,
    /// Default container extension of the best format (never `m3u8`/`mpd`).
    pub ext: String,
    /// Extractor name as shown to the user (`youtube`, `generic`, ...).
    pub extractor: String,
    /// Same, as yt-dlp's `extractor_key` (`Youtube`, `Generic`, ...), which the core checks
    /// to exempt YouTube from [`probe`](crate::probe).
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
    /// Description text (plain text; HTML is stripped by the extractor).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Uploader or channel name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    /// View count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view_count: Option<u64>,
    /// All streams, worst to best: the **last** one is the default choice.
    pub formats: Vec<Format>,
    /// Default headers for requests to the media servers (`Referer`, cookies, ...). The core
    /// copies them into every format's own `http_headers` before printing
    /// ([`app::with_format_headers`](crate::app::with_format_headers)).
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub http_headers: BTreeMap<String, String>,
}

/// One row of a playlist or channel listing (flat: nothing is resolved).
///
/// Cheap to build (usually a single API call lists fifty of them); the user resolves one by
/// handing its `url` back to Telluride.
///
/// # Examples
///
/// ```
/// use telluride::model::Entry;
///
/// let e = Entry { id: "x1".into(), url: "https://site.example/v/x1".into(), ..Entry::default() };
/// assert!(serde_json::to_string(&e).unwrap().contains("\"url\""));
/// ```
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

/// A playlist or channel page: what `telluride -p URL` prints.
///
/// # Examples
///
/// ```
/// use telluride::model::Playlist;
///
/// let p = Playlist { kind: "playlist".into(), title: "Mix".into(), ..Playlist::default() };
/// let json = serde_json::to_value(&p).unwrap();
/// assert_eq!(json["type"], "playlist"); // `kind` is serialized as `type`
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Playlist {
    /// Always `"playlist"` on success; serialized as `type`. (The error shape of
    /// [`api::query_playlist_json`](crate::api::query_playlist_json) uses `"error"`.)
    #[serde(rename = "type")]
    pub kind: String,
    /// Title.
    pub title: String,
    /// Extractor key.
    pub extractor: String,
    /// Entries, at most [`MAX_PLAYLIST_ENTRIES`].
    pub entries: Vec<Entry>,
}

/// How many entries `-p` returns, as in `telluride.py` (`playlist_items 1-50`): FrostWire's
/// playlist view is built for fifty, and a channel can hold thousands.
pub const MAX_PLAYLIST_ENTRIES: usize = 50;

/// What an [`Extractor`](crate::extractor::Extractor) produces for a URL: one video or a
/// listing. Whether the caller wanted one or the other is decided afterwards
/// ([`app::extract_video`](crate::app::extract_video) takes a playlist's first entry;
/// [`app::extract_playlist`](crate::app::extract_playlist) wraps a lone video).
#[derive(Debug, Clone, PartialEq)]
pub enum Extracted {
    /// A single video or audio page. Boxed because [`Info`] is large and the other
    /// variant is small.
    Video(Box<Info>),
    /// A playlist or channel listing.
    Playlist(Playlist),
}
