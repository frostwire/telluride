//! Format selection: `bestvideo*+bestaudio/best` and `bestaudio/best`.

use telluride::download::select::{choose, choose_audio, merge_ext, protocol_of, Plan, Protocol};
use telluride::model::{Format, Info};

fn fmt(id: &str, ext: &str, vcodec: &str, acodec: &str) -> Format {
    Format {
        vcodec: vcodec.into(),
        acodec: acodec.into(),
        url: format!("https://cdn.example.com/{id}.{ext}"),
        ..Format::new(id, format!("https://cdn.example.com/{id}.{ext}"), ext)
    }
}

fn info(formats: Vec<Format>) -> Info {
    Info {
        id: "abc".into(),
        title: "T".into(),
        formats,
        ..Info::default()
    }
}

fn ids(plan: &Plan) -> Vec<String> {
    match plan {
        Plan::Single(f) => vec![f.format_id.clone()],
        Plan::Merge { video, audio, .. } => vec![video.format_id.clone(), audio.format_id.clone()],
    }
}

#[test]
fn test_merge_ext_matches_yt_dlp_get_compatible_ext() {
    // Expected values come from yt_dlp.utils.get_compatible_ext.
    let cases = [
        ("avc1.640028", "mp4", "mp4a.40.2", "m4a", "mp4"),
        ("vp9", "webm", "opus", "webm", "webm"),
        ("vp09.00.40.08", "webm", "opus", "webm", "webm"),
        ("av01.0.08M.08", "mp4", "opus", "webm", "webm"),
        ("av01.0.08M.08", "mp4", "mp4a.40.2", "m4a", "mp4"),
        ("vp9", "webm", "mp4a.40.2", "m4a", "mkv"),
        ("avc1.64001F", "mp4", "opus", "webm", "mkv"),
        ("unknown", "mp4", "unknown", "m4a", "mp4"),
        ("unknown", "webm", "unknown", "webm", "webm"),
        ("unknown", "mp4", "unknown", "webm", "mkv"),
        ("unknown", "mkv", "unknown", "m4a", "mkv"),
        ("hevc", "mp4", "ac-4", "mp4", "mp4"),
        ("h264", "mov", "aac", "mp3", "mov"),
        ("unknown", "flv", "unknown", "mp3", "mkv"),
        ("unknown", "mp4", "unknown", "mp4", "mp4"),
    ];
    for (vc, ve, ac, ae, want) in cases {
        let v = fmt("v", ve, vc, "none");
        let a = fmt("a", ae, "none", ac);
        assert_eq!(merge_ext(&v, &a), want, "{vc}/{ve} + {ac}/{ae}");
    }
}

#[test]
fn test_default_prefers_best_video_plus_best_audio() {
    let i = info(vec![
        fmt("18", "mp4", "avc1.42001E", "mp4a.40.2"),
        fmt("136", "mp4", "avc1.4d401f", "none"),
        fmt("137", "mp4", "avc1.640028", "none"),
        fmt("139", "m4a", "none", "mp4a.40.5"),
        fmt("140", "m4a", "none", "mp4a.40.2"),
    ]);
    let plan = choose(&i, true).unwrap();
    assert_eq!(ids(&plan), ["137", "140"]);
    assert!(matches!(&plan, Plan::Merge { ext, .. } if ext == "mp4"));
}

#[test]
fn test_webm_streams_merge_into_webm() {
    let i = info(vec![
        fmt("247", "webm", "vp9", "none"),
        fmt("251", "webm", "none", "opus"),
    ]);
    assert!(matches!(choose(&i, true), Some(Plan::Merge { ext, .. }) if ext == "webm"));
}

#[test]
fn test_without_ffmpeg_the_best_muxed_format_is_used() {
    let i = info(vec![
        fmt("18", "mp4", "avc1", "mp4a"),
        fmt("22", "mp4", "avc1", "mp4a"),
        fmt("137", "mp4", "avc1", "none"),
        fmt("140", "m4a", "none", "mp4a"),
    ]);
    assert_eq!(ids(&choose(&i, false).unwrap()), ["22"]);
}

