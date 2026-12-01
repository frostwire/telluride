//! Mixcloud cloudcasts (`mixcloud.com/USER/SLUG`), ported from yt-dlp's
//! `mixcloud.py` (`MixcloudIE`). The GraphQL API hands out XOR-obfuscated
//! stream URLs; the progressive M4A is a direct format, the HLS and DASH
//! manifests are kept as single manifest formats. Playlists, users and
//! stream pages are not ported.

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

/// `https://www.mixcloud.com/USER/SLUG/`.
pub struct Mixcloud;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Mixcloud = Mixcloud;

const KEY: &str = "Mixcloud";
const DECRYPTION_KEY: &str = "IFYOUWANTTHEARTISTSTOGETPAIDDONOTDOWNLOADFROMMIXCLOUD";
const RESERVED: [&str; 5] = ["stream", "uploads", "favorites", "listens", "playlists"];

/// `(username, slug)`, percent-decoded, per yt-dlp's `_VALID_URL`.
pub fn user_and_slug(url: &Url) -> Option<(String, String)> {
    let s = url.to_string();
    let c = crate::re!(r"^https?://(?:(?:www|beta|m)\.)?mixcloud\.com/([^/]+)/([^/]+)").captures(&s)?;
    if RESERVED.iter().any(|r| c[2].starts_with(r)) {
        return None;
    }
    Some((percent_decode(&c[1]), percent_decode(&c[2])))
}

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

/// The GraphQL query for one cloudcast.
pub fn query(username: &str, slug: &str) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\n  cloudcastLookup(lookup: {{username: \"{}\", slug: \"{}\"}}) {{\n    {FIELDS}\n  }}\n}}",
        esc(username),
        esc(slug)
    )
}

/// Decrypts a `streamInfo` value: base64, then XOR with the site key.
pub fn decrypt(value: &str) -> Option<String> {
    let raw = base64_decode(value)?;
    let plain = xor_cipher(DECRYPTION_KEY.as_bytes(), &raw);
    Some(String::from_utf8_lossy(&plain).into_owned())
}

fn stream_formats(fetcher: &dyn Fetcher, stream_info: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    for key in ["url", "hlsUrl", "dashUrl"] {
        let Some(url) = str_at(stream_info, &[key])
            .and_then(|v| decrypt(&v))
            .and_then(|u| url_or_none(&u))
        else {
            continue;
        };
        match key {
            "hlsUrl" => out.extend(crate::scrape::hls_formats(fetcher, &url, "hls", false)),
            "dashUrl" => out.extend(crate::scrape::dash_formats(fetcher, &url, "dash")),
            _ => {
                let mut f = format_from_url("http", &url);
                f.vcodec = NO_CODEC.into();
                f.ext = "m4a".into();
                out.push(f);
            }
        }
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
