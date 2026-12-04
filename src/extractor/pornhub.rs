//! Adult video website videos, listings and playlists: `pornhub.com`, `.net`, `.org`,
//! the `pornhubpremium` twins, the onion mirror and Thumbzilla.
//!
//! Ported from yt-dlp's `pornhub.py` (`PornHubIE`, `PornHubUserIE`,
//! `PornHubPagedVideoListIE`, `PornHubUserVideosUploadIE`, `PornHubPlaylistIE`,
//! all folded into this one extractor; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`classify`] returns a [`Kind`] (the host is normalised to the mirror's
//! domain without `www.`; the onion address maps to `pornhub.com`):
//!
//! - `/view_video.php?viewkey=KEY`, `/video/show?viewkey=KEY`,
//!   `/embed/KEY` and `thumbzilla.com/video/KEY/...`: [`Kind::Video`]. View
//!   keys are lowercase letters and digits.
//! - `/playlist/ID`: [`Kind::Playlist`].
//! - `/users/NAME`, `/channels/NAME`, `/model/NAME`, `/pornstar/NAME` (a bare
//!   profile lists its `/videos`, keeping an explicit `?page=`; `.../videos`
//!   and `.../videos/upload` are kept) and any other path (categories,
//!   `/video?o=mv`, ...): [`Kind::Listing`].
//!
//! Anything on an adult video website host that is not a video, embed or playlist is thus a
//! listing: `suitable` is deliberately broad on those hosts.
//!
//! # How extraction works
//!
//! **Video.** The page `https://www.HOST/view_video.php?viewkey=KEY` is
//! fetched with the age-gate cookies (yt-dlp's `_set_age_cookies` plus
//! `platform=pc`) and the standard browser headers. A redirect to a different
//! view key means "deleted or requires login". The page's session cookies
//! (`ss` in particular) are kept: the `get_media` endpoint answers an empty
//! list unless the request carries them. Then:
//!
//! 1. `var flashvars_N = {...}`: `mediaDefinitions` lists HLS/DASH manifests
//!    and one or more `/video/get_media` endpoints (fetched with the session
//!    cookies; each answers the MP4 qualities); `image_url` and
//!    `video_duration` give thumbnail and duration.
//! 2. Older pages assemble URLs from obfuscated `media_*`/`quality_*`
//!    JavaScript variables ([`extract_js_vars`], string concatenation only, no
//!    JS engine); the mobile/TV variant of the page (`platform=tv`) names one
//!    `mediastring`; `downloadBtn` links are added.
//! 3. Manifests are expanded with the site's `Origin`/`Referer` headers.
//!    When plain file links are on offer, HLS playlists are not fetched now:
//!    they would list the same qualities one round trip later, so they are
//!    stored in `Info::deferred_playlists` (never serialized) and the core
//!    expands them only if a plain file turns out dead (`app::extract_video`).
//!    A master playlist that cannot be fetched (the site refuses it
//!    intermittently with HTTP 410) stays as the bare manifest URL, ranked
//!    below real formats, and the downloader can still fetch its fragments.
//!
//! The uploader comes from the `From:` block, the 2026 `usernameWrap` markup
//! (upstream's block is gone) or `MODEL_PROFILE`; the date from the file
//! paths (`/YYYYMM/DD/`) or the JSON-LD.
//!
//! **Listing.** Pages `?page=N` are collected from links carrying a
//! `viewkey` and a `title` inside the main `container` (the drop-down menu
//! before it is skipped) until a page is empty, the page has no
//! `page_next`/`rel=next`/`moreDataBtn`, an explicit `?page=` was given, or
//! `Context::max_entries` is reached. A 404 on a performer's `/videos` falls back to
//! the main page. **Playlist.** The page's `playlistId`, `itemsCount` and
//! `token` drive `/playlist/viewChunked` (36 videos on the first page, 40 per
//! chunk).
//!
//! # What you get
//!
//! Video: title (`twitter:title`, `<h1>`, ...), formats, thumbnail, duration,
//! `uploader`, `upload_date`, `view_count` (short counts such as `2.8M`
//! are understood) and `http_headers` with the site `Origin`/`Referer`.
//! Listing/playlist: a playlist titled with the id.
//!
//! # Failures
//!
//! `PornHub said: MESSAGE` (removed or unavailable), a geo-restriction error,
//! `Video ID is locked`, `Redirection detected; ...`, `Unable to extract
//! title` and `Unable to extract the media URL`. The site's JavaScript
//! cookie challenge (a `RNKEY` page) is reported as `The site answered with
//! a JavaScript challenge page, which Telluride cannot solve`: yt-dlp drives
//! PhantomJS for it, and that is not ported (nor is its netrc login). The
//! TLS-impersonating requests of upstream are plain requests here.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, std_headers, Fetcher, Request, Response};
use crate::model::{Entry, Extracted, Format, Info, Playlist};
use crate::scrape::{
    clean_html, dash_formats, determine_ext, finish, hls_formats_headers, json_array, new_info,
    search_json, url_or_none,
};
use crate::url::{percent_encode, Url};
use crate::util::{cookie_header, html_unescape, unified_date};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// The adult video website extractor. See the [module documentation](self).
pub struct Pornhub;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Pornhub = Pornhub;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "PornHub";

