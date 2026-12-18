//! The video website: `-m` for watch/shorts/embed/youtu.be/music URLs and `-p` for channels, playlists,
//! hashtags and searches.
//!
//! Ported from yt-dlp's `extractor/youtube/` (`_video.py`, `_base.py`, `_tab.py`, the EJS
//! challenge solver); the ledger rows in `docs/PORTED.tsv` name the commit each file mirrors.
//! The video website is by far the largest and most volatile extractor, so this page is the map of how
//! the pieces fit.
//!
//! # URLs handled
//!
//! [`ids::classify`] turns a URL into a [`Target`]:
//!
//! | URL | Target | Mode |
//! |---|---|---|
//! | `youtube.com/watch?v=ID`, `/shorts/ID`, `/embed/ID`, `/live/ID`, `/v/ID`, `youtu.be/ID`, `music.youtube.com/watch?v=ID` (also `youtube-nocookie.com`, `youtubekids.com`) | `Video` | `-m` |
//! | `youtube.com/playlist?list=PL...` | `Playlist` | `-p` |
//! | `@handle`, `/channel/UC...`, `/c/name`, `/user/name`, `/name`, `/hashtag/tag` | `Tab` | `-p` |
//! | `youtube.com/results?search_query=...` | `Search` | `-p` |
//!
//! A `watch?v=ID&list=PL...` URL is a **video**: `-m` wants the video (the old `telluride.py`
//! used `noplaylist`); use the `playlist?list=` URL for the playlist.
//!
//! # Module map
//!
//! | Module | Job |
//! |---|---|
//! | [`ids`] | URL shapes, video/playlist/player ids |
//! | [`clients`] | InnerTube client identities and the `player` request |
//! | [`page`] | scraping the watch page: `ytcfg`, visitor data, player URL, `sts` |
//! | [`player`] | parsing player responses; playability problems as yt-dlp-worded errors |
//! | [`challenges`] | solving `n` and `sig` challenges with the embedded solver, plus caches |
//! | [`formats`] | `streamingData` to [`Format`](crate::model::Format)s, ordering |
//! | [`itag`] | the classic itag table (a fallback description of a format id) |
//! | [`jv`] | tolerant JSON readers (the video website's text objects, counts, dates) |
//! | [`tab`] | channels, playlists, hashtags and searches as flat entry lists |
//!
//! # How a video is extracted
//!
//! The video website hands out different stream lists to different *clients* (the apps that talk to its
//! InnerTube API). Most clients now demand a Proof-of-Origin (PO) token that only a real
//! browser can mint, or serve SABR-only streams that cannot be downloaded as plain files. The
//! two that still return ordinary downloadable URLs without a PO token or a login are the ones
//! yt-dlp enables by default, and the ones used here ([`clients::STREAM_CLIENTS`]):
//!
//! * **`visionos`** (Apple Vision Pro app): direct URLs, no `n` challenge, no cipher, no
//!   JavaScript needed. It stays out of bot checks as long as it sends the visitor id that
//!   the watch page issued.
//! * **`tv_samsung`** (Samsung Tizen TV app): direct URLs and the muxed itag 18, but every URL
//!   carries an `n` throttling challenge, so it needs the solver.
//!
//! The *full path* ([`extract_video`] with a cold cache) is:
//!
//! 1. Load the watch page once, and `iframe_api` in parallel. They give the visitor data, the
//!    player script URL, the signature timestamp (`sts`) and the web player response with
//!    `microformat`. As soon as the current player id is known (about 0.2 s) its download
//!    starts, if the solver will need it, overlapping the page and API calls instead of
//!    following them.
//! 2. Call the `player` API as `visionos` and `tv_samsung`, in parallel threads. A client that
//!    fails is dropped; the first error is remembered in case all fail.
//! 3. Collect the challenges of every stream URL ([`formats::collect_challenges`]) and solve
//!    them ([`challenges::solve`]).
//! 4. Describe every stream as a [`Format`](crate::model::Format)
//!    ([`formats::build_formats`]) and assemble the [`Info`] from the
//!    first non-empty value of each field across the responses.
//!
//! If no format came out, `fallback_clients` adds a second round: the embedded player
//! (`web_embedded`) for age gates, and the producer app (`ios_producer` plus embedded) for
//! "made for kids" videos that `visionos` refuses. If still nothing, the playability
//! status of the responses becomes a [`Error::Extractor`]
//! worded like yt-dlp's ([`player::playability_error`]).
//!
//! ## The challenge solver
//!
//! Stream URLs are protected by two puzzles whose solutions live in the obfuscated player
//! script (`base.js`, 2 to 3 MB): the `n` parameter (a throttling check: an unsolved `n`
//! limits the download to a crawl or a 403) and, for ciphered streams, the `s` signature.
//! yt-dlp solves them by running a public-domain bundle, yt-dlp-ejs, over the player in a JS
//! runtime. Telluride embeds the same bundle and runs it in-process, in a sandboxed **QuickJS**
//! runtime ([`crate::js`]) with a memory limit and an execution deadline, on its own thread so
//! a hostile script can neither blow the caller's stack nor outlive the deadline. It never
//! fails extraction: challenges it cannot solve simply stay unanswered and their formats are
//! dropped ([`formats::final_url`] returns `None` for them).
//!
//! Because the solver is the slow part, three caches (all under the OS cache directory, see
//! [`challenges::Cache`]) keep warm runs fast:
//!
//! * **solved answers** per player id: `n` challenge to answer, and for signatures the
//!   index permutation per scrambled length, so a repeat run needs no player at all;
//! * the **preprocessed player** (the solver's own digest of `base.js`, keyed by player id
//!   and solver version), which turns a 2.3 s cold solve into about 0.2 s;
//! * the **session**: the last four `(player id, sts)` pairs and the visitor id the video website
//!   issued, which enable the *fast path*.
//!
//! Without the `js` feature, or when solving fails, the `visionos` formats (which need no
//! solving) still come back, and the cache is a no-op.
//!
//! ## The fast path
//!
//! For repeat runs [`extract_video`] first tries a path of one round trip: the 1.4 MB
//! watch page, the slowest request, is replaced by a `web` player call (for the title and
//! `microformat`), made in parallel with both stream clients, using the `sts`, player id and
//! visitor id remembered from the last full run. It returns `None` (and the full path
//! decides) whenever anything is unusual: a rotated player (the video website answers the stale `sts`
//! with "the page needs to be reloaded"), a missing or failed answer, a live stream, or no
//! formats.
//!
//! ## Formats
//!
//! [`formats::build_formats`] reads `streamingData.formats` (muxed) then `adaptiveFormats`
//! (separate audio and video) of every response; the first client to offer a stream wins
//! (streams are identified by itag, audio track and DRC flag). Live fragments, OTF streams
//! and DRM-protected ones are skipped. Each stream gets codecs from its `mimeType` (the
//! [`itag`] table is the fallback), a `format_note` (quality label, DRC, AI-upscaled, audio
//! track, projection), size estimates, and, for googlevideo `videoplayback` URLs without
//! `ratebypass=yes`, a 10 MiB `http_chunk_size`: one long un-ranged request is throttled to
//! about 32 KB/s, but 10 MiB ranges download at full speed. The list is ordered worst to
//! best like yt-dlp's default sort (`hasvid, quality, res, fps, source, vcodec, acodec,
//! bitrate`), so the last format is the best.
//!
//! `tv_samsung` URLs answer 403 for about 2.5 s after the call that minted them; see
//! the private `drop_unreachable_extras`, which waits for them only when they would be the best
//! format.
//!
//! # Playlists, channels and searches
//!
//! [`tab::extract`] fetches the page, finds `ytInitialData`, and walks the selected tab's JSON
//! for video and playlist renderers instead of mirroring each wrapper path (the video website
//! reshuffles wrappers every few months; renderers change far less). More pages come from
//! continuation tokens (at most 20 extra pages), up to `max_entries`.
//!
//! # Failure modes
//!
//! `[youtube] ID: ...` messages worded like yt-dlp: private, removed or members-only
//! videos, age-restricted videos when the embedded player also refuses, geo blocks (with the
//! VPN hint), "Sign in to confirm you're not a bot" (with the cookies hint, which Telluride
//! cannot honour: it has no login), captcha requirements, rate limiting ("The current
//! session has been rate-limited by the video website for up to an hour"), and live streams (`live
//! streams are not supported`). [`Error::Http`] and
//! [`Error::Network`] cover an unreachable the video website.
//!
//! # What `Info` contains
//!
//! `id`, `title`, `description`, `uploader` (channel name), `duration`, `upload_date`
//! (UTC calendar date), the largest `thumbnail`, `view_count`, `webpage_url`, the formats, and
//! [`default_headers`] as `http_headers`. Playlist entries carry id, title, URL, thumbnail,
//! duration and view count when the renderer shows them.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::{ids::{classify, Target}, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let video = Url::parse("https://youtu.be/dQw4w9WgXcQ?t=42").unwrap();
//! assert_eq!(classify(&video), Some(Target::Video("dQw4w9WgXcQ".into())));
//! assert!(EXTRACTOR.suitable(&video));
//!
//! let channel = Url::parse("https://www.youtube.com/@SomeChannel").unwrap();
//! assert!(matches!(classify(&channel), Some(Target::Tab(_))));
//!
//! assert!(!EXTRACTOR.suitable(&Url::parse("https://vimeo.com/1").unwrap()));
//! ```

