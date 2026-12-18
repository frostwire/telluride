//! Live YouTube smoke tests. Not part of CI: run with
//! `cargo test --test test_youtube_live -- --ignored --test-threads=1`.
//! They need the network, may fail when YouTube rate-limits the machine
//! ("Sign in to confirm you're not a bot"), and exist to catch breakage the
//! recorded fixtures cannot (a player rotation, a renderer change).

use telluride::app::{extract_playlist, extract_video};
use telluride::extractor::youtube::challenges::Cache;
use telluride::extractor::Context;
use telluride::http::{Fetcher, Request, UreqFetcher};

fn ctx(f: &UreqFetcher) -> Context<'_> {
    Context {
        fetcher: f,
        max_entries: 50,
    }
}

/// Fetches the first 100 bytes of a media URL and expects them.
fn assert_downloadable(f: &UreqFetcher, url: &str) {
    let req = Request::get(url).header("Range", "bytes=0-99");
    let resp = f.fetch(&req).expect("media request");
    assert!(
        matches!(resp.status, 200 | 206),
        "HTTP {} for {url}",
        resp.status
    );
    assert_eq!(resp.body.len(), 100, "{url}");
}

#[test]
#[ignore = "live network"]
fn test_live_watch_url_gives_downloadable_formats() {
    let f = UreqFetcher::new(false);
    let info =
        extract_video(&ctx(&f), "https://www.youtube.com/watch?v=jNQXAC9IVRw").expect("extracts");
    assert_eq!(info.id, "jNQXAC9IVRw");
    assert_eq!(info.title, "Me at the zoo");
    assert_eq!(info.upload_date.as_deref(), Some("20050424"));
    assert_eq!(info.duration, Some(19));
    assert!(info.formats.len() >= 8, "{} formats", info.formats.len());
    // Every direct URL must serve bytes: this is what proves the n challenge
    // was solved (a wrong n is a 403) and that visionos URLs need nothing.
    for fmt in &info.formats {
        assert_downloadable(&f, &fmt.url);
    }
}

#[test]
#[ignore = "live network"]
fn test_live_every_video_url_shape_extracts() {
    let f = UreqFetcher::new(false);
    for url in [
        "https://youtu.be/jNQXAC9IVRw",
        "https://www.youtube.com/embed/jNQXAC9IVRw",
        "https://www.youtube.com/shorts/jNQXAC9IVRw",
        "https://music.youtube.com/watch?v=jNQXAC9IVRw",
        "https://m.youtube.com/watch?v=jNQXAC9IVRw&list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
    ] {
        let info = extract_video(&ctx(&f), url).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(info.id, "jNQXAC9IVRw", "{url}");
        assert!(!info.formats.is_empty(), "{url}");
    }
}

