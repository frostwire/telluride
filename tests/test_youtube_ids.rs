//! YouTube URL shapes, ids, player ids and the itag table.

use telluride::extractor::youtube::ids::{
    classify, extract_id, is_playlist_id, is_youtube_host, player_id, player_variant,
    signature_timestamp, video_id_prefix, Target,
};
use telluride::extractor::youtube::itag::{lookup, ITAGS};
use telluride::extractor::youtube::Youtube;
use telluride::extractor::Extractor;
use telluride::url::Url;

const ID: &str = "jNQXAC9IVRw";

fn target(url: &str) -> Option<Target> {
    classify(&Url::parse(url).unwrap())
}

#[test]
fn test_every_video_url_shape_yields_the_id() {
    for url in [
        "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        "http://youtube.com/watch?v=jNQXAC9IVRw&feature=share",
        "https://youtube.com/watch?feature=share&v=jNQXAC9IVRw&t=10s",
        "https://m.youtube.com/watch?v=jNQXAC9IVRw",
        "https://music.youtube.com/watch?v=jNQXAC9IVRw&si=abc",
        "https://www.youtube.com/watch/?v=jNQXAC9IVRw",
        "https://www.youtube.com/watch_popup?v=jNQXAC9IVRw",
        "https://www.youtube.com/?v=jNQXAC9IVRw",
        "https://www.youtube.com/#!v=jNQXAC9IVRw",
        "https://youtu.be/jNQXAC9IVRw",
        "https://youtu.be/jNQXAC9IVRw?t=5",
        "https://www.youtube.com/embed/jNQXAC9IVRw",
        "https://www.youtube-nocookie.com/embed/jNQXAC9IVRw?rel=0",
        "https://www.youtube.com/shorts/jNQXAC9IVRw",
        "https://www.youtube.com/live/jNQXAC9IVRw",
        "https://www.youtube.com/v/jNQXAC9IVRw",
        "https://www.youtube.com/e/jNQXAC9IVRw",
        "https://www.youtube.com/watch?v=jNQXAC9IVRw&list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
        "https://www.youtubekids.com/watch?v=jNQXAC9IVRw",
        "https://youtube.googleapis.com/v/jNQXAC9IVRw",
    ] {
        assert_eq!(extract_id(url).as_deref(), Some(ID), "{url}");
    }
}

#[test]
fn test_playlist_urls_and_ids() {
    let pl = "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI";
    assert_eq!(
        target(&format!("https://www.youtube.com/playlist?list={pl}")),
        Some(Target::Playlist(pl.into()))
    );
    assert_eq!(
        target(&format!("https://www.youtube.com/watch?list={pl}")),
        Some(Target::Playlist(pl.into()))
    );
    assert_eq!(
        target(&format!(
            "https://www.youtube.com/embed/videoseries?list={pl}"
        )),
        Some(Target::Playlist(pl.into()))
    );
    assert!(is_playlist_id(pl));
    for ok in [
        "WL",
        "LL",
        "LM",
        "RDMM",
        "UUabcdefghijk",
        "OLAK5uy_abcdefghijk",
    ] {
        assert!(is_playlist_id(ok), "{ok}");
    }
    for bad in ["", "PL", "PLshort", "xx0123456789", "PLbad id 0000000"] {
        assert!(!is_playlist_id(bad), "{bad}");
    }
    assert_eq!(target("https://www.youtube.com/playlist?list=nope"), None);
    assert_eq!(target("https://www.youtube.com/playlist"), None);
}

#[test]
fn test_channel_and_tab_urls() {
    for url in [
        "https://www.youtube.com/@jawed",
        "https://www.youtube.com/@jawed/videos",
        "https://www.youtube.com/@jawed/shorts?view=0",
        "https://www.youtube.com/channel/UC4QobU6STFB0P71PMvOGN5A/streams",
        "https://www.youtube.com/c/jawed",
        "https://www.youtube.com/user/jawed/videos",
        "https://www.youtube.com/jawed",
        "https://www.youtube.com/hashtag/frostwire",
        "https://m.youtube.com/@jawed",
    ] {
        match target(url) {
            Some(Target::Tab(u)) => assert!(u.starts_with("https://www.youtube.com/"), "{u}"),
            other => panic!("{url} -> {other:?}"),
        }
    }
}

#[test]
fn test_search_urls() {
    assert_eq!(
        target("https://www.youtube.com/results?search_query=frost+wire"),
        Some(Target::Search("frost wire".into()))
    );
    assert_eq!(
        target("https://www.youtube.com/results?search_query="),
        None
    );
    assert_eq!(target("https://www.youtube.com/results"), None);
}

#[test]
fn test_urls_that_are_not_ours_or_have_no_id() {
    for url in [
        "https://example.com/watch?v=jNQXAC9IVRw",
        "https://notyoutube.com/watch?v=jNQXAC9IVRw",
        "https://youtube.com.evil.example/watch?v=jNQXAC9IVRw",
        "https://www.youtube.com/watch",
        "https://www.youtube.com/watch?v=short",
        "https://www.youtube.com/watch?v=has spaces here",
        "https://www.youtube.com/feed/subscriptions",
        "https://www.youtube.com/embed/",
        "https://youtu.be/",
        "https://youtu.be/x",
        "https://www.youtube.com/s/player/b485e332/base.js",
    ] {
        assert_eq!(target(url), None, "{url}");
    }
    assert_eq!(extract_id("not a url"), None);
    assert_eq!(extract_id("https://www.youtube.com/@jawed"), None);
}