pub mod challenges;
pub mod clients;
pub mod formats;
pub mod ids;
pub mod itag;
pub mod jv;
pub mod page;
pub mod player;
pub mod tab;

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, USER_AGENT};
use crate::model::{Extracted, Info};
use crate::url::Url;
use challenges::Cache;
use clients::Client;
use formats::ClientResponse;
use ids::Target;
use serde_json::Value;
use std::collections::BTreeMap;

/// The extractor for the video website's watch, shorts, embed and short-link URLs.
pub struct Youtube;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Youtube = Youtube;

impl Extractor for Youtube {
    fn key(&self) -> &'static str {
        "Youtube"
    }

    fn suitable(&self, url: &Url) -> bool {
        ids::classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match ids::classify(url) {
            Some(Target::Video(id)) => {
                extract_video(ctx.fetcher, &id, &Cache::system()).map(|i| Extracted::Video(Box::new(i)))
            }
            Some(target) => tab::extract(ctx.fetcher, &target, ctx.max_entries).map(Extracted::Playlist),
            None => Err(Error::Unsupported(url.to_string())),
        }
    }
}

/// The headers every media request of a video website stream should carry (a browser User-Agent and
/// navigation headers; googlevideo answers a bare client with 403 more often).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::default_headers;
///
/// let h = default_headers();
/// assert_eq!(h["Sec-Fetch-Mode"], "navigate");
/// assert!(h.contains_key("User-Agent"));
/// ```
pub fn default_headers() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("User-Agent".to_string(), USER_AGENT.to_string()),
        (
            "Accept".to_string(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string(),
        ),
        ("Accept-Language".to_string(), "en-us,en;q=0.5".to_string()),
        ("Sec-Fetch-Mode".to_string(), "navigate".to_string()),
    ])
}

