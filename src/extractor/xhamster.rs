//! The adult video website videos (`xhamster.com` and its mirrors) and `xembed.php` embeds.
//!
//! Ported from yt-dlp's `xhamster.py` (`XHamsterIE`, `XHamsterEmbedIE`; see
//! `docs/PORTED.tsv`). Not ported: the pre-`initials` page layout (no mirror
//! serves it any more), user/creator listings and `age_limit`.
//!
//! # URLs handled
//!
//! On `xhamster.com`, `.one`, `.desi`, `xhamsterNN.com/.desi`, `xhms.pro`,
//! `xhday.com`, `xhvid.com` (any subdomain, `www.` and `m.` included):
//!
//! - `/videos/SLUG-ID` and `/movies/ID/SLUG.html`: a video;
//! - `/xembed.php?video=NUMERIC_ID`: an embed page, which names the real
//!   video URL and is handed to the registry.
//!
//! # How extraction works
//!
//! 1. The desktop page is fetched (`m.` hosts serve a worse page, so the
//!    prefix is dropped). A `videoClosed` notice becomes the error.
//! 2. The page's `window.initials` JSON carries `videoModel` (title,
//!    description, author, `created`, duration, views, thumbnail) and the
//!    sources: `videoModel.sources` (plain MP4/HLS by kind and quality; the
//!    `download` group is skipped, as yt-dlp does, since its link takes a
//!    while to generate) and `xplayerSettings.sources` (`hls` and `standard`).
//! 3. The URLs in `xplayerSettings` are obfuscated: the value is either a hex
//!    ciphertext or a URL whose first path segment is one
//!    ([`decipher_format_url`]). Byte 0 selects one of seven algorithms of a
//!    seeded byte generator, bytes 1 to 4 are the little-endian seed, and the
//!    rest is XORed with the generated stream. The algorithms were
//!    cross-checked against yt-dlp with `tools/gen_xhamster_fixture.py`.
//! 4. HLS playlists are fetched in parallel and expanded into renditions;
//!    formats are sorted by `res`, `proto:m3u8`, `tbr` and every direct format
//!    records the page URL as `Referer`.
//!
//! The plain MP4 links answer 403 "Wrong key" to non-browser clients (yt-dlp
//! skips them with `_check_formats`): they are listed and the core's central
//! probe (`probe::check_info`) drops the dead ones.
//!
//! # What you get
//!
//! Title, description, `upload_date`, `uploader`, thumbnail, `duration`,
//! `view_count` and the formats above.
//!
//! # Failures
//!
//! The site's own closed-video text, `Unable to extract initials` and
//! `Unable to extract videoModel` (page layout changed: look at
//! `window.initials` first; the cipher algorithms live in `ByteGenerator`),
//! `Unable to extract title`, `Unable to extract the xhamster url` for an
//! embed that names no video, and `No video formats found`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Format};
use crate::scrape::{
    date_from_timestamp, delegate, determine_ext, finish_ordered, get_text, hls_formats, json_get,
    new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;

/// The adult video website extractor. See the [module documentation](self).
pub struct XHamster;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: XHamster = XHamster;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "XHamster";
/// A ciphertext: twelve or more hex digits.
const HEX: &str = r"[0-9a-fA-F]{12,}";

/// What an adult video website URL names.
enum Target {
    Video(String),
    Embed(String),
}

/// Whether `host` is the adult video website or one of its known mirrors.
fn host_ok(host: &str) -> bool {
    crate::re!(
        r"^(?:[^/?#]+\.)?(?:xhamster\.(?:com|one|desi)|xhms\.pro|xhamster\d+\.(?:com|desi)|xhday\.com|xhvid\.com)$"
    )
    .is_match(host)
}

/// Classifies `url` as a video page or an `xembed.php` embed; `None` for other URLs.
fn target(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") || !host_ok(&url.host) {
        return None;
    }
    if url.path == "/xembed.php" {
        let id = url.query_param("video").filter(|v| {
            !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())
        })?;
        return Some(Target::Embed(id));
    }
    let c = crate::re!(r"^/(?:movies/([\dA-Za-z]+)/[^/]*\.html|videos/[^/]*-([\dA-Za-z]+))")
        .captures(&url.path)?;
    c.get(1)
        .or_else(|| c.get(2))
        .map(|m| Target::Video(m.as_str().to_string()))
}