#[test]
fn test_muxed_only_site_picks_the_last_muxed_format() {
    let mut sd = fmt("sd", "mp4", "avc1", "mp4a");
    sd.height = Some(360);
    let mut hd = fmt("hd", "mp4", "avc1", "mp4a");
    hd.height = Some(1080);
    let i = info(vec![sd, hd]);
    assert_eq!(ids(&choose(&i, true).unwrap()), ["hd"]);
}

#[test]
fn test_incomplete_formats_fall_back_to_the_best_one() {
    let audio_only = info(vec![fmt("a1", "mp3", "none", "mp3")]);
    assert_eq!(ids(&choose(&audio_only, true).unwrap()), ["a1"]);
    let video_only = info(vec![fmt("v1", "mp4", "avc1", "none")]);
    assert_eq!(ids(&choose(&video_only, true).unwrap()), ["v1"]);
}

#[test]
fn test_unsupported_protocols_are_never_selected() {
    let mut rtmp = fmt("rtmp", "mp4", "avc1", "mp4a");
    rtmp.protocol = Some("rtmp".into());
    let mut sb = fmt("sb", "mhtml", "none", "none");
    sb.protocol = Some("mhtml".into());
    let good = fmt("good", "mp4", "avc1", "mp4a");
    let plan = choose(&info(vec![good, rtmp.clone(), sb.clone()]), true).unwrap();
    assert_eq!(ids(&plan), ["good"]);
    assert!(choose(&info(vec![rtmp, sb]), true).is_none());
    assert!(choose(&info(vec![]), true).is_none());
}

#[test]
fn test_hls_and_dash_formats_are_candidates() {
    let mut hls = fmt("hls-720", "mp4", "avc1", "mp4a");
    hls.protocol = Some("m3u8_native".into());
    hls.height = Some(720);
    assert_eq!(ids(&choose(&info(vec![hls]), true).unwrap()), ["hls-720"]);
}

#[test]
fn test_best_is_decided_by_the_format_sorter_not_by_list_order() {
    let mut low = fmt("low", "mp4", "avc1", "mp4a");
    low.height = Some(360);
    let mut high = fmt("high", "mp4", "avc1", "mp4a");
    high.height = Some(1080);
    let plan = choose(&info(vec![high.clone(), low.clone()]), true).unwrap();
    assert_eq!(ids(&plan), ["high"]);
    let plan = choose(&info(vec![low, high]), true).unwrap();
    assert_eq!(ids(&plan), ["high"]);
}

#[test]
fn test_audio_mode_prefers_audio_only_streams() {
    let i = info(vec![
        fmt("18", "mp4", "avc1", "mp4a"),
        fmt("139", "m4a", "none", "mp4a.40.5"),
        fmt("140", "m4a", "none", "mp4a.40.2"),
        fmt("137", "mp4", "avc1", "none"),
    ]);
    assert_eq!(choose_audio(&i).unwrap().format_id, "140");
    let muxed = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    assert_eq!(choose_audio(&muxed).unwrap().format_id, "18");
    assert!(choose_audio(&info(vec![])).is_none());
}

#[test]
fn test_protocol_classification() {
    let mut f = fmt("x", "mp4", "avc1", "mp4a");
    assert_eq!(protocol_of(&f), Protocol::Http);
    f.protocol = Some("https".into());
    assert_eq!(protocol_of(&f), Protocol::Http);
    f.protocol = Some("m3u8".into());
    assert_eq!(protocol_of(&f), Protocol::Hls);
    f.protocol = None;
    f.url = "https://x/master.m3u8?token=1".into();
    assert_eq!(protocol_of(&f), Protocol::Hls);
    f.url = "https://x/manifest.mpd".into();
    assert_eq!(protocol_of(&f), Protocol::Dash);
    f.url = "https://x/a.mp4".into();
    f.protocol = Some("rtmp".into());
    assert_eq!(protocol_of(&f), Protocol::Other);
    assert!(!Protocol::Other.is_supported() && Protocol::Http.is_supported());
}