/// Downloads one client's player response; any failure is that client's own.
fn fetch_player(
    fetcher: &dyn Fetcher,
    client: &Client,
    video_id: &str,
    page: &page::WatchPage,
) -> Result<Value> {
    let req = client.player_request(video_id, page.sts, page.visitor_data.as_deref());
    let resp = fetcher.fetch(&req)?;
    player::parse_player_response(&resp.body).map_err(|e| match (&e, resp.status) {
        (Error::Parse(_), s) if s >= 400 => Error::Http {
            status: s,
            url: crate::util::truncate_for_log(&req.url, 120),
        },
        _ => e,
    })
}

/// Calls `clients` in parallel; failed clients are dropped.
fn fetch_clients(
    fetcher: &dyn Fetcher,
    clients: &[Client],
    video_id: &str,
    page: &page::WatchPage,
) -> Vec<(Client, Result<Value>)> {
    std::thread::scope(|s| {
        let handles: Vec<_> = clients
            .iter()
            .map(|c| s.spawn(move || (*c, fetch_player(fetcher, c, video_id, page))))
            .collect();
        handles
            .into_iter()
            .zip(clients)
            .map(|(h, c)| {
                h.join()
                    .unwrap_or_else(|_| (*c, Err(Error::Network("client thread panicked".into()))))
            })
            .collect()
    })
}