/// The seeded byte stream the site XORs onto the hex-encoded part of a URL.
/// Seven small PRNG algorithms, selected by the first byte of the ciphertext;
/// arithmetic wraps at 32 bits exactly as the site's JavaScript does.
struct ByteGenerator {
    algo: u8,
    state: i32,
}

impl ByteGenerator {
    fn new(algo: u8, seed: i32) -> Option<Self> {
        (1..=7).contains(&algo).then_some(Self { algo, state: seed })
    }

    fn next_byte(&mut self) -> u8 {
        let s = self.state;
        // `>>` in yt-dlp's code is applied to `s & 0xFFFFFFFF`, a logical shift.
        let lsr = |v: i32, n: u32| ((v as u32) >> n) as i32;
        let out = match self.algo {
            1 => {
                let s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                self.state = s;
                s
            }
            2 => {
                let mut s = s;
                s ^= s.wrapping_shl(13);
                s ^= lsr(s, 17);
                s ^= s.wrapping_shl(5);
                self.state = s;
                s
            }
            3 => {
                let mut s = s.wrapping_add(0x9e37_79b9_u32 as i32);
                self.state = s;
                s ^= lsr(s, 16);
                s = s.wrapping_mul(0x85eb_ca77_u32 as i32);
                s ^= lsr(s, 13);
                s = s.wrapping_mul(0xc2b2_ae3d_u32 as i32);
                s ^ lsr(s, 16)
            }
            4 => {
                let mut s = s.wrapping_add(0x6d2b_79f5);
                self.state = s;
                s = s.rotate_left(7);
                s = s.wrapping_add(0x9e37_79b9_u32 as i32);
                s ^= lsr(s, 11);
                s.wrapping_mul(0x27d4_eb2d)
            }
            5 => {
                let mut s = s;
                s ^= s.wrapping_shl(7);
                s ^= lsr(s, 9);
                s ^= s.wrapping_shl(8);
                s = s.wrapping_add(0xa5a5_a5a5_u32 as i32);
                self.state = s;
                s
            }
            6 => {
                let s = s
                    .wrapping_mul(0x2c92_77b5)
                    .wrapping_add(0xac56_4b05_u32 as i32);
                self.state = s;
                let s2 = s ^ lsr(s, 18);
                let shift = ((s as u32) >> 27) & 31;
                lsr(s2, shift)
            }
            _ => {
                let s = s.wrapping_add(0x9e37_79b9_u32 as i32);
                self.state = s;
                let mut e = s ^ s.wrapping_shl(5);
                e = e.wrapping_mul(0x7feb_352d);
                e ^= lsr(e, 15);
                e.wrapping_mul(0x846c_a68b_u32 as i32)
            }
        };
        (out as u32 & 0xff) as u8
    }
}

/// Hex string to bytes; `None` for odd length or a non-hex digit.
fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// yt-dlp's `_decipher_hex_string`: byte 0 picks the algorithm, bytes 1..5 are
/// the little-endian seed, the rest is XORed with the stream (latin-1 text).
fn decipher_hex(hex: &str) -> Option<String> {
    let data = from_hex(hex)?;
    let (algo, rest) = data.split_first()?;
    let seed = i32::from_le_bytes(rest.get(..4)?.try_into().ok()?);
    let mut gen = ByteGenerator::new(*algo, seed)?;
    Some(rest[4..].iter().map(|b| char::from(b ^ gen.next_byte())).collect())
}

/// yt-dlp's `_decipher_format_url`: the value is either the hex ciphertext
/// itself or a URL whose first path segment is the ciphertext. Returns the
/// plain text (or the URL with the deciphered path), or `None` when the value
/// is neither shape, the algorithm byte is unknown or the data is too short.
///
/// # Examples
///
/// ```
/// use telluride::extractor::xhamster::decipher_format_url;
///
/// // Algorithm 1, seed 0, plaintext "hello".
/// assert_eq!(decipher_format_url("0100000000375785586c").as_deref(), Some("hello"));
/// assert_eq!(
///     decipher_format_url("https://cdn.example/0100000000375785586c/seg,1.mp4").as_deref(),
///     Some("https://cdn.example/hello/seg,1.mp4")
/// );
/// assert_eq!(decipher_format_url("not a ciphertext"), None);
/// ```
pub fn decipher_format_url(value: &str) -> Option<String> {
    let full_hex = crate::re!(&format!("^{HEX}$"));
    if full_hex.is_match(value) {
        return decipher_hex(value);
    }
    let value = url_or_none(value)?;
    let mut url = Url::parse(&value).ok()?;
    let c = crate::re!(&format!(r"^/({HEX})([/,].+)$")).captures(&url.path)?;
    let deciphered = decipher_hex(&c[1])?;
    url.path = format!("/{deciphered}{}", &c[2]);
    Some(url.to_string())
}

