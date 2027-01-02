//! The program: banner, mode dispatch, JSON and error output.
//!
//! [`run`] is what `main` calls: it prints the banner, parses the command
//! line ([`cli`]), extracts, and writes either JSON (`-m`, `-p`) or
//! the download's progress lines to the writer it is given. Every failure
//! becomes one `ERROR: <message>` line and exit status 1, which is the
//! protocol FrostWire's `TellurideParser` reads (pinned by
//! `tests/test_output_contract.rs`).
//!
//! The extraction half is also public on its own: [`extract_video`] and
//! [`extract_playlist`] are the typed entry points that [`crate::api`] wraps
//! for JNI and that tests drive with a fake [`Fetcher`].
//!
//! # Examples
//!
//! Running the program in-process against a fetcher that never answers,
//! capturing stdout in a `Vec`:
//!
//! ```
//! use telluride::app;
//! use telluride::error::{Error, Result};
//! use telluride::http::{Fetcher, Request, Response, Stream};
//!
//! struct Offline;
//! impl Fetcher for Offline {
//!     fn fetch(&self, _: &Request) -> Result<Response> {
//!         Err(Error::Network("offline".into()))
//!     }
//!     fn open(&self, _: &Request) -> Result<Stream> {
//!         Err(Error::Network("offline".into()))
//!     }
//! }
//!
//! let argv = vec!["-m".to_string(), "https://example.com/page".to_string()];
//! let mut out = Vec::new();
//! let code = app::run(&argv, &Offline, &mut out);
//! let text = String::from_utf8(out).unwrap();
//!
//! assert_eq!(code, 1);
//! assert!(text.contains(&format!("Build {}", app::BUILD)));
//! assert!(text.contains("ERROR: Unable to download webpage: offline"));
//! ```

use crate::cli::{self, Args};
use crate::error::{Error, Result};
use crate::extractor::{self, Context};
use crate::http::Fetcher;
use crate::model::{Entry, Extracted, Info, Playlist, MAX_PLAYLIST_ENTRIES};
use crate::normalize::{normalize_channel_url, TAB_IDS};
use std::io::Write;

/// Build number printed in the banner; FrostWire's `TellurideBuild` parses it.
/// Telluride 48 was the last Python build. It equals the major version of the
/// crate (`tests/test_output_contract.rs` checks it), which is how crate
/// versions "track build numbers".
///
/// # Examples
///
/// ```
/// assert!(telluride::app::BUILD >= 54);
/// ```
pub const BUILD: u32 = 56;

/// Writes the banner. It must contain a `Build N` line and no `{`.
///
/// FrostWire finds the start of the JSON by looking for the first `{` of
/// stdout, and its `TellurideBuild` reads the number after `Build`, so neither
/// may be disturbed. `year` is the copyright year and `cwd` the directory
/// printed on the `CWD=` line (passed in so the banner is deterministic in tests).
///
/// # Errors
/// Only I/O errors of `out`.
///
/// # Examples
///
/// ```
/// let mut out = Vec::new();
/// telluride::app::welcome(&mut out, 2026, "/tmp").unwrap();
/// let text = String::from_utf8(out).unwrap();
/// assert!(text.contains("Build "));
/// assert!(text.contains("Copyright 2020-2026 FrostWire LLC"));
/// assert!(!text.contains('{'));
/// ```
pub fn welcome<W: Write>(out: &mut W, year: i64, cwd: &str) -> std::io::Result<()> {
    writeln!(out)?;
    writeln!(out, "Telluride Cloud Video Downloader. Build {BUILD}")?;
    writeln!(
        out,
        "Copyright 2020-{year} FrostWire LLC. Licensed under the MIT License."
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

/// The civil (Gregorian, UTC) year of a Unix timestamp, for the banner's copyright line.
///
/// Implemented with calendar arithmetic so the crate needs no date dependency.
///
/// # Examples
///
/// ```
/// use telluride::app::year_of;
///
/// assert_eq!(year_of(0), 1970);
/// assert_eq!(year_of(1_767_225_600), 2026); // 2026-01-01T00:00:00Z
/// ```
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

/// Runs the program and returns the process exit code: `0` on success, `1` after printing
/// an `ERROR: ...` line.
///
/// `argv` is the command line **without** the program name. Everything the
/// program says goes to `out` (stdout in the binary): the banner first, then
/// the JSON or the download progress, then, on failure, the `ERROR:` line.
/// Write errors on `out` are ignored on purpose (a closed pipe must not turn
/// into a panic or change the exit code).
///
/// Modes, from [`cli::Args`]: `--help` prints [`cli::HELP`]; `-p` prints a playlist as
/// JSON; `-m` prints one video as JSON; otherwise the best format is downloaded
/// into the current directory ([`crate::download::download`]), `-a` keeping only audio.
///
/// # Examples
///
/// See the [module documentation](self) for a complete, offline example.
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
            let _ = writeln!(out, "ERROR: {}", crate::util::error_line(&e.to_string()));
            1
        }
    }
}