#[test]
fn test_suitable_matches_only_youtube() {
    let y = Youtube;
    assert!(y.suitable(&Url::parse("https://youtu.be/jNQXAC9IVRw").unwrap()));
    assert!(y.suitable(&Url::parse("https://www.youtube.com/@jawed").unwrap()));
    assert!(!y.suitable(&Url::parse("https://vimeo.com/123").unwrap()));
    assert!(!y.suitable(&Url::parse("https://example.invalid/x").unwrap()));
    assert_eq!(y.key(), "Youtube");
}

#[test]
fn test_host_detection() {
    for ok in [
        "https://youtube.com/",
        "https://www.youtube.com/",
        "https://music.youtube.com/",
        "https://youtu.be/x",
    ] {
        assert!(is_youtube_host(&Url::parse(ok).unwrap()), "{ok}");
    }
    assert!(!is_youtube_host(
        &Url::parse("https://fakeyoutube.com/").unwrap()
    ));
}

#[test]
fn test_video_id_prefix_needs_eleven_id_characters() {
    assert_eq!(video_id_prefix("jNQXAC9IVRw").as_deref(), Some(ID));
    assert_eq!(video_id_prefix("jNQXAC9IVRwEXTRA").as_deref(), Some(ID));
    assert_eq!(video_id_prefix("jNQXAC9IVR"), None);
    assert_eq!(video_id_prefix("jNQXAC9IVR!"), None);
    assert_eq!(video_id_prefix("日本語日本語日本語日本語"), None);
    assert_eq!(video_id_prefix(""), None);
}

#[test]
fn test_player_id_and_variant_parsing() {
    let u = "https://www.youtube.com/s/player/b485e332/player_es6.vflset/en_US/base.js";
    assert_eq!(player_id(u).as_deref(), Some("b485e332"));
    assert_eq!(
        player_variant(u).as_deref(),
        Some("player_es6.vflset/en_US/base.js")
    );
    assert_eq!(
        player_id("/s/player/0123456789abcdef/tv-player-ias.vflset/tv-player-ias.js").as_deref(),
        Some("0123456789abcdef")
    );
    assert_eq!(
        player_variant("/s/player/b485e332/player_ias.vflset/en_US/base.js?x=1#y").as_deref(),
        Some("player_ias.vflset/en_US/base.js")
    );
    for bad in [
        "",
        "https://www.youtube.com/s/player/",
        "https://www.youtube.com/s/player/xyz/base.js",
        "https://www.youtube.com/s/player/abc/base.js",
        "https://www.youtube.com/s/player/b485e332",
        "https://www.youtube.com/iframe_api",
    ] {
        assert_eq!(player_id(bad), None, "{bad}");
    }
    assert_eq!(
        player_variant("https://www.youtube.com/s/player/b485e332/"),
        None
    );
}

#[test]
fn test_signature_timestamp_is_read_from_the_player() {
    assert_eq!(
        signature_timestamp("a,signatureTimestamp:20779,b"),
        Some(20779)
    );
    assert_eq!(signature_timestamp("x={sts : 19999}"), Some(19999));
    // eight digits: the `tcl` player builds declare 20789001 where the classic ones declare 20789
    assert_eq!(
        signature_timestamp("a,signatureTimestamp:20789001,b"),
        Some(20789001)
    );
    assert_eq!(signature_timestamp("signatureTimestamp:123"), None);
    assert_eq!(signature_timestamp(""), None);
}

#[test]
fn test_itag_table_is_consistent() {
    assert!(ITAGS.len() > 60);
    let mut seen = std::collections::BTreeSet::new();
    for i in ITAGS {
        assert!(seen.insert(i.itag), "duplicate itag {}", i.itag);
        assert!(
            i.vcodec != "none" || i.acodec != "none",
            "itag {} has no stream",
            i.itag
        );
        assert!(!i.ext.is_empty());
    }
}

#[test]
fn test_well_known_itags() {
    let i18 = lookup(18).unwrap();
    assert!(i18.is_muxed());
    assert_eq!((i18.ext, i18.height), ("mp4", Some(360)));
    let i22 = lookup(22).unwrap();
    assert_eq!((i22.ext, i22.height), ("mp4", Some(720)));
    let i140 = lookup(140).unwrap();
    assert_eq!(
        (i140.ext, i140.vcodec, i140.acodec),
        ("m4a", "none", "mp4a.40.2")
    );
    assert_eq!(i140.abr, Some(128));
    let i251 = lookup(251).unwrap();
    assert_eq!((i251.ext, i251.acodec), ("webm", "opus"));
    let i137 = lookup(137).unwrap();
    assert!(!i137.is_muxed());
    assert_eq!(i137.height, Some(1080));
    let i303 = lookup(303).unwrap();
    assert_eq!(
        (i303.vcodec, i303.fps, i303.height),
        ("vp9", Some(60), Some(1080))
    );
    assert_eq!(lookup(399).unwrap().vcodec, "av01");
    assert!(lookup(0).is_none());
    assert!(lookup(99999).is_none());
}
