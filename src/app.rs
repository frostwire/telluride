//! The program: banner, mode dispatch, JSON and error output.

use crate::cli::{self, Args};
use crate::error::{Error, Result};
use crate::extractor::{self, Context};
use crate::http::Fetcher;
use crate::model::{Entry, Extracted, Info, Playlist, MAX_PLAYLIST_ENTRIES};
use crate::normalize::{normalize_youtube_channel_url, TAB_IDS};
use std::io::Write;

/// Build number printed in the banner; FrostWire's `TellurideBuild` parses it.
/// Telluride 48 was the last Python build.
pub const BUILD: u32 = 49;

/// Writes the banner. It must contain a `Build N` line and no `{`.
pub fn welcome<W: Write>(out: &mut W, year: i64, cwd: &str) -> std::io::Result<()> {
    writeln!(out)?;
    writeln!(out, "Telluride Cloud Video Downloader. Build {BUILD}")?;
    writeln!(
        out,
        "Copyright 2020-{year} FrostWire LLC. Licensed under Apache 2.0."
    )?;
    writeln!(
        out,
        "Rust {} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    )?;
    writeln!(out, "CWD={cwd}")?;
    writeln!(out)
}

/// The civil year of a Unix timestamp.
pub fn year_of(unix_secs: u64) -> i64 {
    // Howard Hinnant's civil-from-days.
    let z = (unix_secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(m <= 2)
}

/// Runs the program and returns the process exit code.
pub fn run<W: Write>(argv: &[String], fetcher: &dyn Fetcher, out: &mut W) -> i32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let _ = welcome(out, year_of(now), &cwd);
    let args = cli::parse(argv);
    match run_args(&args, fetcher, out) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(out, "ERROR: {e}");
            1
        }
    }
}

fn run_args<W: Write>(args: &Args, fetcher: &dyn Fetcher, out: &mut W) -> Result<()> {
    if args.help {
        let _ = write!(out, "{}", cli::HELP);
        return Ok(());
    }
    let Some(page_url) = args.page_url.as_deref() else {
        let _ = writeln!(
            out,
            "Please pass a video page URL or \"--help\" for instructions\n"
        );
        return Err(Error::Usage("no URL given".into()));
    };
    let ctx = Context {
        fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };
    if args.playlist {
        let playlist = extract_playlist(&ctx, page_url)?;
        return emit_json(out, &playlist);
    }
    let info = with_format_headers(extract_video(&ctx, page_url)?);
    if args.meta_only {
        return emit_json(out, &info);
    }
    crate::download::download(&ctx, &info, args.audio_only, out)
}

/// yt-dlp puts `std_headers`, the page's headers and the format's own in the
/// `http_headers` of **every** format; FrostWire reads them per format.
pub fn with_format_headers(mut info: Info) -> Info {
    let base =
        crate::download::transfer::merge_headers(&crate::http::std_headers(), &info.http_headers);
    for f in &mut info.formats {
        f.http_headers = crate::download::transfer::merge_headers(&base, &f.http_headers);
    }
    info.http_headers = base;
    info
}

fn emit_json<W: Write, T: serde::Serialize>(out: &mut W, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    writeln!(out, "{text}")?;
    Ok(())
}

/// `-m`: one video. A playlist URL yields its first entry's page.
pub fn extract_video(ctx: &Context<'_>, page_url: &str) -> Result<Info> {
    let mut info = extract_unchecked(ctx, page_url)?;
    default_referer(&mut info);
    let deferred = std::mem::take(&mut info.deferred_playlists);
    let direct = |info: &Info| {
        info.formats
            .iter()
            .filter(|f| crate::probe::is_direct(f))
            .count()
    };
    let before = direct(&info);
    let checked = crate::probe::check_info(ctx.fetcher, &mut info);
    // The playlists next to the plain files are only fetched when a plain file was found dead:
    // otherwise they would list the same qualities again, one round trip later.
    if !deferred.is_empty() && (checked.is_err() || direct(&info) < before) {
        expand_deferred(ctx, &mut info, &deferred);
        if !info.formats.is_empty() {
            return Ok(info);
        }
    }
    checked?;
    Ok(info)
}