/// yt-dlp's `_set_age_cookies` plus the `platform` cookie of the page variant.
fn base_cookies(platform: &str) -> String {
    format!(
        "age_verified=1; accessAgeDisclaimerPH=1; accessAgeDisclaimerUK=1; accessPH=1; platform={platform}"
    )
}

/// What an adult video website URL asks for, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// One video: the mirror host (`pornhub.com`, ...) and the view key.
    Video {
        /// Site host without `www.`.
        host: String,
        /// The `viewkey`.
        id: String,
    },
    /// A paginated listing of videos at `url` (a user's `/videos`, a category, ...).
    Listing {
        /// Site host without `www.`.
        host: String,
        /// The listing URL (query kept, so sort order survives).
        url: String,
        /// yt-dlp's playlist id.
        id: String,
    },
    /// A `/playlist/<id>` page.
    Playlist {
        /// Site host without `www.`.
        host: String,
        /// The playlist URL without query.
        url: String,
        /// Playlist id.
        id: String,
    },
}

/// The Tor mirror's address; it is treated as `pornhub.com`.
const ONION: &str = "pornhubvybmsymdol4iibwgwtkpwmeyd6luq2gxajgjzfjvotyt5zhyd.onion";

/// The mirror a host belongs to: `pornhub.com`, `pornhubpremium.net`, ...; the
/// onion address maps to `pornhub.com` like yt-dlp's default.
fn site_host(url: &Url) -> Option<String> {
    if url.host_is(ONION) {
        return Some("pornhub.com".into());
    }
    for tld in ["com", "net", "org"] {
        for name in ["pornhub", "pornhubpremium"] {
            let host = format!("{name}.{tld}");
            if url.host_is(&host) {
                return Some(host);
            }
        }
    }
    None
}

/// View keys are lowercase letters and digits.
fn is_view_key(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
}

