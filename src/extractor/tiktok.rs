//! The social media website videos, slideshows' audio, and short links, read from the post page's embedded JSON.
//!
//! Ported from yt-dlp's `tiktok.py` (`TikTokIE`, `TikTokVMIE`); see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! [`classify`] sorts a URL into a [`Target`]:
//!
//! * [`Target::Video`] - `https://www.tiktok.com/@USER/video/ID`, `/embed/ID`, `/share/video/ID`
//!   (also on `www.tiktokv.com`); the user name is optional and not needed to extract;
//! * [`Target::Short`] - `https://vm.tiktok.com/CODE`, `https://vt.tiktok.com/CODE` and
//!   `https://www.tiktok.com/t/CODE`, which redirect to a post. The redirect is followed with
//!   a `HEAD` request and the final URL goes back to the registry.
//!
//! Profiles, hashtags, sounds and playlists are not handled.
//!
//! # How it extracts
//!
//! The post page carries the post as JSON in a `<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__">`
//! tag; `__DEFAULT_SCOPE__` / `webapp.video-detail` holds the item. The format logic
//! (yt-dlp's `_extract_web_formats`) lists, worst to best:
//!
//! * every `bitrateInfo` stream (`<codec>_<resolution>_<bitrate>` ids such as
//!   `bytevc1_1080p_1094429`), with H.264 or H.265 codecs;
//! * the `playAddr` and `downloadAddr` files (`play`, `download`);
//! * the music track as an audio-only format (`audio`), which is what slideshows have.
//!
//! The social media website's media servers refuse requests without the cookies the page set, so those cookies
//! and a `Referer` travel with every format in `Info::http_headers`.
//!
//! # Limits and failure modes
//!
//! yt-dlp's other routes are not ported: the mobile API needs synthetic device fingerprints,
//! and pages that answer with a bot challenge instead of data (yt-dlp solves it with a
//! scripted browser fingerprint) fail with `Unable to extract universal data for rehydration`.
//! Other messages the user may see:
//!
//! * `TikTok is requiring login for access to this content` (redirected to `/login`);
//! * `This post may not be comfortable for some audiences. Log in for access`;
//! * `You do not have permission to view this post...` (private post);
//! * `Your IP address is blocked from accessing this post`;
//! * `Video not available, status code N` (deleted or region-limited).
//!
//! # What `Info` contains
//!
//! `id`, `title` (the caption, 72 characters at most, or `TikTok video #ID`), `description`,
//! `uploader` (the unique id), `upload_date`, `view_count`, `duration`, `thumbnail`, formats,
//! and the `Referer`/`Cookie` headers.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::tiktok::{classify, Target};
//! use telluride::url::Url;
//!
//! let video = Url::parse("https://www.tiktok.com/@someone/video/7123456789012345678").unwrap();
//! assert_eq!(
//!     classify(&video),
//!     Some(Target::Video { user: Some("someone".into()), id: "7123456789012345678".into() })
//! );
//!
//! let short = Url::parse("https://vm.tiktok.com/ZMabc123/").unwrap();
//! assert_eq!(classify(&short), Some(Target::Short));
//!
//! assert_eq!(classify(&Url::parse("https://www.tiktok.com/@someone").unwrap()), None);
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Method, Request};
use crate::model::{Extracted, Format};
use crate::scrape::{
    date_from_timestamp, delegate, finish_ordered, json_get, new_info, ranked, search_json,
    sort_ranked, str_at, truncate_string, url_or_none, Ranked,
};
use crate::url::Url;
use serde_json::Value;

/// The extractor for the social media website post and short-link URLs.
pub struct TikTok;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: TikTok = TikTok;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "TikTok";

/// What a social media website URL is, as returned by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A post, with the user name when the URL has one.
    Video {
        /// `@user` of the URL, if any.
        user: Option<String>,
        /// The numeric post id.
        id: String,
    },
    /// A short link that redirects to a post.
    Short,
}

