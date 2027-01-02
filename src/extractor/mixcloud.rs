//! The music website cloudcasts (`mixcloud.com/USER/SLUG`).
//!
//! Ported from yt-dlp's `mixcloud.py` (`MixcloudIE` only; see
//! `docs/PORTED.tsv`). Playlists, user pages, stream pages and comments are
//! not ported.
//!
//! # URLs handled
//!
//! [`user_and_slug`] accepts `http`/`https` URLs on `mixcloud.com` (also
//! `www.`, `beta.`, `m.`) with two path segments:
//! `https://www.mixcloud.com/USER/SLUG/`. Both are percent-decoded. A second
//! segment that starts with `stream`, `uploads`, `favorites`, `listens` or
//! `playlists` is a user's listing, not a cloudcast, and is refused.
//!
//! # How extraction works
//!
//! One GraphQL request, `https://app.mixcloud.com/graphql?query=...`, built
//! by [`query`] (`cloudcastLookup(lookup: {username, slug})`). It is sent with
//! the plain client name `Telluride/49` as `User-Agent`: the Cloudflare in
//! front of the API rejects browser User-Agents that lack a browser TLS
//! fingerprint. The stream URLs in `streamInfo` (`url`, `hlsUrl`, `dashUrl`)
//! are base64 of an XOR with a fixed site key ([`decrypt`]); the progressive
//! URL is an audio-only `m4a` format, the HLS and DASH manifests are
//! expanded into renditions (a manifest that cannot be read is kept as a
//! single format).
//!
//! # What you get
//!
//! The id is `USER_SLUG`. Title, description, thumbnail, `upload_date`
//! (`publishDate`), `duration` (`audioLength`), `uploader` (owner's display
//! name) and `view_count` (plays).
//!
//! # Failures
//!
//! `Track not found` (no such cloudcast, or the API answered a non-JSON
//! error), `Track unavailable in your country due to licensing
//! restrictions`, `You have reached your play limit for this track`,
//! `Track is restricted`, and `This is an exclusive track: account
//! authentication is required` (exclusive tracks list no stream). If the
//! site changes, compare yt-dlp's GraphQL fields and `_DECRYPTION_KEY`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    base64_decode, finish, format_from_url, get_json, json_get, new_info, str_at, u64_at,
    url_or_none, xor_cipher,
};
use crate::url::{percent_decode, percent_encode, Url};
use crate::util::unified_date;
use serde_json::Value;

/// The music website extractor. See the [module documentation](self).
pub struct Mixcloud;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Mixcloud = Mixcloud;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Mixcloud";
/// XOR key the site uses to obfuscate `streamInfo` (copied from yt-dlp).
const DECRYPTION_KEY: &str = "IFYOUWANTTHEARTISTSTOGETPAIDDONOTDOWNLOADFROMMIXCLOUD";
/// Second path segments that name a user's listing, not a cloudcast.
const RESERVED: [&str; 5] = ["stream", "uploads", "favorites", "listens", "playlists"];

/// `(username, slug)`, percent-decoded, per yt-dlp's `_VALID_URL`; `None` for
/// other URLs and for the user listings (`stream`, `uploads`, `favorites`,
/// `listens`, `playlists`).
///
/// # Examples
///
/// ```
/// use telluride::extractor::mixcloud::user_and_slug;
/// use telluride::url::Url;
///
/// let url = Url::parse("https://www.mixcloud.com/dj-name/some-mix/").unwrap();
/// assert_eq!(user_and_slug(&url), Some(("dj-name".into(), "some-mix".into())));
///
/// let listing = Url::parse("https://www.mixcloud.com/dj-name/uploads/").unwrap();
/// assert_eq!(user_and_slug(&listing), None);
/// ```
pub fn user_and_slug(url: &Url) -> Option<(String, String)> {
    let s = url.to_string();
    let c = crate::re!(r"^https?://(?:(?:www|beta|m)\.)?mixcloud\.com/([^/]+)/([^/]+)").captures(&s)?;
    if RESERVED.iter().any(|r| c[2].starts_with(r)) {
        return None;
    }
    Some((percent_decode(&c[1]), percent_decode(&c[2])))
}

/// The fields requested for a cloudcast.
const FIELDS: &str = "audioLength
    description
    favorites { totalCount }
    isExclusive
    name
    owner { displayName url username }
    picture(width: 1024, height: 1024) { url }
    plays
    publishDate
    streamInfo { dashUrl hlsUrl url }
    restrictedReason
    id";