/// Leading number of a quality label such as `720p`.
fn height_of(quality: &str) -> Option<u32> {
    crate::re!(r"^(\d+)[pP]")
        .captures(quality)
        .and_then(|c| c[1].parse().ok())
}

/// Records the page as `Referer`, which the CDN checks.
fn referer(fmt: &mut Format, referer: &str) {
    fmt.http_headers
        .insert("Referer".to_string(), referer.to_string());
}

/// Adds a codec guess from the URL, like yt-dlp's `_fixup_formats`.
fn fixup_codec(fmt: &mut Format) {
    if fmt.vcodec != "unknown" {
        return;
    }
    for codec in ["av1", "h264"] {
        if fmt.url.contains(&format!(".{codec}.")) {
            fmt.vcodec = codec.to_string();
            return;
        }
    }
}

/// Every source of `window.initials`: plain MP4/HLS, deciphered `xplayerSettings` URLs,
/// expanded HLS playlists (fetched in parallel), deduplicated by URL.
fn formats_of(ctx: &Context<'_>, initials: &serde_json::Value, page_url: &str) -> Vec<Format> {
    let mut formats: Vec<Format> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut fresh = |u: &str| -> bool {
        if seen.iter().any(|s| s == u) {
            false
        } else {
            seen.push(u.to_string());
            true
        }
    };
    let video = json_get(initials, &["videoModel"]);
    let sources = video.and_then(|v| v.get("sources")).and_then(|s| s.as_object());
    let sizes: std::collections::BTreeMap<String, f64> = sources
        .and_then(|s| s.get("download"))
        .and_then(|d| d.as_object())
        .map(|d| {
            d.iter()
                .filter_map(|(q, v)| Some((q.clone(), crate::scrape::f64_at(v, &["size"])?)))
                .collect()
        })
        .unwrap_or_default();
    for (kind, items) in sources.into_iter().flatten() {
        let Some(items) = items.as_object() else { continue };
        if kind == "download" {
            continue; // the link takes a while to be generated: yt-dlp skips it too
        }
        for (quality, item) in items {
            let Some(url) = item.as_str().and_then(url_or_none) else { continue };
            if !fresh(&url) {
                continue;
            }
            let mut f = Format::new(format!("{kind}-{quality}"), &url, determine_ext(&url).unwrap_or_else(|| "mp4".into()));
            f.protocol = Some("https".into());
            f.height = height_of(quality);
            f.filesize = sizes.get(quality).map(|s| *s as u64);
            referer(&mut f, page_url);
            formats.push(f);
        }
    }
    let xplayer = json_get(initials, &["xplayerSettings", "sources"]);
    // Every HLS playlist of the page is fetched at the same time, before the loops below file
    // them in their order, instead of one round trip after another.
    let mut playlist_urls: Vec<String> = Vec::new();
    let mut want = |raw: Option<&str>| {
        if let Some(url) = raw.filter(|s| !s.is_empty()).and_then(decipher_format_url) {
            if determine_ext(&url).as_deref() == Some("m3u8") && !playlist_urls.contains(&url) {
                playlist_urls.push(url);
            }
        }
    };
    if let Some(hls) = xplayer.and_then(|x| x.get("hls")).filter(|h| h.is_object()) {
        for key in ["url", "fallback"] {
            want(hls.get(key).and_then(|v| v.as_str()));
        }
    }
    let standard_sources = xplayer.and_then(|x| x.get("standard")).and_then(|s| s.as_object());
    for list in standard_sources.into_iter().flat_map(|s| s.values()) {
        for item in list.as_array().into_iter().flatten().filter(|i| i.is_object()) {
            for key in ["url", "fallback"] {
                want(item.get(key).and_then(|v| v.as_str()));
            }
        }
    }
    let playlists: std::collections::HashMap<String, Vec<Format>> = playlist_urls
        .iter()
        .cloned()
        .zip(crate::util::par_map(&playlist_urls, |u| {
            hls_formats(ctx.fetcher, u, "hls", false)
        }))
        .collect();
    if let Some(hls) = xplayer.and_then(|x| x.get("hls")).filter(|h| h.is_object()) {
        for key in ["url", "fallback"] {
            let Some(raw) = hls.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(url) = decipher_format_url(raw) else { continue };
            if fresh(&url) {
                formats.extend(playlists.get(&url).cloned().unwrap_or_default());
            }
        }
    }
    let standard = xplayer.and_then(|x| x.get("standard")).and_then(|s| s.as_object());
    for (identifier, list) in standard.into_iter().flatten() {
        for item in list.as_array().into_iter().flatten().filter(|i| i.is_object()) {
            let quality = str_at(item, &["quality"])
                .or_else(|| u64_at(item, &["quality"]).map(|q| q.to_string()))
                .or_else(|| str_at(item, &["label"]))
                .unwrap_or_default();
            let format_id = if quality.is_empty() {
                identifier.clone()
            } else {
                format!("{identifier}-{quality}")
            };
            for key in ["url", "fallback"] {
                let Some(raw) = item.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let Some(url) = decipher_format_url(raw) else { continue };
                if !fresh(&url) {
                    continue;
                }
                let ext = determine_ext(&url).unwrap_or_else(|| "mp4".into());
                if ext == "m3u8" {
                    formats.extend(playlists.get(&url).cloned().unwrap_or_default());
                    continue;
                }
                let mut f = Format::new(&format_id, &url, ext);
                f.protocol = Some("https".into());
                f.height = height_of(&quality);
                f.filesize = sizes.get(&quality).map(|s| *s as u64);
                referer(&mut f, page_url);
                formats.push(f);
            }
        }
    }
    // The plain MP4 links are dead for most clients ("Wrong key"); the core probes them.
    for f in &mut formats {
        fixup_codec(f);
    }
    formats
}