/// Classifies `url` like yt-dlp's `TikTokIE` and `TikTokVMIE` patterns; `None` for anything else
/// (profiles, other hosts, non-http schemes).
///
/// # Examples
///
/// ```
/// use telluride::extractor::tiktok::{classify, Target};
/// use telluride::url::Url;
///
/// let embed = Url::parse("https://www.tiktok.com/embed/7123456789").unwrap();
/// assert_eq!(classify(&embed), Some(Target::Video { user: None, id: "7123456789".into() }));
/// ```
pub fn classify(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    match url.host.as_str() {
        "www.tiktok.com" | "www.tiktokv.com" => {
            if let Some(c) =
                crate::re!(r"^/(?:embed|(?:share|@([\w.-]+)?)/video)/(\d+)").captures(&url.path)
            {
                return Some(Target::Video {
                    user: c.get(1).map(|m| m.as_str().to_string()),
                    id: c[2].to_string(),
                });
            }
            (url.host == "www.tiktok.com" && crate::re!(r"^/t/\w+").is_match(&url.path))
                .then_some(Target::Short)
        }
        "vm.tiktok.com" | "vt.tiktok.com" => {
            crate::re!(r"^/\w+").is_match(&url.path).then_some(Target::Short)
        }
        _ => None,
    }
}

/// `https://www.tiktok.com/@user/video/id` (`_` stands for an unknown user).
fn page_url(user: Option<&str>, id: &str) -> String {
    format!(
        "https://www.tiktok.com/@{}/video/{id}",
        user.filter(|u| !u.is_empty()).unwrap_or("_")
    )
}

/// The resolutions the social media website names, worst to best (yt-dlp's `QUALITIES`).
const QUALITIES: [&str; 4] = ["360p", "540p", "720p", "1080p"];

/// The social media website sometimes gives `//host/path` URLs; makes them https.
fn proto_relative(url: &str) -> String {
    match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    }
}