#[test]
#[ignore = "live network"]
fn test_live_cold_cache_solves_with_the_real_current_player() {
    let f = UreqFetcher::new(false);
    let dir = std::env::temp_dir().join(format!("telluride-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = Cache::at(&dir);
    let started = std::time::Instant::now();
    let info =
        telluride::extractor::youtube::extract_video(&f, "jNQXAC9IVRw", &cache).expect("cold");
    let cold = started.elapsed();
    let started = std::time::Instant::now();
    let again =
        telluride::extractor::youtube::extract_video(&f, "jNQXAC9IVRw", &cache).expect("warm");
    eprintln!(
        "cold {cold:?}, warm {:?}, {} formats",
        started.elapsed(),
        info.formats.len()
    );
    assert_eq!(info.formats.len(), again.formats.len());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore = "live network"]
fn test_live_unavailable_video_is_a_typed_error() {
    let f = UreqFetcher::new(false);
    let e = extract_video(&ctx(&f), "https://www.youtube.com/watch?v=aaaaaaaaaaa").unwrap_err();
    assert_eq!(
        e.to_string(),
        "[youtube] aaaaaaaaaaa: This video is unavailable"
    );
}

#[test]
#[ignore = "live network"]
fn test_live_age_restricted_video_is_a_typed_error() {
    let f = UreqFetcher::new(false);
    let e = extract_video(&ctx(&f), "https://www.youtube.com/watch?v=HtVdAasjOgU").unwrap_err();
    assert!(e.to_string().contains("Sign in to confirm your age"), "{e}");
}

#[test]
#[ignore = "live network"]
fn test_live_channel_tabs_return_entries() {
    let f = UreqFetcher::new(false);
    for url in [
        "https://www.youtube.com/@MrBeast",
        "https://www.youtube.com/@MrBeast/videos",
        "https://www.youtube.com/@MrBeast/shorts",
        "https://www.youtube.com/channel/UCX6OQ3DkcsbYNE6H8uQQuVA/videos",
    ] {
        let p = extract_playlist(&ctx(&f), url).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(p.entries.len(), 50, "{url}");
        assert!(
            p.entries
                .iter()
                .all(|e| e.id.len() == 11 && !e.title.is_empty()),
            "{url}"
        );
    }
}

#[test]
#[ignore = "live network"]
fn test_live_playlist_and_search_return_entries() {
    let f = UreqFetcher::new(false);
    let p = extract_playlist(
        &ctx(&f),
        "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
    )
    .unwrap();
    assert_eq!(p.entries.len(), 50);
    let p = extract_playlist(
        &ctx(&f),
        "https://www.youtube.com/results?search_query=frostwire",
    )
    .unwrap();
    assert_eq!(p.entries.len(), 50);
}

/// The first 64 KiB, with `Range` and the format's own headers, of every
/// stream the default selection (`bestvideo*+bestaudio/best`) would download.
fn assert_default_selection_downloads(url: &str) {
    use telluride::download::select::{choose, Plan};
    let f = UreqFetcher::new(false);
    let info = extract_video(&ctx(&f), url).unwrap_or_else(|e| panic!("{url}: {e}"));
    let streams = match choose(&info, true).expect("a plan") {
        Plan::Single(s) => vec![*s],
        Plan::Merge { video, audio, .. } => vec![*video, *audio],
    };
    for s in streams {
        let mut req = Request::get(&s.url).header("Range", "bytes=0-65535");
        for (k, v) in &s.http_headers {
            req = req.header(k, v);
        }
        let resp = f.fetch(&req).expect("media request");
        assert!(
            matches!(resp.status, 200 | 206),
            "{url}: format {} HTTP {}",
            s.format_id,
            resp.status
        );
        assert_eq!(resp.body.len(), 65536, "{url}: format {}", s.format_id);
        // Also check the final byte when filesize is known: YouTube's GVS
        // PO-token rollout answers 206 for the first ~60 s and 403 past it.
        if let Some(size) = s.filesize.filter(|&n| n > 65536) {
            let last = size - 1;
            let mut tail = Request::get(&s.url).header("Range", &format!("bytes={last}-{last}"));
            for (k, v) in &s.http_headers {
                tail = tail.header(k, v);
            }
            let resp = f.fetch(&tail).expect("tail media request");
            assert!(
                matches!(resp.status, 200 | 206),
                "{url}: format {} tail byte HTTP {}",
                s.format_id,
                resp.status
            );
            assert_eq!(resp.body.len(), 1, "{url}: format {} tail", s.format_id);
        }
    }
}

#[test]
#[ignore = "live network"]
fn test_live_default_selection_downloads_for_three_videos_cold_and_warm() {
    let dir = std::env::temp_dir().join(format!("telluride-live-sel-{}", std::process::id()));
    std::env::set_var("TELLURIDE_CACHE_DIR", &dir);
    let _ = std::fs::remove_dir_all(&dir);
    for pass in ["cold", "warm"] {
        for id in ["jNQXAC9IVRw", "dQw4w9WgXcQ", "9bZkp7q19f0"] {
            eprintln!("{pass} {id}");
            assert_default_selection_downloads(&format!("https://www.youtube.com/watch?v={id}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
