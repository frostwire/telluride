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
//! 3. The URLs in `xplayerSettings` are obfuscated ([`decipher_format_url`]):
//!    base64 in the site's own alphabet of a ciphertext and a 4-byte seed
//!    tail; the seed picks one of six algorithms of a seeded byte generator
//!    whose stream is XORed onto the URL. The alphabet, key and algorithm
//!    order come from the site's player script and may change. The code was
//!    cross-checked against yt-dlp with `tools/gen_xhamster_fixture.py`.
//! 4. HLS playlists are fetched in parallel and expanded into renditions;
//!    formats are sorted by `res`, `proto:m3u8`, `tbr` and every direct format
//!    records the page URL as `Referer`.
//!
//! The plain MP4 links used to answer 403 "Wrong key" to non-browser clients
//! (until the 2026-12 cipher change yt-dlp tested them with `_check_formats`):
//! they are listed as the page gives them and the core's central probe
//! (`probe::check_info`) drops any that are dead.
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
//! `window.initials` first; the cipher lives in `ByteGenerator` and the `TABLE`, `CIPHER_KEY`, `ORDER` constants),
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

/// The site's base64 alphabet, the key and the algorithm order, from the JSON
/// config inside its player script (yt-dlp's `_TABLE`, `_KEY`, `_ORDER`). The
/// site may change them at any time: a new value here is the usual fix.
const TABLE: &[u8; 64] = b"mK5kEwoGMevnTQcqLdYz-jt394J6xy_10hSIPAROBW8lCUrZiHVDp2gNufsbX7aF";
const CIPHER_KEY: u32 = 1_237_489_019;
const ORDER: [u8; 6] = [4, 5, 1, 0, 2, 3];

/// The seeded byte stream the site XORs onto a URL: six small PRNG algorithms
/// (yt-dlp's `_ByteGenerator`). All arithmetic is on 32-bit words, as in the
/// site's JavaScript (`Math.imul`, `>>>`).
struct ByteGenerator {
    algo: u8,
    state: u32,
}

impl ByteGenerator {
    fn new(algo: u8, seed: u32) -> Option<Self> {
        (algo <= 5).then_some(Self { algo, state: seed })
    }

    fn next_byte(&mut self) -> u8 {
        let s = self.state;
        let out = match self.algo {
            0 => {
                let s = s.wrapping_add(0x8164_d35d);
                self.state = s;
                let e = (s ^ (s >> 15)).wrapping_mul(0x37c8_2373);
                let e = (e ^ (e >> 13)).wrapping_mul(0x0a49_55d1);
                e ^ (e >> 16)
            }
            1 => {
                let s = s.wrapping_mul(0xc256_9a5d).wrapping_add(0x0299_b133);
                self.state = s;
                (s ^ (s >> 17)) >> (((s >> 28) + 8) % 32)
            }
            2 => {
                let s = s.wrapping_add(0x697d_0bb7);
                self.state = s;
                let e = s ^ (s << 7);
                (e ^ (e >> 11)).wrapping_mul(0xfb43_a483) >> 19
            }
            3 => {
                let s = s.wrapping_add(0xe593_9839);
                self.state = s;
                let e = (s.rotate_left(11) ^ s).wrapping_add(0x2965_c351);
                (e ^ (e >> 12)).wrapping_mul(0x0228_ce65) >> 21
            }
            4 => {
                let s = s.wrapping_mul(0xaada_d1e9).wrapping_add(0xec5e_86a1);
                self.state = s;
                (s ^ (s >> 13)).rotate_left((32 - (s >> 27)) % 32)
            }
            _ => {
                let s = s.wrapping_add(0xa645_b893);
                self.state = s;
                let e = s.wrapping_mul(0x6a07_7c9d);
                let e = (e ^ (e >> 16)).wrapping_mul(0xd6ea_4269);
                // yt-dlp adds without masking; the carry out of bit 31 never reaches the low byte.
                (e ^ (e >> 12)).wrapping_add(s >> 7) >> 8
            }
        };
        (out & 0xff) as u8
    }
}

/// The site's base64: groups of four symbols of [`TABLE`] give three bytes, a
/// shorter last group of `k` symbols gives `k - 1`. `None` for a symbol
/// outside the alphabet.
fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(value.len() * 3 / 4);
    for group in value.as_bytes().chunks(4) {
        let mut n: u32 = 0;
        for i in 0..4 {
            let digit = match group.get(i) {
                Some(c) => TABLE.iter().position(|t| t == c)? as u32,
                None => 0, // padded with the alphabet's first symbol
            };
            n = n << 6 | digit;
        }
        out.extend_from_slice(&n.to_be_bytes()[1..group.len()]);
    }
    Some(out)
}

/// yt-dlp's `_decipher_format_url`: the value is the site's base64 of the
/// ciphertext followed by a 4-byte little-endian tail. The tail XOR the key is
/// the seed, which also picks the algorithm; the stream is XORed onto the rest
/// and the last plaintext byte (a check byte) is dropped. Returns the URL, or
/// `None` when the value is not in that form or does not decipher to a URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::xhamster::decipher_format_url;
///
/// // Encrypted with yt-dlp's code by tools/gen_xhamster_fixture.py (algorithm 0).
/// assert_eq!(
///     decipher_format_url("2zIKs4w-xjB_EQgVP_n8bZ0-3VihouvgwqE5mmmm").as_deref(),
///     Some("https://cdn.example/v.mp4")
/// );
/// assert_eq!(decipher_format_url("not a ciphertext"), None);
/// ```
pub fn decipher_format_url(value: &str) -> Option<String> {
    let data = decode_base64(value)?;
    if data.len() <= 4 {
        return None;
    }
    let (body, tail) = data.split_at(data.len() - 4);
    let seed = u32::from_le_bytes(tail.try_into().ok()?) ^ CIPHER_KEY;
    let algo = ORDER[((seed.wrapping_mul(0xe898_0ba3) >> 16) % 6) as usize];
    let mut gen = ByteGenerator::new(algo, seed.wrapping_add(CIPHER_KEY))?;
    let mut plain: Vec<u8> = body.iter().map(|b| b ^ gen.next_byte()).collect();
    plain.pop();
    url_or_none(std::str::from_utf8(&plain).ok()?)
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
    // Dead links (the plain MP4s once answered "Wrong key") are the core probe's job.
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