/// `-m` for one video id: tries the one-round-trip fast path, then the full path (see the
/// [module docs](self)). `cache` holds the solver's and the session's persistent state; pass
/// [`Cache::disabled`] to keep a run self-contained.
///
/// # Errors
/// [`Error::Extractor`] with yt-dlp's wording for private, removed,
/// age-restricted, members-only, geo-blocked and bot-checked videos and for
/// live streams; [`Error::Network`]/[`Error::Http`] when the video website is
/// unreachable; [`Error::Parse`] when no player response could be read.
pub fn extract_video(fetcher: &dyn Fetcher, video_id: &str, cache: &Cache) -> Result<Info> {
    if let Some(info) = fast_path(fetcher, video_id, cache) {
        return Ok(info);
    }
    full_path(fetcher, video_id, cache)
}

/// Maximum age in seconds of a cached YouTube session (`visitor_data`, `sts`,
/// player URL) before [`extract_video`] declines the fast path and refreshes
/// from the watch page.
///
/// The video website still answers 200 to the player API (and 206 to 1-byte
/// range probes) for a days-old `visitor_data`, while rejecting real media
/// downloads of the minted `visionos` URLs with HTTP 403. Expiring the session
/// after six hours keeps repeat queries fast without wedging downloads on a
/// stale visitor id.
pub const SESSION_TTL_SECS: u64 = 6 * 3600;

/// Current wall-clock time as seconds since the Unix epoch (0 if before epoch).
fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One remembered player build in [`Session`].
struct SessionPlayer {
    /// Eight-hex-digit player id.
    id: String,
    /// Signature timestamp (`sts`) of this build.
    sts: u64,
    /// Validated absolute URL of this player build (preserves `tcl` vs classic).
    url: Option<String>,
}

/// What earlier runs learned: the players seen, newest first, the visitor id
/// the video website issued with the watch page, and when it was saved.
struct Session {
    /// Recent players, newest first, at most four.
    players: Vec<SessionPlayer>,
    /// `VISITOR_DATA` of the last watch page.
    visitor_data: Option<String>,
    /// Unix timestamp (seconds) when this session was stored.
    saved_at: Option<u64>,
}

impl Session {
    /// True when this session carries a recent `saved_at` within [`SESSION_TTL_SECS`].
    /// Legacy sessions without `saved_at` count as expired so they refresh once.
    fn is_fresh(&self, now: u64) -> bool {
        self.saved_at
            .is_some_and(|t| t <= now.saturating_add(300) && now.saturating_sub(t) < SESSION_TTL_SECS)
    }
}

/// Reads the remembered session; any corruption reads as an empty one.
fn load_session(cache: &Cache) -> Session {
    let v = cache.load("session", "youtube").unwrap_or(Value::Null);
    let players = v
        .get("players")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let url = p
                .get("url")
                .and_then(Value::as_str)
                .and_then(page::absolute_youtube_url);
            Some(SessionPlayer {
                id: p.get("id")?.as_str()?.to_string(),
                sts: jv::as_u64(p.get("sts")?)?,
                url,
            })
        })
        .collect();
    Session {
        players,
        visitor_data: v
            .get("visitor_data")
            .and_then(Value::as_str)
            .map(str::to_string),
        saved_at: v.get("saved_at").and_then(jv::as_u64),
    }
}

/// Remembers the page's player (moved to the front, four kept) and visitor id for the fast path.
fn store_session(cache: &Cache, page: &page::WatchPage) {
    let id = page.player_url.as_deref().and_then(ids::player_id);
    let (Some(id), Some(sts)) = (id, page.sts) else {
        return;
    };
    let now = now_epoch_secs();
    let old = load_session(cache);
    let old_fresh = old.is_fresh(now);
    let mut players = vec![SessionPlayer {
        id: id.clone(),
        sts,
        url: page.player_url.clone(),
    }];
    players.extend(old.players.into_iter().filter(|p| p.id != id));
    players.truncate(4);
    let list: Vec<Value> = players
        .iter()
        .map(|p| match &p.url {
            Some(u) => serde_json::json!({"id": p.id, "sts": p.sts, "url": u}),
            None => serde_json::json!({"id": p.id, "sts": p.sts}),
        })
        .collect();
    let visitor = page
        .visitor_data
        .clone()
        .or_else(|| old_fresh.then_some(old.visitor_data).flatten());
    cache.store(
        "session",
        "youtube",
        &serde_json::json!({ "players": list, "visitor_data": visitor, "saved_at": now }),
    );
}

