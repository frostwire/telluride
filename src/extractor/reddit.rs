//! The social media website posts, `v.redd.it` videos and `redd.it` short links.
//!
//! Ported from yt-dlp's `reddit.py` (`RedditIE`); see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! * `https://www.reddit.com/r/SUB/comments/ID/title/` (also `old.`, `new.`, `np.`, ... and
//!   `redditmedia.com`, and `/user/NAME/comments/ID`);
//! * `https://redd.it/ID` short links;
//! * `https://v.redd.it/ID`: not a yt-dlp URL form, added here because the video manifests need
//!   no login. See [`classify`] and [`Target`].
//!
//! Community and user listings are not handled.
//!
//! # How it extracts
//!
//! A post is read from its public JSON (`https://www.reddit.com/<slug>/.json`). Before that one
//! request goes to `old.reddit.com` to pick up the anonymous `loid` session cookie (without it
//! the API answers 403; failing to get it is not fatal), and the over-18 / gated-community
//! opt-in cookies yt-dlp sends are added. Then, by what the post is:
//!
//! * **Site-hosted video** (`reddit_video`, possibly from a crosspost parent): the `fallback`
//!   MP4 (video only, no audio track) plus the HLS and DASH renditions from `v.redd.it`, which
//!   carry the audio. The `f=hd,subsAll` HLS query is applied as yt-dlp does.
//! * **A text post with embedded videos** (`media_metadata` items of kind `RedditVideo`): a
//!   [`Playlist`] with one entry per video, each pointing at its `v.redd.it` URL.
//! * **A link to another site**: delegated to the extractor that owns the link, then the
//!   result is relabelled with the post's title, uploader and date.
//! * `v.redd.it` URLs skip the JSON and read the manifests directly.
//!
//! # Limits and failure modes
//!
//! The social media website refuses logged-out clients on many networks ("blocked by network security"). As in
//! yt-dlp the answer is `[Reddit] Account authentication is required`; quarantined and private
//! communities have their own messages. A video still being transcoded gives `This video is
//! processing`. Telluride never logs in.
//!
//! # What `Info` contains
//!
//! `id` (the `v.redd.it` id for hosted video), a title of at most 72 characters, `uploader`
//! (author), `description` (the self text), `upload_date`, `duration`, `thumbnail` (the preview
//! image) and the formats sorted worst to best.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::reddit::{classify, Target};
//! use telluride::url::Url;
//!
//! let post = Url::parse("https://www.reddit.com/r/videos/comments/6rrwyj/title_here/").unwrap();
//! assert_eq!(
//!     classify(&post),
//!     Some(Target::Post { slug: "r/videos/comments/6rrwyj".into(), id: "6rrwyj".into() })
//! );
//!
//! let media = Url::parse("https://v.redd.it/abc123xyz/DASHPlaylist.mpd").unwrap();
//! assert_eq!(classify(&media), Some(Target::Media("abc123xyz".into())));
//!
//! assert_eq!(classify(&Url::parse("https://www.reddit.com/r/videos/").unwrap()), None);
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Entry, Extracted, Format, Playlist};
use crate::scrape::{
    dash_formats, date_from_timestamp, delegate, f64_at, finish, hls_formats, json_get, new_info,
    parse_json, str_at, truncate_string, u32_at, u64_at,
};
use crate::url::{percent_encode, Url};
use crate::util::html_unescape;
use serde_json::Value;

/// The extractor for the social media website posts, `v.redd.it` videos and `redd.it` links.
pub struct Reddit;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Reddit = Reddit;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Reddit";

/// Opt in to age-restricted and "gated" communities, as yt-dlp does.
const OPT_IN_COOKIES: &str = "over18=1; _options=%7B%22pref_gated_sr_optin%22%3A%20true%7D";

/// What a social media website URL points at, as returned by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A post: yt-dlp's `slug` (`r/videos/comments/6rrwyj`) and `id`.
    Post {
        /// Path of the post without its title.
        slug: String,
        /// The post id.
        id: String,
    },
    /// A `v.redd.it` video id.
    Media(String),
}

/// Classifies `url` the way yt-dlp's `_VALID_URL` does, plus `v.redd.it` and `redd.it`.
/// Returns `None` for anything that is not a post or video link (listings, other hosts,
/// non-http schemes).
///
/// # Examples
///
/// ```
/// use telluride::extractor::reddit::{classify, Target};
/// use telluride::url::Url;
///
/// let short = Url::parse("https://redd.it/6rrwyj").unwrap();
/// assert_eq!(
///     classify(&short),
///     Some(Target::Post { slug: "comments/6rrwyj".into(), id: "6rrwyj".into() })
/// );
/// ```
pub fn classify(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    if url.host == "v.redd.it" {
        return crate::re!(r"^/([A-Za-z0-9]+)")
            .captures(&url.path)
            .map(|c| Target::Media(c[1].to_string()));
    }
    if url.host == "redd.it" {
        return crate::re!(r"^/([A-Za-z0-9]+)/?$")
            .captures(&url.path)
            .map(|c| Target::Post {
                slug: format!("comments/{}", &c[1]),
                id: c[1].to_string(),
            });
    }
    if !crate::re!(r"^(?:\w+\.)?reddit(?:media)?\.com$").is_match(&url.host) {
        return None;
    }
    crate::re!(r"^/((?:(?:r|user)/[^/]+/)?comments/([^/?#&]+))")
        .captures(&url.path)
        .map(|c| Target::Post {
            slug: c[1].to_string(),
            id: c[2].to_string(),
        })
}