/// Applies yt-dlp's five `_VALID_URL`s, most specific first. `None` only for
/// hosts that are not that website (or its sibling), malformed view keys and the
/// empty path; every other path on an adult video website host is a listing.
///
/// # Examples
///
/// ```
/// use telluride::extractor::pornhub::{classify, Kind};
/// use telluride::url::Url;
///
/// let video = Url::parse("https://www.pornhub.com/view_video.php?viewkey=ph5a1234abcd").unwrap();
/// assert_eq!(
///     classify(&video),
///     Some(Kind::Video { host: "pornhub.com".into(), id: "ph5a1234abcd".into() })
/// );
///
/// let playlist = Url::parse("https://www.pornhub.com/playlist/12345").unwrap();
/// assert!(matches!(classify(&playlist), Some(Kind::Playlist { .. })));
///
/// // A bare profile lists its /videos.
/// let model = Url::parse("https://www.pornhub.com/model/someone").unwrap();
/// match classify(&model) {
///     Some(Kind::Listing { url, id, .. }) => {
///         assert_eq!(url, "https://www.pornhub.com/model/someone/videos");
///         assert_eq!(id, "someone");
///     }
///     other => panic!("unexpected {other:?}"),
/// }
///
/// assert_eq!(classify(&Url::parse("https://example.com/view_video.php?viewkey=a").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<Kind> {
    if url.host_is("thumbzilla.com") {
        let rest = url.path.strip_prefix("/video/")?;
        let id = rest.split('/').next().unwrap_or("");
        return is_view_key(id).then(|| Kind::Video {
            host: "pornhub.com".into(),
            id: id.to_string(),
        });
    }
    let host = site_host(url)?;
    let path = url.path.trim_start_matches('/');
    let segs: Vec<&str> = path.split('/').collect();
    if matches!(path, "view_video.php" | "video/show") {
        let id = url.query_param("viewkey")?;
        return is_view_key(&id).then_some(Kind::Video { host, id });
    }
    if segs.len() >= 2 && segs[0] == "embed" && is_view_key(segs[1]) {
        return Some(Kind::Video {
            host,
            id: segs[1].to_string(),
        });
    }
    if segs.len() >= 2 && segs[0] == "playlist" && !segs[1].is_empty() {
        let url = format!("https://www.{host}/playlist/{}", segs[1]);
        return Some(Kind::Playlist {
            host,
            url,
            id: segs[1].to_string(),
        });
    }
    let owner_page = matches!(segs[0], "users" | "channels" | "model" | "pornstar")
        && segs.len() >= 2
        && !segs[1].is_empty();
    if owner_page {
        let owner_url = format!("https://www.{host}/{}/{}", segs[0], segs[1]);
        let tail = segs.get(2).copied().unwrap_or("");
        if tail == "videos" && segs.get(3).is_some_and(|s| s.starts_with("upload")) {
            return Some(Kind::Listing {
                host,
                url: format!("{owner_url}/videos/upload"),
                id: segs[1].to_string(),
            });
        }
        if !tail.starts_with("videos") {
            // a bare profile page lists its /videos, keeping an explicit ?page=
            let mut videos = format!("{owner_url}/videos");
            if let Some(page) = url.query_param("page") {
                videos = with_page(&videos, page.parse().unwrap_or(1));
            }
            return Some(Kind::Listing {
                host,
                url: videos,
                id: segs[1].to_string(),
            });
        }
    }
    let id = path.trim_end_matches('/');
    if id.is_empty() {
        return None;
    }
    let mut listing = format!("https://www.{host}/{id}");
    if let Some(q) = &url.query {
        listing = format!("{listing}?{q}");
    }
    Some(Kind::Listing {
        host,
        url: listing,
        id: id.to_string(),
    })
}

/// `url` with its `page` query parameter set to `num` (any fragment and earlier `page=` dropped).
fn with_page(url: &str, num: u64) -> String {
    let url = url.split('#').next().unwrap_or(url);
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut pairs: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("page="))
        .collect();
    let page = format!("page={num}");
    pairs.push(&page);
    format!("{base}?{}", pairs.join("&"))
}

/// The `page=N` of a listing URL, when it has one.
fn page_of(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1;
    query
        .split('&')
        .find_map(|p| p.strip_prefix("page="))
        .and_then(|v| v.parse().ok())
}