/// The few-round-trip path for repeat runs: the watch page (1.4 MB, the
/// slowest request) is replaced by a `web` player call (title, microformat),
/// in parallel with both stream clients, using the `sts` and player
/// remembered from the last full run. The `n` challenges are solved with that
/// same remembered player, which is the one the `sts` we send names.
///
/// Returns `None` whenever the session is missing or older than
/// [`SESSION_TTL_SECS`], or whenever anything is unusual (a rotated player
/// shows up as a "page needs to be reloaded" answer to the stale `sts`, a
/// missing or failed answer, live, no formats) so [`full_path`] refreshes the
/// session, decides and words errors.
fn fast_path(fetcher: &dyn Fetcher, video_id: &str, cache: &Cache) -> Option<Info> {
    let session = load_session(cache);
    if !session.is_fresh(now_epoch_secs()) {
        return None;
    }
    let visitor_data = session.visitor_data?;
    let player = session.players.into_iter().next()?;
    let player_url = player
        .url
        .unwrap_or_else(|| challenges::player_url_for_sts(&player.id, player.sts));
    let page = page::WatchPage {
        sts: Some(player.sts),
        visitor_data: Some(visitor_data),
        player_url: Some(player_url),
        ..page::WatchPage::default()
    };
    let wanted: Vec<Client> = clients::STREAM_CLIENTS
        .iter()
        .copied()
        .chain([clients::WEB])
        .collect();
    let results = fetch_clients(fetcher, &wanted, video_id, &page);
    let mut responses = Vec::new();
    let mut web = None;
    for (client, result) in results {
        let body = result.ok()?;
        // A stale `sts` ("The page needs to be reloaded") means the player
        // rotated: let the full path relearn it. Any other refusal (a bot
        // check on this video) degrades exactly as the full path would.
        if client == clients::TV_SAMSUNG
            && player::reasons(&body).0.to_ascii_lowercase().contains("reload")
        {
            return None;
        }
        if client == clients::WEB {
            web = Some(body);
        } else {
            responses.push(ClientResponse { client: client.name, body });
        }
    }
    let web = web?;
    web.pointer("/microformat/playerMicroformatRenderer/uploadDate")?;
    if player::is_live_now(&web) || responses.iter().any(|r| player::is_live_now(&r.body)) {
        return None;
    }
    let formats = build(fetcher, cache, &page, None, &responses, None);
    if formats.is_empty() {
        return None;
    }
    let mut sources: Vec<&Value> = vec![&web];
    sources.extend(responses.iter().map(|r| &r.body));
    jv::str_at(&web, "/videoDetails/title")?;
    Some(assemble(video_id, &sources, formats))
}

/// Everything the first round of requests of [`full_path`] produced.
struct FirstRound {
    /// The parsed watch page.
    page: page::WatchPage,
    /// Each stream client's player response (or its failure).
    results: Vec<(Client, Result<Value>)>,
    /// The player script, when it was downloaded in parallel with the page.
    prefetched: Option<String>,
}

/// The watch page and `iframe_api` go out together; the moment the current
/// player id is known (0.2 s) its download starts if the solver will need it,
/// overlapping the page and the API calls instead of following them.
fn first_round(fetcher: &dyn Fetcher, video_id: &str, cache: &Cache) -> Result<FirstRound> {
    let watch_url =
        format!("https://www.youtube.com/watch?v={video_id}&bpctr=9999999999&has_verified=1");
    std::thread::scope(|s| {
        let page_h = s.spawn(|| fetcher.fetch(&page::web_request(&watch_url)));
        let early = challenges::fetch_iframe_player_id(fetcher)
            .filter(|id| challenges::needs_download_for_id(cache, id))
            .map(|id| {
                let url = challenges::player_url_for_id(&id);
                (id, s.spawn(move || challenges::fetch_player(fetcher, &url)))
            });
        let resp = page_h
            .join()
            .unwrap_or_else(|_| Err(Error::Network("page thread panicked".into())))?;
        if resp.status >= 400 && resp.status != 429 {
            return Err(Error::Http { status: resp.status, url: watch_url.clone() });
        }
        let page = page::parse_watch_page(&resp.text());
        let page_id = page.player_url.as_deref().and_then(ids::player_id);
        let page_is_tcl = page.player_url.as_deref().is_some_and(ids::is_tcl_player);
        let early_is_ours = !page_is_tcl
            && early
                .as_ref()
                .is_some_and(|(id, _)| Some(id) == page_id.as_ref());
        let own = (!early_is_ours)
            .then(|| page.player_url.clone())
            .flatten()
            .filter(|u| challenges::needs_player_download(cache, u))
            .map(|u| s.spawn(move || challenges::fetch_player(fetcher, &u)));
        let results = fetch_clients(fetcher, clients::STREAM_CLIENTS, video_id, &page);
        let prefetched = if early_is_ours {
            early.and_then(|(_, h)| h.join().ok().flatten())
        } else {
            own.and_then(|h| h.join().ok().flatten())
        };
        Ok(FirstRound { page, results, prefetched })
    })
}