/// `url` with its `f` query parameter replaced (or added), like `update_url_query`. The HLS
/// playlist only lists subtitle tracks when `f` asks for `subsAll`.
fn with_query_f(url: &str, f: &str) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (crate::url::percent_decode(k), crate::url::percent_decode(v))
        })
        .collect();
    match pairs.iter_mut().find(|(k, _)| k == "f") {
        Some(slot) => slot.1 = f.to_string(),
        None => pairs.push(("f".into(), f.to_string())),
    }
    let query: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect();
    format!("{base}?{}", query.join("&"))
}

/// A non-empty string field with HTML entities decoded (the social media website escapes `&` in URLs as `&amp;`).
fn unescaped(v: &Value, path: &[&str]) -> Option<String> {
    str_at(v, path)
        .filter(|s| !s.is_empty())
        .map(|s| html_unescape(&s).into_owned())
}

/// The post's `reddit_video`: the post's own, then its crosspost parents'.
fn reddit_video(data: &Value) -> Option<&Value> {
    let own = ["secure_media", "media"]
        .iter()
        .filter_map(|k| json_get(data, &[k, "reddit_video"]))
        .find(|v| v.is_object());
    own.or_else(|| {
        data.get("crosspost_parent_list")?
            .as_array()?
            .iter()
            .find_map(|parent| {
                ["secure_media", "media"]
                    .iter()
                    .filter_map(|k| json_get(parent, &[k, "reddit_video"]))
                    .find(|v| v.is_object())
            })
    })
}

/// The HLS and DASH renditions of one `v.redd.it` video.
fn manifest_formats(
    ctx: &Context<'_>,
    id: &str,
    hls_url: Option<String>,
    dash_url: Option<String>,
) -> Vec<Format> {
    let hls = hls_url.unwrap_or_else(|| format!("https://v.redd.it/{id}/HLSPlaylist.m3u8"));
    let dash = dash_url.unwrap_or_else(|| format!("https://v.redd.it/{id}/DASHPlaylist.mpd"));
    let f = Url::parse(&hls)
        .ok()
        .and_then(|u| u.query_param("f"))
        .filter(|f| !f.is_empty())
        .map_or_else(|| "hd,subsAll".to_string(), |f| format!("{f},subsAll"));
    let manifests = [("hls", with_query_f(&hls, &f)), ("dash", dash)];
    crate::util::par_map(&manifests, |(id, url)| {
        if *id == "hls" {
            hls_formats(ctx.fetcher, url, id, false)
        } else {
            dash_formats(ctx.fetcher, url, id)
        }
    })
    .into_iter()
    .flatten()
    .collect()
}

/// The progressive `fallback` MP4 of a hosted video. It has no audio track (`acodec` `none`);
/// the audio comes with the HLS and DASH renditions.
fn fallback_format(rv: &Value) -> Option<Format> {
    let url = unescaped(rv, &["fallback_url"])?;
    let mut f = crate::scrape::format_from_url("fallback", &url);
    f.ext = "mp4".into();
    f.protocol = Some("https".into());
    f.height = u32_at(rv, &["height"]);
    f.width = u32_at(rv, &["width"]);
    f.tbr = f64_at(rv, &["bitrate_kbps"]).map(f64::trunc);
    f.acodec = "none".into();
    f.vcodec = "h264".into();
    f.format_note = Some("DASH video, mp4_dash".into());
    Some(f)
}

/// What the `.json` of a post says, before looking at the media.
fn post_data(ctx: &Context<'_>, slug: &str) -> Result<Value> {
    // Reddit hands out an anonymous session cookie (`loid`) on its first page;
    // without it the API answers 403. A failure here is not fatal.
    let session = ctx
        .fetcher
        .fetch(&Request::get("https://old.reddit.com/"))
        .ok()
        .and_then(|r| r.header("set-cookie").map(crate::util::cookie_header))
        .filter(|c| !c.is_empty());
    let cookies = match session {
        Some(s) => format!("{OPT_IN_COOKIES}; {s}"),
        None => OPT_IN_COOKIES.to_string(),
    };
    let resp = ctx.fetcher.fetch(
        &Request::get(format!("https://www.reddit.com/{slug}/.json")).header("Cookie", &cookies),
    )?;
    if !(200..300).contains(&resp.status) && resp.status != 403 {
        return Err(Error::Http {
            status: resp.status,
            url: format!("https://www.reddit.com/{slug}/.json"),
        });
    }
    let Ok(data) = parse_json(&resp.text()) else {
        return Err(Error::extractor(KEY, "Account authentication is required"));
    };
    if f64_at(&data, &["error"]) == Some(403.0) {
        return Err(match str_at(&data, &["reason"]).as_deref() {
            Some("quarantined") => Error::extractor(
                KEY,
                "Quarantined subreddit; an account that has opted in is required",
            ),
            Some("private") => Error::extractor(
                KEY,
                "Private subreddit; an account that has been approved is required",
            ),
            other => Error::extractor(
                KEY,
                format!(
                    "HTTP Error 403 Forbidden; reason given: {}",
                    other.unwrap_or("None")
                ),
            ),
        });
    }
    json_get(&data, &["0", "data", "children", "0", "data"])
        .filter(|d| d.is_object())
        .cloned()
        .ok_or_else(|| Error::Parse("Unable to find the post in Reddit's answer".into()))
}