/// The `Origin`/`Referer` the CDN and `get_media` expect, for a mirror host.
fn headers_for(host: &str) -> [(&'static str, String); 2] {
    [
        ("Origin", format!("https://www.{host}")),
        ("Referer", format!("https://www.{host}/")),
    ]
}

/// A GET with the given cookies and the standard browser headers.
fn page_request(url: &str, cookies: &str) -> Request {
    let mut req = Request::get(url).header("Cookie", cookies);
    for (k, v) in std_headers() {
        req.headers.entry(k).or_insert(v);
    }
    req
}

/// A JSON number or numeric string as `u32`.
fn int_of(v: &Value) -> Option<u32> {
    match v {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// yt-dlp's `remove_quotes`.
fn remove_quotes(s: &str) -> String {
    let t = s.trim();
    for q in ['"', '\''] {
        if let Some(inner) = t.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner.to_string();
        }
    }
    t.to_string()
}

/// yt-dlp's `extract_js_vars`: `var a="x"+"y"; b=a+"z"` becomes `{a: xy, b: xyz}`
/// (concatenation, `/* comments */`, quotes and references to earlier names only).
/// Anything it does not understand yields a literal, never an error, so hostile
/// pages cannot make it fail.
///
/// # Examples
///
/// ```
/// use telluride::extractor::pornhub::extract_js_vars;
///
/// let vars = extract_js_vars(r#"var a="x"+"y"; b=a+/* hidden */"z""#);
/// assert_eq!(vars["a"], "xy");
/// assert_eq!(vars["b"], "xyz");
/// ```
pub fn extract_js_vars(assignments: &str) -> BTreeMap<String, String> {
    fn value(input: &str, vars: &BTreeMap<String, String>) -> String {
        let no_comments = crate::re!(r"(?s)/\*.*?\*/").replace_all(input, "");
        if no_comments.contains('+') {
            return no_comments.split('+').map(|p| value(p, vars)).collect();
        }
        let t = no_comments.trim();
        match vars.get(t) {
            Some(v) => v.clone(),
            None => remove_quotes(t),
        }
    }
    let mut vars = BTreeMap::new();
    for assn in assignments.split(';') {
        let assn = assn.trim();
        if assn.is_empty() {
            continue;
        }
        let assn = crate::re!(r"var\s+").replace_all(assn, "");
        let Some((name, rhs)) = assn.split_once('=') else {
            continue;
        };
        let v = value(rhs, &vars);
        vars.insert(name.trim().to_string(), v);
    }
    vars
}

/// The cookies a later request should carry: the age cookies plus whatever the
/// page asked the browser to keep (the `ss` session in particular).
fn session_cookies(resp: &Response, platform: &str) -> String {
    let set = resp.header("set-cookie").map(cookie_header).unwrap_or_default();
    if set.is_empty() {
        base_cookies(platform)
    } else {
        format!("{}; {set}", base_cookies(platform))
    }
}

/// Fetches the video page for `platform` (`pc` or `tv`); refuses a redirect to another view key.
fn download_video_page(
    fetcher: &dyn Fetcher,
    host: &str,
    id: &str,
    platform: &str,
) -> Result<(String, String)> {
    let url = format!("https://www.{host}/view_video.php?viewkey={id}");
    let resp = get_ok(fetcher, &page_request(&url, &base_cookies(platform)))?;
    let landed = Url::parse(&resp.final_url).ok();
    if landed.and_then(|u| u.query_param("viewkey")).as_deref() != Some(id) {
        return Err(Error::extractor(
            KEY,
            "Redirection detected; the video may be deleted or require login",
        ));
    }
    Ok((resp.text(), session_cookies(&resp, platform)))
}

/// The error a page announces instead of a video (JS challenge, removal notice, geo-block), if any.
fn page_error(page: &str, id: &str) -> Option<Error> {
    let challenge = crate::re!(
        r#"<body\b[^>]+\bonload=["']go\(\)|document\.cookie\s*=\s*["']RNKEY=|document\.location\.reload\(true\)"#
    );
    if challenge.is_match(page) {
        return Some(Error::extractor(
            KEY,
            "The site answered with a JavaScript challenge page, which Telluride cannot solve",
        ));
    }
    let removed = crate::re!(
        r#"(?s)<div[^>]+class=(?:"[^"]*\b(?:removed|userMessageSection)\b[^"]*"|'[^']*\b(?:removed|userMessageSection)\b[^']*')[^>]*>(.+?)</div>"#
    );
    let no_video = crate::re!(r#"(?s)<section[^>]+class=["']noVideo["'][^>]*>(.+?)</section>"#);
    let msg = removed
        .captures(page)
        .or_else(|| no_video.captures(page))
        .map(|c| clean_html(&c[1]));
    if let Some(msg) = msg.filter(|m| !m.is_empty()) {
        let msg = crate::re!(r"\s+").replace_all(&msg, " ").trim().to_string();
        return Some(Error::extractor(KEY, format!("PornHub said: {msg}")));
    }
    let geo = crate::re!(r#"class=["']geoBlocked["']|>\s*This content is unavailable in your country"#);
    if geo.is_match(page) {
        return Some(Error::extractor(
            KEY,
            format!("{id}: This video is not available from your location due to geo restriction"),
        ));
    }
    None
}

/// Title from `twitter:title`, the `<h1>`, `data-video-title` or `shareTitle`.
fn video_title(page: &str) -> Option<String> {
    if let Some(t) = html::meta_content(page, &["twitter:title"]) {
        return Some(t);
    }
    let h1 = crate::re!(r#"(?s)<h1[^>]+class=["']title["'][^>]*>(.+?)</h1>"#);
    let data = crate::re!(r#"<div[^>]+data-video-title=(?:"([^"]+)"|'([^']+)')"#);
    let share = crate::re!(r#"shareTitle["']\s*[=:]\s*(?:"([^"]+)"|'([^']+)')"#);
    if let Some(c) = h1.captures(page) {
        return Some(clean_html(&c[1]));
    }
    for re in [data, share] {
        if let Some(c) = re.captures(page) {
            let m = c.get(1).or_else(|| c.get(2))?;
            return Some(html_unescape(m.as_str()).into_owned());
        }
    }
    None
}

/// The `(url, height)` pairs of `flashvars_N.mediaDefinitions`, deduplicated.
fn flashvar_urls(fv: &Value, seen: &mut HashSet<String>) -> Vec<(String, Option<u32>)> {
    let mut out = Vec::new();
    for def in fv
        .get("mediaDefinitions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(url) = def.get("videoUrl").and_then(Value::as_str).filter(|u| !u.is_empty())
        else {
            continue;
        };
        if seen.insert(url.to_string()) {
            out.push((url.to_string(), def.get("quality").and_then(int_of)));
        }
    }
    out
}

/// The JavaScript variable block of older pages: `media_*`, `quality_*` and
/// `qualityItems_*` (a JSON list of `{url}`) assemble the download URLs.
fn js_var_urls(page: &str, seen: &mut HashSet<String>) -> Vec<(String, Option<u32>)> {
    let Some(block) = crate::re!(r"(var\s+(?:media|quality|qualityItems)_.+)").find(page) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut add = |url: &str| {
        if let Some(u) = url_or_none(url) {
            if seen.insert(u.clone()) {
                out.push((u, None));
            }
        }
    };
    for (name, value) in extract_js_vars(block.as_str()) {
        if name.starts_with("qualityItems") {
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&value) {
                for item in &items {
                    if let Some(u) = item.get("url").and_then(Value::as_str) {
                        add(u);
                    }
                }
            }
        } else if name.starts_with("media") || name.starts_with("quality") {
            add(&value);
        }
    }
    out
}

/// The streams behind a playlist or manifest link, fetched; `None` for a plain file link.
fn expand(ctx: &Context<'_>, host: &str, url: &str) -> Option<Vec<Format>> {
    let headers = headers_for(host);
    let header_refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match determine_ext(url).as_deref() {
        Some("mpd") => Some(dash_formats(ctx.fetcher, url, "dash")),
        Some("m3u8") => Some(hls_formats_headers(ctx.fetcher, url, Some("hls"), false, &header_refs)),
        _ => None,
    }
}

/// Files `url` into `out` (or `unexpanded`), given what [`expand`] found for it.
fn add_format(
    host: &str,
    out: &mut Vec<Format>,
    unexpanded: &mut Vec<Format>,
    url: &str,
    height: Option<u32>,
    expanded: Option<Vec<Format>>,
) {
    let headers = headers_for(host);
    let header_refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match expanded {
        Some(expanded) if determine_ext(url).as_deref() == Some("m3u8") => {
            // A refused master playlist comes back as the bare manifest URL: keep it
            // apart so it never outranks formats we can really download.
            match expanded.as_slice() {
                [only] if only.height.is_none() && only.format_id == "hls" => {
                    unexpanded.extend(expanded);
                }
                _ => out.extend(expanded),
            }
        }
        Some(expanded) => out.extend(expanded),
        None => {
            let height = height.or_else(|| {
                crate::re!(r"(\d+)[pP]?_\d+[kK]")
                    .captures(url)
                    .and_then(|c| c[1].parse().ok())
            });
            let id = height.map_or_else(|| out.len().to_string(), |h| format!("{h}p"));
            let mut f = crate::scrape::format_from_url(&id, url);
            f.height = height;
            for (k, v) in &header_refs {
                f.http_headers.insert((*k).into(), (*v).into());
            }
            out.push(f);
        }
    }
}

/// A count such as `1,234,567`, `1.234.567` or `2.8M`.
fn count(page: &str, re: &regex::Regex) -> Option<u64> {
    let raw = re.captures(page)?.get(1)?.as_str().to_string();
    if raw.ends_with(|c: char| c.is_ascii_alphabetic()) {
        return crate::util::str_to_int(&raw);
    }
    let cleaned: String = raw.chars().filter(char::is_ascii_digit).collect();
    cleaned.parse().ok()
}

/// The video flow described in the module documentation.
fn extract_video(ctx: &Context<'_>, url: &Url, host: &str, id: &str) -> Result<Extracted> {
    let (page, cookies) = download_video_page(ctx.fetcher, host, id, "pc")?;
    if let Some(e) = page_error(&page, id) {
        return Err(e);
    }
    let title = video_title(&page)
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;

    let mut seen = HashSet::new();
    let mut video_urls: Vec<(String, Option<u32>)> = Vec::new();
    let (mut thumbnail, mut duration) = (None, None);
    let flashvars = search_json(&page, crate::re!(r"var\s+flashvars_\d+\s*=\s*"));
    if let Some(fv) = &flashvars {
        thumbnail = fv.get("image_url").and_then(Value::as_str).map(str::to_string);
        duration = fv.get("video_duration").and_then(int_of).map(u64::from);
        video_urls = flashvar_urls(fv, &mut seen);
    }
    if video_urls.is_empty() {
        video_urls = js_var_urls(&page, &mut seen);
        if video_urls.is_empty() && crate::re!(r#"<[^>]+\bid=["']lockedPlayer"#).is_match(&page) {
            return Err(Error::extractor(KEY, format!("Video {id} is locked")));
        }
    }
    if video_urls.is_empty() {
        // the mobile/tv variant of the page names one stream directly
        let (tv_page, _) = download_video_page(ctx.fetcher, host, id, "tv")?;
        let block = crate::re!(r"(var.+?mediastring.+?)</script>").captures(&tv_page);
        let vars = block.map(|c| extract_js_vars(&c[1])).unwrap_or_default();
        let media = vars
            .get("mediastring")
            .and_then(|u| url_or_none(u))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the media URL"))?;
        if seen.insert(media.clone()) {
            video_urls.push((media, None));
        }
    }
    let download_btn = crate::re!(
        r#"<a[^>]+\bclass=["']downloadBtn\b[^>]+\bhref=(?:"([^"]+)"|'([^']+)')"#
    );
    for c in download_btn.captures_iter(&page) {
        if let Some(m) = c.get(1).or_else(|| c.get(2)) {
            let u = html_unescape(m.as_str()).into_owned();
            if seen.insert(u.clone()) {
                video_urls.push((u, None));
            }
        }
    }

    let mut upload_date = None;
    // The links to file, in page order: a `get_media` link is first asked for the links it holds.
    let mut targets: Vec<(String, Option<u32>)> = Vec::new();
    for (video_url, height) in &video_urls {
        if upload_date.is_none() {
            upload_date = crate::re!(r"/(\d{6})/(\d{2})/")
                .captures(video_url)
                .map(|c| format!("{}{}", &c[1], &c[2]));
        }
        if video_url.contains("/video/get_media") {
            for media in json_array(ctx.fetcher, &page_request(video_url, &cookies)) {
                let Some(u) = media.get("videoUrl").and_then(Value::as_str).and_then(url_or_none)
                else {
                    continue;
                };
                targets.push((u, media.get("quality").and_then(int_of)));
            }
            continue;
        }
        targets.push((video_url.clone(), *height));
    }
    // With plain files on offer, the HLS playlists are left for the core to fetch only if a plain
    // file turns out dead (they would list the same qualities, one round trip later). DASH
    // manifests, and playlists with no plain file beside them, are fetched now, all at once.
    let has_plain = targets
        .iter()
        .any(|(u, _)| !matches!(determine_ext(u).as_deref(), Some("m3u8" | "mpd")));
    let mut deferred = Vec::new();
    let live: Vec<&(String, Option<u32>)> = targets
        .iter()
        .filter(|(u, _)| {
            if has_plain && determine_ext(u).as_deref() == Some("m3u8") {
                deferred.push(crate::model::DeferredPlaylist {
                    url: u.clone(),
                    headers: headers_for(host)
                        .into_iter()
                        .map(|(k, v)| (k.to_string(), v))
                        .collect(),
                });
                false
            } else {
                true
            }
        })
        .collect();
    let expansions = crate::util::par_map(&live, |(u, _)| expand(ctx, host, u));
    let mut formats = Vec::new();
    let mut unexpanded = Vec::new();
    for ((u, height), expanded) in live.iter().zip(expansions) {
        add_format(host, &mut formats, &mut unexpanded, u, *height, expanded);
    }

    let model = search_json(&page, crate::re!(r"var\s+MODEL_PROFILE\s*=\s*"));
    let from = crate::re!(
        r#"(?s)From:&nbsp;.+?<(?:a\b[^>]+\bhref=["']/(?:(?:user|channel)s|model|pornstar)/|span\b[^>]+\bclass=["']username)[^>]+>(.+?)<"#
    );
    // yt-dlp's `From:` markup is gone from current pages; the uploader link now
    // sits in the `usernameWrap` block of the video info.
    let wrap = crate::re!(
        r#"(?s)<div[^>]+class="usernameWrap[^"]*"[^>]*>.*?<a\b[^>]+\bhref="/(?:(?:user|channel)s|model|pornstar)/[^"]*"[^>]*>([^<]+)</a>"#
    );
    let uploader = from
        .captures(&page)
        .or_else(|| wrap.captures(&page))
        .map(|c| clean_html(&c[1]))
        .filter(|u| !u.is_empty())
        .or_else(|| {
            model
                .as_ref()
                .and_then(|m| m.get("username"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });

    let ld = html::json_ld(&page)
        .into_iter()
        .find(|v| v.get("@type").and_then(Value::as_str) == Some("VideoObject"));
    if thumbnail.is_none() {
        thumbnail = ld
            .as_ref()
            .and_then(|v| v.get("thumbnailUrl"))
            .and_then(|t| match t {
                Value::String(s) => Some(s.clone()),
                Value::Array(a) => a.first().and_then(Value::as_str).map(str::to_string),
                _ => None,
            });
    }
    if upload_date.is_none() {
        upload_date = ld
            .as_ref()
            .and_then(|v| v.get("uploadDate"))
            .and_then(Value::as_str)
            .and_then(unified_date);
    }

    let mut info: Info = new_info("PornHub", KEY, id, &title, &url.to_string());
    info.uploader = uploader;
    info.upload_date = upload_date;
    info.thumbnail = thumbnail;
    info.duration = duration;
    info.view_count = count(
        &page,
        crate::re!(r#"<span class="count">([\d,\.]+[KkMm]?)</span> [Vv]iews"#),
    );
    if formats.is_empty() {
        formats = unexpanded;
    }
    info.formats = formats;
    info.deferred_playlists = deferred;
    for (k, v) in headers_for(host) {
        info.http_headers.insert(k.into(), v);
    }
    finish(KEY, info)
}

/// `(view key, title)` of every video link inside the main container of a
/// listing page, first occurrence only. The drop-down menu before the
/// container links videos too and is skipped.
fn page_entries(page: &str, host: &str) -> Vec<Entry> {
    let container = crate::re!(r#"(?s)<div[^>]+class=["']container.+"#)
        .find(page)
        .map_or(page, |m| m.as_str());
    let link = crate::re!(
        r#"href="/?view_video\.php\?[^"]*\bviewkey=([\da-z]+)[^"]*"[^>]*\s+title="([^"]+)""#
    );
    let mut seen = HashSet::new();
    link.captures_iter(container)
        .filter(|c| seen.insert(c[1].to_string()))
        .map(|c| {
            let url = format!("https://www.{host}/view_video.php?viewkey={}", &c[1]);
            Entry {
                id: c[1].to_string(),
                title: html_unescape(&c[2]).into_owned(),
                webpage_url: url.clone(),
                url,
                ..Entry::default()
            }
        })
        .collect()
}

/// Whether the listing page offers a next page.
fn has_more(page: &str) -> bool {
    crate::re!(
        r#"<li[^>]+\bclass=["']page_next|<link[^>]+\brel=["']next|<button[^>]+\bid=["']moreDataBtn"#
    )
    .is_match(page)
}

/// A listing: `?page=N` pages until empty, explicit page, or `max_entries`.
fn extract_listing(ctx: &Context<'_>, host: &str, url: &str, id: &str) -> Result<Extracted> {
    let cookies = base_cookies("pc");
    let page = page_of(url);
    let first = page.unwrap_or(1);
    let mut base = url.to_string();
    let mut entries: Vec<Entry> = Vec::new();
    let mut num = first;
    loop {
        let get = |base: &str| get_ok(ctx.fetcher, &page_request(&with_page(base, num), &cookies));
        let not_found = |e: &Error| matches!(e, Error::Http { status: 404, .. });
        let resp = match get(&base) {
            Ok(r) => r,
            // some pornstar pages have no /videos listing: paginate the main page instead
            Err(e) if not_found(&e) && num == first && base.contains("/videos") => {
                base = base.replace("/videos", "");
                get(&base)?
            }
            Err(e) if not_found(&e) && num != first => break,
            Err(e) => return Err(e),
        };
        let text = resp.text();
        let found = page_entries(&text, host);
        if found.is_empty() {
            break;
        }
        entries.extend(found);
        if entries.len() >= ctx.max_entries || page.is_some() || !has_more(&text) {
            break;
        }
        num += 1;
    }
    finish_playlist(ctx, id, entries)
}

/// Deduplicates by id, truncates to `max_entries` and wraps the entries as a playlist titled `id`.
fn finish_playlist(ctx: &Context<'_>, id: &str, mut entries: Vec<Entry>) -> Result<Extracted> {
    let mut seen = HashSet::new();
    entries.retain(|e| seen.insert(e.id.clone()));
    entries.truncate(ctx.max_entries);
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: id.to_string(),
        extractor: KEY.into(),
        entries,
    }))
}

/// A `/playlist/ID` page: first page, then the `viewChunked` pages.
fn extract_playlist(ctx: &Context<'_>, host: &str, url: &str, id: &str) -> Result<Extracted> {
    let cookies = base_cookies("pc");
    let first = get_ok(ctx.fetcher, &page_request(url, &cookies))?.text();
    let grab = |re: &regex::Regex, what: &str| -> Result<String> {
        re.captures(&first)
            .map(|c| c[1].to_string())
            .ok_or_else(|| Error::extractor(KEY, format!("Unable to extract {what}")))
    };
    let playlist_id = grab(crate::re!(r#"var\s+playlistId\s*=\s*"([^"]+)""#), "playlist_id")?;
    let count: i64 = grab(crate::re!(r"var\s+itemsCount\s*=\s*([0-9]+)\s*\|\|"), "video_count")?
        .parse()
        .unwrap_or(0);
    let token = grab(crate::re!(r#"var\s+token\s*=\s*"([^"]+)""#), "token")?;
    // the first page holds 36 videos, each chunk after it 40
    let pages = if count <= 36 { 1 } else { (count - 36 + 39) / 40 + 1 };
    let mut entries = page_entries(&first, host);
    for num in 2..=pages {
        if entries.len() >= ctx.max_entries {
            break;
        }
        let chunk = format!(
            "https://www.{host}/playlist/viewChunked?id={}&page={num}&token={}",
            percent_encode(&playlist_id),
            percent_encode(&token)
        );
        let Ok(resp) = get_ok(ctx.fetcher, &page_request(&chunk, &cookies)) else {
            break;
        };
        let more = page_entries(&resp.text(), host);
        if more.is_empty() {
            break;
        }
        entries.extend(more);
    }
    finish_playlist(ctx, id, entries)
}

impl Extractor for Pornhub {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Kind::Video { host, id } => extract_video(ctx, url, &host, &id),
            Kind::Listing { host, url, id } => extract_listing(ctx, &host, &url, &id),
            Kind::Playlist { host, url, id } => extract_playlist(ctx, &host, &url, &id),
        }
    }
}