/// The yt-dlp flow: watch page, then the player API per client.
fn full_path(fetcher: &dyn Fetcher, video_id: &str, cache: &Cache) -> Result<Info> {
    let FirstRound { page, results, prefetched } = first_round(fetcher, video_id, cache)?;
    let mut responses: Vec<ClientResponse> = Vec::new();
    let mut first_error = None;
    for (client, result) in results {
        match result {
            Ok(body) => responses.push(ClientResponse { client: client.name, body }),
            Err(e) => first_error = first_error.or(Some(e)),
        }
    }
    if responses.is_empty() && page.player_response.is_none() {
        return Err(first_error
            .unwrap_or_else(|| Error::Parse("no player response could be fetched".into())));
    }
    if responses.iter().any(|r| player::is_live_now(&r.body))
        || page.player_response.as_ref().is_some_and(player::is_live_now)
    {
        let any = responses.first().map(|r| &r.body).or(page.player_response.as_ref());
        return Err(player::playability_error(video_id, &any.into_iter().collect::<Vec<_>>()));
    }

    let mut formats = build(fetcher, cache, &page, prefetched, &responses, None);
    if formats.is_empty() {
        let fallbacks = fallback_clients(&page, &responses);
        if !fallbacks.is_empty() {
            for (client, result) in fetch_clients(fetcher, &fallbacks, video_id, &page) {
                if let Ok(body) = result {
                    responses.push(ClientResponse { client: client.name, body });
                }
            }
            formats = build(fetcher, cache, &page, None, &responses, None);
        }
    }
    let mut metadata_sources: Vec<&Value> = Vec::new();
    metadata_sources.extend(page.player_response.as_ref());
    metadata_sources.extend(responses.iter().map(|r| &r.body));
    if formats.is_empty() {
        return Err(player::playability_error(video_id, &metadata_sources));
    }
    store_session(cache, &page);
    Ok(assemble(video_id, &metadata_sources, formats))
}

/// Clients worth a second try when the main ones produced no formats:
/// the embedded player for age gates and for plain "Please sign in" requests
/// ([`player::is_gated_community`]), and the producer app (plus embedded)
/// for "made for kids" videos that `visionos` refuses.
fn fallback_clients(page: &page::WatchPage, responses: &[ClientResponse]) -> Vec<Client> {
    let refused = responses.iter().any(|r| {
        matches!(player::status(&r.body), Some("UNPLAYABLE" | "ERROR"))
    });
    if page.made_for_kids && refused {
        clients::KIDS_CLIENTS.to_vec()
    } else if responses
        .iter()
        .any(|r| player::is_age_gated(&r.body) || player::is_gated_community(&r.body))
    {
        clients::AGE_GATE_CLIENTS.to_vec()
    } else {
        Vec::new()
    }
}