/// An unsigned integer at `path`, from a JSON number (float truncated) or numeric string.
fn int_at(v: &Value, path: &[&str]) -> Option<u64> {
    match json_get(v, path)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `(format_id, codec, resolution, bitrate)` of a `UrlKey` such as
/// `v09044g_bytevc1_1080p_1094429`.
fn parse_url_key(key: &str) -> Option<(String, String, String, u64)> {
    let c = crate::re!(r"v[^_]+_(([^_]+)_(\d+p)_(\d+))").captures(key)?;
    Some((c[1].to_string(), c[2].to_string(), c[3].to_string(), c[4].parse().ok()?))
}

/// yt-dlp's `_extract_web_formats`, worst to best.
fn web_formats(detail: &Value) -> Vec<Format> {
    let video = detail.get("video").filter(|v| v.is_object());
    let play_width = video.and_then(|v| int_at(v, &["width"])).map(|w| w as u32);
    let play_height = video.and_then(|v| int_at(v, &["height"])).map(|h| h as u32);
    let ratio = match (play_width, play_height) {
        (Some(w), Some(h)) if h > 0 && w > 0 => f64::from(w) / f64::from(h),
        _ => 0.5625,
    };
    let mut items: Vec<Ranked> = Vec::new();
    let common = |id: &str, url: &str| {
        let mut f = Format::new(id, proto_relative(url), "mp4");
        f.vcodec = "h264".into();
        f.acodec = "aac".into();
        f.protocol = Some("https".into());
        f
    };

    for bitrate in video
        .and_then(|v| v.get("bitrateInfo"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let urls: Vec<&str> = json_get(bitrate, &["PlayAddr", "UrlList"])
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|u| url_or_none(&proto_relative(u)).is_some())
            .collect();
        if urls.is_empty() {
            continue;
        }
        let key = str_at(bitrate, &["PlayAddr", "UrlKey"]).unwrap_or_default();
        let parsed = parse_url_key(&key);
        let (id, codec, res, bit) = match &parsed {
            Some((id, codec, res, bit)) => (id.clone(), Some(codec.as_str()), Some(res.as_str()), Some(*bit)),
            None => (String::new(), None, None, None),
        };
        let bytevc2 = codec == Some("bytevc2");
        let quality = res
            .and_then(|r| QUALITIES.iter().position(|q| *q == r))
            .map(|i| i as f64);
        let (mut width, mut height) = (None, None);
        if let Some(mut dimension) = res.and_then(|r| r.trim_end_matches('p').parse::<u32>().ok()) {
            if dimension == 540 {
                dimension = 576; // '540p' is actually 576p
            }
            if ratio < 1.0 {
                let y = (f64::from(dimension) / ratio) as u32;
                width = Some(dimension);
                height = Some(y - (y % 2));
            } else {
                let x = (f64::from(dimension) * ratio) as u32;
                width = Some(x + (x % 2));
                height = Some(dimension);
            }
        }
        for url in urls {
            let mut f = common(&id, url);
            if let Some(codec) = codec {
                f.vcodec = if codec == "bytevc1" { "h265" } else { codec }.into();
            }
            f.tbr = bit.map(|b| (b / 1000) as f64).filter(|t| *t > 0.0);
            f.filesize = int_at(bitrate, &["PlayAddr", "DataSize"]);
            f.width = width;
            f.height = height;
            if bytevc2 {
                f.format_note = Some("UNPLAYABLE".into());
            }
            // Some bytevc1 formats are video-only (yt-dlp issues 16622, 17372).
            if url.split(['?', '#']).next().is_some_and(|p| p.ends_with("/media-video-hvc1/")) {
                f.acodec = "none".into();
            }
            items.push(ranked(f, quality, Some(if bytevc2 { -100.0 } else { -1.0 })));
        }
    }

    // No resolution string for the play URL: borrow the quality of the stream
    // of the same width, for sorting.
    let play_quality = items
        .iter()
        .find(|r| r.format.width == play_width && r.extra.quality.is_some_and(|q| q != 0.0))
        .and_then(|r| r.extra.quality);
    let play_urls: Vec<String> = match video.and_then(|v| v.get("playAddr")) {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|e| str_at(e, &["src"])).collect(),
        _ => Vec::new(),
    };
    for url in play_urls {
        if url_or_none(&proto_relative(&url)).is_some() {
            let mut f = common("play", &url);
            f.width = play_width;
            f.height = play_height;
            items.push(ranked(f, play_quality, None));
        }
    }
    let download_urls = [
        video.and_then(|v| str_at(v, &["downloadAddr"])),
        video.and_then(|v| str_at(v, &["download", "url"])),
    ];
    for url in download_urls.into_iter().flatten() {
        if url_or_none(&proto_relative(&url)).is_some() {
            let mut f = common("download", &url);
            f.format_note = Some("watermarked".into());
            items.push(ranked(f, None, Some(-2.0)));
        }
    }

    // _remove_duplicate_formats: the first of each URL wins.
    let mut seen = std::collections::HashSet::new();
    items.retain(|r| seen.insert(r.format.url.clone()));

    if let Some(audio) = str_at(detail, &["music", "playUrl"]).filter(|u| url_or_none(&proto_relative(u)).is_some()) {
        let url = proto_relative(&audio);
        let ext = Url::parse(&url)
            .ok()
            .and_then(|u| u.query_param("mime_type"))
            .map(|m| match m.as_str() {
                "audio_mpeg" => "mp3".to_string(),
                "audio_mp4" => "mp4".to_string(), // yt-dlp: mimetype2ext("audio/mp4")
                other => other.rsplit('_').next().unwrap_or("m4a").to_string(),
            })
            .unwrap_or_else(|| "m4a".to_string());
        let mut f = Format::new("audio", &url, &ext);
        f.acodec = if ext == "m4a" { "aac".into() } else { ext };
        f.vcodec = "none".into();
        f.protocol = Some("https".into());
        items.push(ranked(f, None, None));
    }

    // Filter out broken formats (yt-dlp issue 11034).
    items.retain(|r| Url::parse(&r.format.url).map_or(true, |u| u.host != "www.tiktok.com"));
    sort_ranked(items, &["quality", "codec", "size", "br"])
}

