//! Wikimedia Commons files (`commons.wikimedia.org/wiki/File:NAME`), ported
//! from yt-dlp's `wikimedia.py`. The MediaWiki `videoinfo` API lists the
//! original file and every transcode. Wikimedia's robot policy asks for an
//! identifying User-Agent (a browser one is blocked), so the extractor and
//! the formats it returns carry one.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::formats::codecs::parse_codecs;
use crate::formats::mpd::mimetype2ext;
use crate::http::Request;
use crate::model::{Extracted, Format};
use crate::scrape::{clean_html, f64_at, finish, format_from_url, get_json, json_get, new_info, str_at, u32_at, u64_at, url_or_none};
use crate::url::{form_decode, percent_encode, Url};
use crate::util::unified_date;
use serde_json::Value;

/// Wikimedia Commons file pages.
pub struct Wikimedia;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Wikimedia = Wikimedia;

const KEY: &str = "wikimedia.org";
/// The User-Agent Wikimedia's robot policy asks for.
pub const USER_AGENT: &str = "Telluride/49 (https://www.frostwire.com; video downloader)";

/// The file name as written in the URL (still percent-encoded).
pub fn file_name(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://commons\.wikimedia\.org/wiki/File:([^/#?]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

fn headers(f: &mut Format) {
    f.http_headers.insert("User-Agent".into(), USER_AGENT.into());
}

fn derivative_format(d: &Value) -> Option<Format> {
    let src = url_or_none(&str_at(d, &["src"])?)?;
    let mut f = format_from_url("", &src);
    f.width = u32_at(d, &["width"]);
    f.height = u32_at(d, &["height"]);
    f.tbr = u64_at(d, &["bandwidth"]).map(|b| b as f64 / 1000.0);
    if let Some(t) = str_at(d, &["type"]) {
        if let Some(c) = crate::re!(r#"^([^;]+)(?:;\s*codecs="([^"]+)")?"#).captures(&t) {
            f.ext = mimetype2ext(&c[1]);
            if let Some(codecs) = c.get(2).and_then(|m| parse_codecs(m.as_str())) {
                f.vcodec = codecs.vcodec;
                f.acodec = codecs.acodec;
            }
        }
    }
    headers(&mut f);
    Some(f)
}

impl Extractor for Wikimedia {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        file_name(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let display = file_name(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let title = format!("File:{}", form_decode(&display.replace('+', "%2B")));
        let api = format!(
            "https://commons.wikimedia.org/w/api.php?action=query&format=json&titles={}&prop=videoinfo&viprop={}",
            percent_encode(&title),
            percent_encode("timestamp|user|url|size|derivatives|timedtext|extmetadata")
        );
        let answer = get_json(ctx.fetcher, &Request::get(api).header("User-Agent", USER_AGENT))?;
        let page = json_get(&answer, &["query", "pages"])
            .and_then(Value::as_object)
            .and_then(|p| p.values().find(|v| v.is_object()))
            .ok_or_else(|| Error::extractor(KEY, "Unable to find the page in the API answer"))?;
        let video = json_get(page, &["videoinfo", "0"])
            .filter(|v| v.is_object())
            .ok_or_else(|| Error::extractor(KEY, "No video info: the file is not a video or audio file"))?;
        let mut formats = Vec::new();
        if let Some(src) = str_at(video, &["url"]).and_then(|u| url_or_none(&u)) {
            let mut f = format_from_url("source", &src);
            f.width = u32_at(video, &["width"]);
            f.height = u32_at(video, &["height"]);
            f.filesize = u64_at(video, &["size"]);
            headers(&mut f);
            formats.push(f);
        }
        formats.extend(video.get("derivatives").and_then(Value::as_array).into_iter().flatten().filter_map(derivative_format));
        // yt-dlp numbers formats that have no id after the fact.
        for (i, f) in formats.iter_mut().enumerate() {
            if f.format_id.is_empty() {
                f.format_id = i.to_string();
            }
        }
        let id = u64_at(page, &["pageid"]).map(|p| p.to_string()).ok_or_else(|| Error::extractor(KEY, "Unable to extract the page id"))?;
        let name = json_get(video, &["extmetadata", "ObjectName", "value"]).and_then(Value::as_str).map(str::to_string);
        let mut info = new_info("wikimedia.org", KEY, &id, name.as_deref().unwrap_or(&display), &url.to_string());
        info.formats = formats;
        info.upload_date = str_at(video, &["timestamp"]).and_then(|d| unified_date(&d));
        info.description = json_get(video, &["extmetadata", "ImageDescription", "value"])
            .and_then(Value::as_str)
            .map(clean_html)
            .filter(|d| !d.is_empty());
        info.uploader = str_at(video, &["user"]);
        info.duration = f64_at(video, &["duration"]).map(|d| d as u64);
        finish(KEY, info)
    }
}