/// The mode dispatch behind [`run`], with `?` available.
fn run_args<W: Write>(args: &Args, fetcher: &dyn Fetcher, out: &mut W) -> Result<()> {
    if args.help {
        let _ = write!(out, "{}", cli::HELP);
        return Ok(());
    }
    let Some(page_url) = args.page_url.as_deref() else {
        let _ = writeln!(
            out,
            "Please pass a video page URL or \"--help\" for instructions\n\nSupport development: https://www.frostwire.com/give"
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
    let mut info = with_format_headers(extract_video(&ctx, page_url)?);
    if args.meta_only {
        return emit_json(out, &info);
    }
    if info.extractor == "generic" {
        // Redirects can change. Use the original link and leave room for its ID
        // when the filename is trimmed, so each link resumes its own partial file.
        info.id = crate::scrape::sha1_hex(page_url.as_bytes())[..8].to_owned();
        info.title = info.title.chars().take(120).collect();
    }
    crate::download::download(&ctx, &info, args.audio_only, out)
}

/// yt-dlp puts `std_headers`, the page's headers and the format's own in the
/// `http_headers` of **every** format; FrostWire reads them per format. This does the same: each
/// format ends up with [`std_headers`](crate::http::std_headers), then the video's
/// `http_headers`, then its own on top. Applied by the CLI before printing `-m` JSON.
///
/// # Examples
///
/// ```
/// use telluride::{app::with_format_headers, model::{Format, Info}};
///
/// let info = Info {
///     formats: vec![Format::new("a", "https://cdn.example.com/a.mp4", "mp4")],
///     ..Info::default()
/// };
/// let info = with_format_headers(info);
/// assert!(info.formats[0].http_headers.contains_key("User-Agent"));
/// ```
pub fn with_format_headers(mut info: Info) -> Info {
    let base =
        crate::download::transfer::merge_headers(&crate::http::std_headers(), &info.http_headers);
    for f in &mut info.formats {
        f.http_headers = crate::download::transfer::merge_headers(&base, &f.http_headers);
    }
    info.http_headers = base;
    info
}

/// Pretty-prints `value` as one JSON document followed by a newline: FrostWire reads from the
/// first `{` of stdout to the end.
fn emit_json<W: Write, T: serde::Serialize>(out: &mut W, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    writeln!(out, "{text}")?;
    Ok(())
}

/// `-m`: extracts one video, the way the CLI and the JNI library both do.
///
/// A playlist URL yields its first entry's page. After the extractor has
/// answered, the core adds a default `Referer` ([`default_referer`]) and runs the
/// central dead-link check ([`crate::probe::check_info`]): so an extractor never
/// has to validate its own links. Playlists an extractor left *deferred* (see
/// [`DeferredPlaylist`](crate::model::DeferredPlaylist)) are fetched only when a plain
/// file turned out dead.
///
/// # Errors
/// Whatever the extractor returns ([`Error::InvalidUrl`], [`Error::Unsupported`],
/// [`Error::Network`], [`Error::Http`], [`Error::Extractor`], ...), or
/// [`Error::Download`] (`Requested format is not available`) when every link was dead.
///
/// # Examples
///
/// ```no_run
/// use telluride::{app, extractor::Context, http::UreqFetcher, model::MAX_PLAYLIST_ENTRIES};
///
/// let fetcher = UreqFetcher::new(false);
/// let ctx = Context { fetcher: &fetcher, max_entries: MAX_PLAYLIST_ENTRIES };
/// let info = app::extract_video(&ctx, "https://video.example.com/watch?v=ID")?;
/// println!("{}: {} formats", info.title, info.formats.len());
/// # Ok::<(), telluride::Error>(())
/// ```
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
/// the formats are listed everywhere (sorted worst to best, ids made unique).
///
/// Used by [`extract_video`] only when a plain file was found dead: expanding the
/// playlists up front would list the same qualities twice and cost a round trip.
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

/// Gives each format that names no `Referer` the page's URL.
///
/// A browser sends the page it is on as the `Referer` of every media request, and many CDNs refuse
/// (410, 403) what comes without a Referer from their own site (the HLS segments of some adult video websites).
/// A format that names no Referer gets the page's URL, as in the browser. The CDN of one large video website is exempt:
/// its clients are matched on their own headers. A `Referer` set on the video's own
/// `http_headers` also wins (case-insensitively), and nothing is added when the
/// page URL is empty.
///
/// # Examples
///
/// ```
/// use telluride::{app::default_referer, model::{Format, Info}};
///
/// let mut info = Info {
///     extractor_key: "Generic".into(),
///     webpage_url: "https://site.example/watch/1".into(),
///     formats: vec![Format::new("a", "https://cdn.example/a.mp4", "mp4")],
///     ..Info::default()
/// };
/// default_referer(&mut info);
/// assert_eq!(
///     info.formats[0].http_headers.get("Referer").map(String::as_str),
///     Some("https://site.example/watch/1")
/// );
/// ```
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

/// The extractor's answer without the core's checks; a playlist is resolved to its first entry
/// (one level only: a playlist inside a playlist is an error, not a loop).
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

/// `-p`: flat playlist or channel listing, at most `ctx.max_entries` entries (50 for the CLI).
///
/// A bare channel URL of a video website is first pointed at its Videos tab
/// ([`normalize_channel_url`]). If the URL turns out to be a single
/// video the result is a one-entry playlist, so FrostWire's playlist view works for any URL.
/// Channel-tab pseudo entries and empty entries are dropped ([`clean_entries`]).
///
/// # Errors
/// Whatever the extractor returns.
///
/// # Examples
///
/// ```no_run
/// use telluride::{app, extractor::Context, http::UreqFetcher, model::MAX_PLAYLIST_ENTRIES};
///
/// let fetcher = UreqFetcher::new(false);
/// let ctx = Context { fetcher: &fetcher, max_entries: MAX_PLAYLIST_ENTRIES };
/// let list = app::extract_playlist(&ctx, "https://video.example.com/channel/NAME")?;
/// for entry in &list.entries {
///     println!("{} -> {}", entry.title, entry.url);
/// }
/// # Ok::<(), telluride::Error>(())
/// ```
pub fn extract_playlist(ctx: &Context<'_>, page_url: &str) -> Result<Playlist> {
    let normalized = normalize_channel_url(page_url);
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

/// A one-row listing for a URL that is a single video rather than a playlist.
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

/// Cleans a raw playlist: drops channel-tab pseudo entries ([`TAB_IDS`]) and
/// entries with neither id nor URL, fills a missing `webpage_url` from `url`,
/// truncates descriptions to 200 characters (empty ones disappear) and the list to `max`.
///
/// # Examples
///
/// ```
/// use telluride::{app::clean_entries, model::Entry};
///
/// let raw = vec![
///     Entry { id: "videos".into(), url: "https://y/videos".into(), ..Entry::default() }, // a tab
///     Entry { id: "abc".into(), url: "https://y/abc".into(), ..Entry::default() },
///     Entry::default(), // neither id nor url
/// ];
/// let clean = clean_entries(raw, 50);
/// assert_eq!(clean.len(), 1);
/// assert_eq!(clean[0].webpage_url, "https://y/abc");
/// ```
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