/// Solves the challenges of `responses` and builds the format list.
///
/// When `visionos` is paired with another client (`tv_samsung`) and its tail
/// byte answers HTTP 403 (YouTube's GVS PO-token rollout serves only the first
/// ~60 s of `visionos` streams while rejecting the rest with 403), rebuilds
/// the list from the non-`visionos` clients and waits out `tv_samsung`'s brief
/// post-minting warm-up so downloads succeed to EOF.
fn build(
    fetcher: &dyn Fetcher,
    cache: &Cache,
    page: &page::WatchPage,
    prefetched: Option<String>,
    responses: &[ClientResponse],
    duration: Option<f64>,
) -> Vec<crate::model::Format> {
    let needs = formats::collect_challenges(responses);
    let solved = match (&page.player_url, needs.is_empty()) {
        (Some(url), false) => challenges::solve(fetcher, cache, url, prefetched, &needs),
        _ => formats::Solved::default(),
    };
    let built = formats::build_formats(responses, &solved, duration);
    if has_non_visionos(responses) && visionos_tail_forbidden(fetcher, &built) {
        let alt_responses: Vec<ClientResponse> = responses
            .iter()
            .filter(|r| r.client != clients::VISIONOS.name)
            .cloned()
            .collect();
        let alt = formats::build_formats(&alt_responses, &solved, duration);
        if !alt.is_empty() && wait_for_best_stream(fetcher, &alt) {
            return alt;
        }
    }
    drop_unreachable_extras(fetcher, built)
}

/// True when `responses` contains at least one client besides `visionos`.
fn has_non_visionos(responses: &[ClientResponse]) -> bool {
    responses
        .iter()
        .any(|r| r.client != clients::VISIONOS.name)
}

/// Known byte length of `f`: `filesize`, or the URL's `clen` query parameter.
fn content_length(f: &crate::model::Format) -> Option<u64> {
    f.filesize
        .or_else(|| formats::query_value(&f.url, "clen").and_then(|s| s.parse().ok()))
}

/// Probes the final byte of the best `visionos` format; returns `true` only on
/// an explicit HTTP 403. Network errors and 200/206 leave `visionos` intact.
fn visionos_tail_forbidden(fetcher: &dyn Fetcher, formats: &[crate::model::Format]) -> bool {
    let probe = formats
        .iter()
        .filter(|f| {
            formats::query_value(&f.url, "c").as_deref() == Some("VISIONOS")
                && content_length(f).is_some_and(|n| n > 1)
        })
        .max_by_key(|f| (f.has_video(), f.height.unwrap_or(0), content_length(f).unwrap_or(0)));
    let Some(f) = probe else {
        return false;
    };
    let last = content_length(f).unwrap_or(1) - 1;
    let req = crate::http::Request::get(&f.url).header("Range", &format!("bytes={last}-{last}"));
    matches!(fetcher.open(&req), Ok(stream) if stream.status == 403)
}

/// Waits for the best stream in `formats` to become reachable (covering
/// `tv_samsung`'s ~2.5 s post-minting 403 window).
fn wait_for_best_stream(fetcher: &dyn Fetcher, formats: &[crate::model::Format]) -> bool {
    let probe = formats
        .iter()
        .max_by_key(|f| (f.has_video(), f.height.unwrap_or(0), content_length(f).unwrap_or(0)));
    probe.is_some_and(|f| wait_until_reachable(fetcher, &f.url, content_length(f)))
}

/// `tv_samsung` URLs answer 403 for about 2.5 s after the player call that
/// minted them; `visionos` URLs work at once (measured, with and without the
/// client headers). Almost every `tv_samsung` format is a duplicate that
/// `visionos` already supplies and loses the dedupe, so this only matters when
/// `tv_samsung` offers a *taller* video than `visionos` does: the downloader
/// would pick it as "best" and fail instantly. In that case wait for it to
/// come alive, and drop those formats if it never does.
fn drop_unreachable_extras(
    fetcher: &dyn Fetcher,
    formats: Vec<crate::model::Format>,
) -> Vec<crate::model::Format> {
    let is_tv = |f: &crate::model::Format| {
        formats::query_value(&f.url, "c").as_deref() == Some("TVHTML5")
    };
    let other_best = formats
        .iter()
        .filter(|f| f.has_video() && !is_tv(f))
        .filter_map(|f| f.height)
        .max()
        .unwrap_or(0);
    let tallest_extra = formats
        .iter()
        .filter(|f| is_tv(f) && f.has_video() && f.height.unwrap_or(0) > other_best)
        .max_by_key(|f| f.height);
    let Some(probe) = tallest_extra else {
        return formats;
    };
    if wait_until_reachable(fetcher, &probe.url, content_length(probe)) {
        return formats;
    }
    formats
        .into_iter()
        .filter(|f| !(is_tv(f) && f.has_video() && f.height.unwrap_or(0) > other_best))
        .collect()
}

