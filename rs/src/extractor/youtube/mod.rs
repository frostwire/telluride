//! YouTube: `-m` for watch/shorts/embed/youtu.be/music URLs and `-p` for
//! channels, playlists and searches.
//!
//! Ported from yt-dlp's `extractor/youtube/` (see `PORTED.tsv`). The strategy
//! is the one yt-dlp ships by default:
//!
//! 1. Load the watch page once (visitor data, signature timestamp, player URL,
//!    and the web player response that carries `microformat`).
//! 2. Call the `player` API as the `tv_samsung` and `visionos` clients, which
//!    return direct URLs without a PO token or a login. In parallel, start
//!    downloading the player script if the solver will need it.
//! 3. Solve the `n` (and `sig`) challenges of the URLs with the embedded
//!    QuickJS solver, [`crate::js`], or take the answers from the disk cache.
//! 4. Describe every stream as a [`Format`](crate::model::Format).
//!
//! Without the `js` feature, or when solving fails, the `visionos` formats
//! (which need no solving) still come back.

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

/// The extractor for youtube.com, youtu.be and friends.
pub struct Youtube;

/// Registered automatically by `build.rs`.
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

/// The headers every media request of a YouTube stream should carry.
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

/// `-m` for one video id.
///
/// # Errors
/// [`Error::Extractor`] with yt-dlp's wording for private, removed,
/// age-restricted, members-only, geo-blocked and bot-checked videos and for
/// live streams; [`Error::Network`]/[`Error::Http`] when YouTube is
/// unreachable; [`Error::Parse`] when no player response could be read.
pub fn extract_video(fetcher: &dyn Fetcher, video_id: &str, cache: &Cache) -> Result<Info> {
    let watch_url =
        format!("https://www.youtube.com/watch?v={video_id}&bpctr=9999999999&has_verified=1");
    let resp = fetcher.fetch(&page::web_request(&watch_url))?;
    if resp.status >= 400 && resp.status != 429 {
        return Err(Error::Http { status: resp.status, url: watch_url });
    }
    let page = page::parse_watch_page(&resp.text());

    let want_player = page
        .player_url
        .as_deref()
        .filter(|u| challenges::needs_player_download(cache, u))
        .map(str::to_string);
    let (results, prefetched) = std::thread::scope(|s| {
        let prefetch = want_player
            .as_deref()
            .map(|u| s.spawn(move || challenges::fetch_player(fetcher, u)));
        let results = fetch_clients(fetcher, clients::STREAM_CLIENTS, video_id, &page);
        (results, prefetch.and_then(|h| h.join().ok().flatten()))
    });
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
    Ok(assemble(video_id, &metadata_sources, formats))
}

/// Clients worth a second try when the main ones produced no formats:
/// the embedded player for age gates, and the producer app (plus embedded)
/// for "made for kids" videos that `visionos` refuses.
fn fallback_clients(page: &page::WatchPage, responses: &[ClientResponse]) -> Vec<Client> {
    let refused = responses.iter().any(|r| {
        matches!(player::status(&r.body), Some("UNPLAYABLE" | "ERROR"))
    });
    if page.made_for_kids && refused {
        clients::KIDS_CLIENTS.to_vec()
    } else if responses.iter().any(|r| player::is_age_gated(&r.body)) {
        clients::AGE_GATE_CLIENTS.to_vec()
    } else {
        Vec::new()
    }
}

/// Solves the challenges of `responses` and builds the format list.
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
    formats::build_formats(responses, &solved, duration)
}

fn first_string(sources: &[&Value], ptr: &str) -> Option<String> {
    sources
        .iter()
        .find_map(|v| jv::str_at(v, ptr))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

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