/// The GraphQL query for one cloudcast. Quotes and backslashes in `username`
/// and `slug` are escaped so a hostile URL cannot break out of the string.
///
/// # Examples
///
/// ```
/// use telluride::extractor::mixcloud::query;
///
/// let q = query("bob", "a\"b");
/// assert!(q.contains(r#"username: "bob", slug: "a\"b""#));
/// assert!(q.contains("streamInfo"));
/// ```
pub fn query(username: &str, slug: &str) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\n  cloudcastLookup(lookup: {{username: \"{}\", slug: \"{}\"}}) {{\n    {FIELDS}\n  }}\n}}",
        esc(username),
        esc(slug)
    )
}

/// Decrypts a `streamInfo` value: base64, then XOR with the site key. `None`
/// when the input is not base64.
///
/// # Examples
///
/// ```
/// use telluride::extractor::mixcloud::decrypt;
///
/// assert_eq!(
///     decrypt("ITItPyZtbmEnIDogID96LCs1PiQjImo1fix9JQ==").as_deref(),
///     Some("https://stream.example/a.m4a")
/// );
/// assert_eq!(decrypt("not base64!"), None);
/// ```
pub fn decrypt(value: &str) -> Option<String> {
    let raw = base64_decode(value)?;
    let plain = xor_cipher(DECRYPTION_KEY.as_bytes(), &raw);
    Some(String::from_utf8_lossy(&plain).into_owned())
}

/// Decrypts and lists the progressive, HLS and DASH streams.
fn stream_formats(fetcher: &dyn Fetcher, stream_info: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    let stream_url = |key: &str| {
        str_at(stream_info, &[key])
            .and_then(|v| decrypt(&v))
            .and_then(|u| url_or_none(&u))
    };
    if let Some(url) = stream_url("url") {
        let mut f = format_from_url("http", &url);
        f.vcodec = NO_CODEC.into();
        f.ext = "m4a".into();
        out.push(f);
    }
    let mut manifests = Vec::new();
    for (key, id) in [("hlsUrl", "hls"), ("dashUrl", "dash")] {
        if let Some(url) = stream_url(key) {
            manifests.push((id, url));
        }
    }
    for formats in crate::util::par_map(&manifests, |(id, url)| {
        if *id == "hls" {
            crate::scrape::hls_formats(fetcher, url, id, false)
        } else {
            crate::scrape::dash_formats(fetcher, url, id)
        }
    }) {
        out.extend(formats);
    }
    out
}

impl Extractor for Mixcloud {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        user_and_slug(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (user, slug) = user_and_slug(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let id = format!("{user}_{slug}");
        let api = format!(
            "https://app.mixcloud.com/graphql?query={}",
            percent_encode(&query(&user, &slug))
        );
        // Cloudflare in front of the API rejects browser User-Agents that
        // lack a browser TLS fingerprint, so a plain client name is used.
        let answer = get_json(ctx.fetcher, &Request::get(api).header("User-Agent", "Telluride/49"))?;
        let cloudcast = json_get(&answer, &["data", "cloudcastLookup"])
            .filter(|c| c.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Track not found"))?;
        match str_at(cloudcast, &["restrictedReason"]).as_deref() {
            None => {}
            Some("tracklist") => {
                return Err(Error::extractor(
                    KEY,
                    "Track unavailable in your country due to licensing restrictions",
                ))
            }
            Some("repeat_play") => {
                return Err(Error::extractor(KEY, "You have reached your play limit for this track"))
            }
            Some(_) => return Err(Error::extractor(KEY, "Track is restricted")),
        }
        let formats = cloudcast.get("streamInfo").map(|s| stream_formats(ctx.fetcher, s)).unwrap_or_default();
        if formats.is_empty() && cloudcast.get("isExclusive").and_then(Value::as_bool) == Some(true) {
            return Err(Error::extractor(KEY, "This is an exclusive track: account authentication is required"));
        }
        let title = str_at(cloudcast, &["name"]).unwrap_or_else(|| slug.clone());
        let mut info = new_info("mixcloud", KEY, &id, &title, &url.to_string());
        info.formats = formats;
        info.description = str_at(cloudcast, &["description"]);
        info.thumbnail = str_at(cloudcast, &["picture", "url"]).and_then(|t| url_or_none(&t));
        info.upload_date = str_at(cloudcast, &["publishDate"]).and_then(|d| unified_date(&d));
        info.duration = u64_at(cloudcast, &["audioLength"]);
        info.uploader = str_at(cloudcast, &["owner", "displayName"]);
        info.view_count = u64_at(cloudcast, &["plays"]);
        finish(KEY, info)
    }
}