/// Polls `url` with a one-byte `Range` request (the final byte when `len` > 1,
/// else byte 0) for up to ~3 s while it answers 403.
fn wait_until_reachable(fetcher: &dyn Fetcher, url: &str, len: Option<u64>) -> bool {
    let range = match len.filter(|&n| n > 1) {
        Some(n) => format!("bytes={}-{}", n - 1, n - 1),
        None => "bytes=0-0".to_string(),
    };
    for attempt in 0..6 {
        let req = crate::http::Request::get(url).header("Range", &range);
        match fetcher.open(&req) {
            Ok(stream) if matches!(stream.status, 200 | 206) => return true,
            Ok(stream) if stream.status != 403 => return false,
            Err(_) => return false,
            Ok(_) => {}
        }
        if attempt < 5 {
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
    }
    false
}

/// The first non-empty string found at JSON pointer `ptr` in any of `sources`.
fn first_string(sources: &[&Value], ptr: &str) -> Option<String> {
    sources
        .iter()
        .find_map(|v| jv::str_at(v, ptr))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The first count found at JSON pointer `ptr` in any of `sources`.
fn first_count(sources: &[&Value], ptr: &str) -> Option<u64> {
    sources.iter().find_map(|v| jv::u64_at(v, ptr))
}

/// The largest thumbnail among those the responses list.
fn best_thumbnail(sources: &[&Value]) -> Option<String> {
    sources
        .iter()
        .flat_map(|v| {
            [
                "/videoDetails/thumbnail/thumbnails",
                "/microformat/playerMicroformatRenderer/thumbnail/thumbnails",
            ]
            .into_iter()
            .filter_map(move |p| v.pointer(p)?.as_array())
            .flatten()
        })
        .filter_map(|t| {
            let url = t.get("url")?.as_str()?;
            let area = jv::u64_at(t, "/width").unwrap_or(0) * jv::u64_at(t, "/height").unwrap_or(0);
            Some((area, url))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, u)| u.to_string())
}

/// Builds the final [`Info`]: each field comes from the first source that has it (the web
/// response first, whose `microformat` is the richest), with fallbacks between `videoDetails`
/// and `microformat`. `ext` is the container of the best audio-only format.
fn assemble(video_id: &str, sources: &[&Value], formats: Vec<crate::model::Format>) -> Info {
    let mf = "/microformat/playerMicroformatRenderer";
    let title = first_string(sources, "/videoDetails/title")
        .or_else(|| sources.iter().find_map(|v| jv::text_at(v, &format!("{mf}/title"))))
        .unwrap_or_else(|| video_id.to_string());
    let description = first_string(sources, "/videoDetails/shortDescription").or_else(|| {
        sources
            .iter()
            .find_map(|v| jv::text_at(v, &format!("{mf}/description")))
            .filter(|s| !s.is_empty())
    });
    let positive = |ptr: &str| {
        sources
            .iter()
            .find_map(|v| jv::u64_at(v, ptr).filter(|d| *d > 0))
    };
    let duration = positive("/videoDetails/lengthSeconds")
        .or_else(|| positive(&format!("{mf}/lengthSeconds")));
    let upload_date = ["uploadDate", "publishDate"].iter().find_map(|k| {
        sources
            .iter()
            .find_map(|v| jv::str_at(v, &format!("{mf}/{k}")))
            .and_then(jv::iso_to_utc_date)
    });
    let ext = formats
        .iter()
        .rev()
        .find(|f| !f.has_video())
        .or_else(|| formats.last())
        .map_or_else(|| "mp4".to_string(), |f| f.ext.clone());
    Info {
        deferred_playlists: Vec::new(),
        id: video_id.to_string(),
        title,
        ext,
        extractor: "youtube".into(),
        extractor_key: "Youtube".into(),
        webpage_url: format!("https://www.youtube.com/watch?v={video_id}"),
        upload_date,
        thumbnail: best_thumbnail(sources)
            .or_else(|| Some(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"))),
        duration,
        description,
        uploader: first_string(sources, "/videoDetails/author")
            .or_else(|| first_string(sources, &format!("{mf}/ownerChannelName"))),
        view_count: first_count(sources, "/videoDetails/viewCount")
            .or_else(|| first_count(sources, &format!("{mf}/viewCount"))),
        formats,
        http_headers: default_headers(),
    }
}