/// Adds the streams of `deferred` playlists (fetched at the same time) to `info`, in the order
/// the formats are listed everywhere.
pub fn expand_deferred(
    ctx: &Context<'_>,
    info: &mut Info,
    deferred: &[crate::model::DeferredPlaylist],
) {
    let expanded = crate::util::par_map(deferred, |d| {
        let headers: Vec<(&str, &str)> = d
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        crate::scrape::hls_formats_headers(ctx.fetcher, &d.url, Some("hls"), false, &headers)
    });
    for formats in expanded {
        info.formats.extend(formats);
    }
    let base =
        crate::download::transfer::merge_headers(&crate::http::std_headers(), &info.http_headers);
    for f in &mut info.formats {
        f.http_headers = crate::download::transfer::merge_headers(&base, &f.http_headers);
    }
    crate::formats::sort::sort_formats(&mut info.formats);
    crate::scrape::dedupe_format_ids(&mut info.formats);
}

/// A browser sends the page it is on as the `Referer` of every media request, and many CDNs refuse
/// (410, 403) what comes without a Referer from their own site (RedTube's HLS segments, xHamster).
/// A format that names no Referer gets the page's URL, as in the browser. YouTube's CDN is exempt:
/// its clients are matched on their own headers.
pub fn default_referer(info: &mut Info) {
    if info.extractor_key == "Youtube" || info.webpage_url.is_empty() {
        return;
    }
    let has = |h: &std::collections::BTreeMap<String, String>| {
        h.keys().any(|k| k.eq_ignore_ascii_case("referer"))
    };
    if has(&info.http_headers) {
        return;
    }
    for f in &mut info.formats {
        if !has(&f.http_headers) {
            f.http_headers
                .insert("Referer".to_string(), info.webpage_url.clone());
        }
    }
}

fn extract_unchecked(ctx: &Context<'_>, page_url: &str) -> Result<Info> {
    match extractor::extract(ctx, page_url)? {
        Extracted::Video(info) => Ok(*info),
        Extracted::Playlist(p) => {
            let first = p
                .entries
                .first()
                .ok_or_else(|| Error::Parse("Could not extract video metadata".into()))?;
            match extractor::extract(ctx, &first.url)? {
                Extracted::Video(info) => Ok(*info),
                Extracted::Playlist(_) => Err(Error::Parse("nested playlist".into())),
            }
        }
    }
}

/// `-p`: flat playlist or channel listing, at most 50 entries.
pub fn extract_playlist(ctx: &Context<'_>, page_url: &str) -> Result<Playlist> {
    let normalized = normalize_youtube_channel_url(page_url);
    let (title, extractor, raw) = match extractor::extract(ctx, &normalized)? {
        Extracted::Playlist(p) => (p.title, p.extractor, p.entries),
        Extracted::Video(info) => {
            let entry = entry_from_info(&info);
            (info.title, info.extractor_key, vec![entry])
        }
    };
    Ok(Playlist {
        kind: "playlist".into(),
        title,
        extractor,
        entries: clean_entries(raw, ctx.max_entries),
    })
}

fn entry_from_info(info: &Info) -> Entry {
    Entry {
        id: info.id.clone(),
        title: info.title.clone(),
        url: info.webpage_url.clone(),
        webpage_url: info.webpage_url.clone(),
        thumbnail: info.thumbnail.clone(),
        duration: info.duration,
        upload_date: info.upload_date.clone(),
        view_count: info.view_count,
        description: info.description.clone(),
    }
}

/// Drops channel-tab pseudo entries and entries with neither id nor URL,
/// truncates descriptions to 200 chars and the list to `max`.
pub fn clean_entries(raw: Vec<Entry>, max: usize) -> Vec<Entry> {
    raw.into_iter()
        .filter(|e| !TAB_IDS.contains(&e.id.as_str()) && !(e.url.is_empty() && e.id.is_empty()))
        .map(|mut e| {
            if e.webpage_url.is_empty() {
                e.webpage_url = e.url.clone();
            }
            e.description = e
                .description
                .filter(|d| !d.is_empty())
                .map(|d| d.chars().take(200).collect());
            e
        })
        .take(max)
        .collect()
}