impl XHamster {
    fn extract_video(&self, ctx: &Context<'_>, url: &Url, id: &str) -> Result<Extracted> {
        // m.xhamster.com serves a different, worse page.
        let mut desktop = url.clone();
        if let Some(rest) = desktop.host.strip_prefix("m.") {
            desktop.host = rest.to_string();
        }
        let resp = get_ok(ctx.fetcher, &Request::get(desktop.to_string()))?;
        let page = resp.text();
        if let Some(c) = crate::re!(r#"(?s)<div[^>]+id=["']videoClosed["'][^>]*>(.+?)</div>"#)
            .captures(&page)
        {
            return Err(Error::extractor(KEY, crate::scrape::clean_html(&c[1])));
        }
        let initials = crate::scrape::search_json(&page, crate::re!(r"window\.initials\s*=\s*"))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract initials"))?;
        let video = initials
            .get("videoModel")
            .filter(|v| v.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract videoModel"))?;
        let title = str_at(video, &["title"])
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info(KEY, KEY, id, &title, &desktop.to_string());
        let mut formats = formats_of(ctx, &initials, &resp.final_url);
        let spec = crate::formats::sort::SortSpec::parse(&["res", "proto:m3u8", "tbr"])?;
        crate::formats::sort::sort_by_preference(&mut formats, &spec);
        info.formats = formats;
        info.description = str_at(video, &["description"]);
        info.upload_date = json_get(video, &["created"])
            .and_then(serde_json::Value::as_i64)
            .map(date_from_timestamp);
        info.uploader = str_at(video, &["author", "name"]);
        info.thumbnail = str_at(video, &["thumbURL"]);
        info.duration = u64_at(video, &["duration"]);
        info.view_count = u64_at(video, &["views"]);
        finish_ordered(KEY, info)
    }

    fn extract_embed(&self, ctx: &Context<'_>, url: &Url, id: &str) -> Result<Extracted> {
        let page = get_text(ctx.fetcher, &url.to_string())?;
        let direct = regex::Regex::new(&format!(
            r#"href="(https?://xhamster\.com/(?:movies/{id}/[^"]*\.html|videos/[^/]*-{id})[^"]*)""#
        ))
        .ok()
        .and_then(|re| re.captures(&page).map(|c| c[1].to_string()));
        let target = direct
            .or_else(|| {
                let vars = crate::scrape::search_json(&page, crate::re!(r"vars\s*:\s*"))?;
                ["downloadLink", "homepageLink", "commentsLink", "shareUrl"]
                    .iter()
                    .find_map(|k| str_at(&vars, &[k]))
            })
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the xhamster url"))?;
        delegate(ctx, KEY, &target)
    }
}

impl Extractor for XHamster {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        target(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match target(url) {
            Some(Target::Video(id)) => self.extract_video(ctx, url, &id),
            Some(Target::Embed(id)) => self.extract_embed(ctx, url, &id),
            None => Err(Error::Unsupported(url.to_string())),
        }
    }
}