/// Downloads the post page and returns its `__DEFAULT_SCOPE__` data plus the cookies the page set
/// (needed by the media servers). A redirect to `/login` is an explicit login-required error.
fn fetch_post(ctx: &Context<'_>, page: &str) -> Result<(Value, Option<String>)> {
    let mut req = Request::get(page);
    for (k, v) in crate::http::std_headers() {
        if !k.eq_ignore_ascii_case("user-agent") {
            req = req.header(&k, &v);
        }
    }
    let resp = get_ok(ctx.fetcher, &req)?;
    let final_path = Url::parse(&resp.final_url).map(|u| u.path).unwrap_or_default();
    if final_path == "/login" {
        return Err(Error::extractor(
            KEY,
            "TikTok is requiring login for access to this content",
        ));
    }
    let universal = search_json(
        &resp.text(),
        crate::re!(r#"<script[^>]+\bid="__UNIVERSAL_DATA_FOR_REHYDRATION__"[^>]*>"#),
    )
    .and_then(|v| v.get("__DEFAULT_SCOPE__").cloned())
    .filter(|s| s.as_object().is_some_and(|o| !o.is_empty()))
    .ok_or_else(|| Error::extractor(KEY, "Unable to extract universal data for rehydration"))?;
    let cookies = resp
        .header("set-cookie")
        .map(crate::util::cookie_header)
        .filter(|c| !c.is_empty());
    Ok((universal, cookies))
}

/// Reads the post and maps the social media website's `statusCode` to the matching error message.
fn extract_video(ctx: &Context<'_>, user: Option<&str>, id: &str) -> Result<Extracted> {
    let page = page_url(user, id);
    let (universal, cookies) = fetch_post(ctx, &page)?;
    let detail = universal.get("webapp.video-detail");
    let status = detail.and_then(|d| int_at(d, &["statusCode"])).unwrap_or(0);
    let item = detail
        .and_then(|d| json_get(d, &["itemInfo", "itemStruct"]))
        .filter(|i| i.as_object().is_some_and(|o| !o.is_empty()));

    if let Some(item) = item {
        let has_video = item.get("video").and_then(Value::as_object).is_some_and(|o| !o.is_empty());
        if !has_video && item.get("isContentClassified").and_then(Value::as_bool) == Some(true) {
            return Err(Error::extractor(
                KEY,
                "This post may not be comfortable for some audiences. Log in for access",
            ));
        }
        if status == 0 {
            return parse_item(&page, id, item, cookies);
        }
    }
    Err(match status {
        10216 | 10222 => Error::extractor(
            KEY,
            "You do not have permission to view this post. Log into an account that has access",
        ),
        10204 => Error::extractor(KEY, "Your IP address is blocked from accessing this post"),
        _ => Error::extractor(KEY, format!("Video not available, status code {status}")),
    })
}

/// Builds the [`Info`](crate::model::Info) from the item struct; the headers make the media
/// servers accept the download.
fn parse_item(page: &str, id: &str, item: &Value, cookies: Option<String>) -> Result<Extracted> {
    let desc = str_at(item, &["desc"]).unwrap_or_default();
    let title = if desc.is_empty() {
        format!("TikTok video #{id}")
    } else {
        truncate_string(&desc, 72)
    };
    let mut info = new_info(KEY, KEY, id, &title, page);
    info.description = Some(desc).filter(|d| !d.is_empty());
    info.uploader = str_at(item, &["author", "uniqueId"])
        .or_else(|| str_at(item, &["authorInfo", "uniqueId"]))
        .or_else(|| str_at(item, &["author"]));
    info.upload_date = int_at(item, &["createTime"]).map(|t| date_from_timestamp(t as i64));
    info.view_count = int_at(item, &["stats", "playCount"]);
    // audio-only slideshows have a video duration of 0 and an actual audio duration
    info.duration = int_at(item, &["video", "duration"])
        .filter(|d| *d > 0)
        .or_else(|| int_at(item, &["music", "duration"]));
    info.thumbnail = ["cover", "originCover", "thumbnail", "dynamicCover"]
        .iter()
        .find_map(|k| {
            str_at(item, &["video", k])
                .or_else(|| str_at(item, &[k]))
                .and_then(|u| url_or_none(&proto_relative(&u)))
        });
    info.http_headers.insert("Referer".into(), page.to_string());
    if let Some(c) = cookies {
        info.http_headers.insert("Cookie".into(), c);
    }
    info.formats = web_formats(item);
    finish_ordered(KEY, info)
}

/// Follows a short link (HEAD with a `facebookexternalhit` agent, which gets the redirect without
/// a bot check) and extracts the post it leads to.
fn extract_short(ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
    let mut req = Request::get(url.to_string()).header("User-Agent", "facebookexternalhit/1.1");
    req.method = Method::Head;
    let resp = get_ok(ctx.fetcher, &req)?;
    let target = Url::parse(&resp.final_url)?;
    if classify(&target) == Some(Target::Short) {
        // The redirect did not go anywhere: stop instead of looping.
        return Err(Error::Unsupported(resp.final_url));
    }
    delegate(ctx, KEY, &resp.final_url)
}

impl Extractor for TikTok {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Video { user, id } => extract_video(ctx, user.as_deref(), &id),
            Target::Short => extract_short(ctx, url),
        }
    }
}