/// Playlist of a text post's embedded `RedditVideo` items.
fn embedded_videos(page_url: &str, title: &str, data: &Value) -> Result<Extracted> {
    let entries: Vec<Entry> = data
        .get("media_metadata")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|m| str_at(m, &["e"]).as_deref() == Some("RedditVideo"))
        .filter(|m| unescaped(m, &["hlsUrl"]).is_some() || unescaped(m, &["dashUrl"]).is_some())
        .filter_map(|m| {
            let id = str_at(m, &["id"]).filter(|i| !i.is_empty())?;
            Some(Entry {
                url: format!("https://v.redd.it/{id}"),
                id,
                title: title.to_string(),
                webpage_url: page_url.to_string(),
                ..Entry::default()
            })
        })
        .collect();
    if entries.is_empty() {
        return Err(Error::extractor(KEY, "No media found"));
    }
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: title.to_string(),
        extractor: KEY.into(),
        entries,
    }))
}

/// The first preview image's source URL, decoded.
fn thumbnail(data: &Value) -> Option<String> {
    let image = data.get("preview")?.get("images")?.as_array()?.first()?;
    unescaped(image, &["source", "url"])
}

/// A post URL: embedded videos, site-hosted video, or a link delegated to another extractor.
fn extract_post(ctx: &Context<'_>, url: &Url, slug: &str, id: &str) -> Result<Extracted> {
    let data = post_data(ctx, slug)?;
    let post_title = str_at(&data, &["title"]).unwrap_or_default();
    let title = truncate_string(&post_title, 72);
    let video_url = str_at(&data, &["url"])
        .ok_or_else(|| Error::Parse("The post has no url".into()))?;
    let page_url = url.to_string();
    let parsed = Url::parse(&video_url).ok();
    let host = parsed.as_ref().map_or("", |u| u.host.as_str());
    let path = parsed.as_ref().map_or("", |u| u.path.as_str());

    // Videos embedded in a text post (also stops us from recursing into this post).
    if host.contains("reddit.com") && path.contains(&format!("/{id}/")) {
        return embedded_videos(&page_url, &title, &data);
    }

    let apply = |info: &mut crate::model::Info| {
        info.upload_date = f64_at(&data, &["created_utc"]).map(|t| date_from_timestamp(t as i64));
        info.uploader = str_at(&data, &["author"]);
        info.description = str_at(&data, &["selftext"]).filter(|s| !s.is_empty());
        if let Some(t) = thumbnail(&data) {
            info.thumbnail = Some(t);
        }
    };

    if let Some(rv) = reddit_video(&data) {
        let fallback = fallback_format(rv);
        let video_id = unescaped(rv, &["fallback_url"])
            .and_then(|u| {
                crate::re!(r"^https?://v\.redd\.it/([^/?#&]+)")
                    .captures(&u)
                    .map(|c| c[1].to_string())
            })
            .unwrap_or_else(|| id.to_string());
        let mut info = new_info(KEY, KEY, &video_id, &title, &page_url);
        apply(&mut info);
        info.duration = u64_at(rv, &["duration"]);
        info.formats.extend(fallback);
        info.formats.extend(manifest_formats(
            ctx,
            &video_id,
            unescaped(rv, &["hls_url"]),
            unescaped(rv, &["dash_url"]),
        ));
        return finish(KEY, info);
    }

    if host == "v.redd.it" {
        return Err(Error::extractor(KEY, "This video is processing"));
    }

    // Not hosted on Reddit: the other site's extractor does the work, under
    // the post's own title, uploader and date (yt-dlp's url_transparent).
    let mut result = delegate(ctx, KEY, &video_url)?;
    if let Extracted::Video(info) = &mut result {
        if !title.is_empty() {
            info.title = crate::util::clean_text(&title);
        }
        let own_description = info.description.take();
        apply(info);
        if info.description.is_none() {
            info.description = own_description;
        }
    }
    Ok(result)
}

/// A bare `v.redd.it` link: only the HLS/DASH manifests are known, so the id doubles as title.
fn extract_media(ctx: &Context<'_>, id: &str) -> Result<Extracted> {
    let page = format!("https://v.redd.it/{id}");
    let mut info = new_info(KEY, KEY, id, id, &page);
    info.formats = manifest_formats(ctx, id, None, None);
    finish(KEY, info)
}

impl Extractor for Reddit {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Post { slug, id } => extract_post(ctx, url, &slug, &id),
            Target::Media(id) => extract_media(ctx, &id),
        }
    }
}
