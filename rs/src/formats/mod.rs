//! Manifest and format layer: codec strings, HLS (m3u8) and DASH (MPD)
//! manifests, and yt-dlp's default format ordering.
//!
//! Everything here is a pure function of text (no network): callers fetch
//! the manifest through [`crate::http::Fetcher`] and hand the body in. The
//! parsers port yt-dlp's `_parse_m3u8_formats`, `_parse_mpd_formats`,
//! `parse_codecs` and `FormatSorter` so that format ids, bitrates and the
//! "best" pick agree with the Python Telluride.
//!
//! [`crate::model::Format`] carries only what FrostWire reads. yt-dlp keeps a
//! few more per-format hints that matter for sorting and downloading (audio
//! sample rate, language, DRM, ...); those travel in [`FormatExtra`] next to
//! the `Format` inside a [`ManifestFormat`].

pub mod codecs;
