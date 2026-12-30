//! The downloader end to end over a `MockFetcher`: single files, ffmpeg merge,
//! missing and failing ffmpeg (audio-only mode is in `test_download_audio`). Tests that need a real ffmpeg
//! are skipped (not failed) when none is installed.

mod common;
use common::{find_ffmpeg, fixture_bytes, MockFetcher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telluride::container::{demux, Family, TrackKind};
use telluride::download::transfer::TransferConfig;
use telluride::download::{download_with, Config};
use telluride::error::Error;
use telluride::extractor::Context;
use telluride::model::{Format, Info};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-flow-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path) -> Config {
    Config {
        dir: dir.to_path_buf(),
        transfer: TransferConfig {
            retries: 1,
            backoff: std::time::Duration::ZERO,
            progress_interval: std::time::Duration::ZERO,
        },
        skip_unavailable_fragments: true,
    }
}

fn fmt(id: &str, ext: &str, vcodec: &str, acodec: &str) -> Format {
    let url = format!("https://cdn.example.com/{id}.{ext}");
    Format {
        vcodec: vcodec.into(),
        acodec: acodec.into(),
        ..Format::new(id, url, ext)
    }
}

fn info(formats: Vec<Format>) -> Info {
    Info {
        id: "vid42".into(),
        title: "My: Movie?".into(),
        formats,
        ..Info::default()
    }
}

fn run(
    fetcher: &MockFetcher,
    info: &Info,
    audio_only: bool,
    cfg: &Config,
) -> (Result<(), Error>, String) {
    let ctx = Context {
        fetcher,
        max_entries: 50,
    };
    let mut out = Vec::new();
    let r = download_with(&ctx, info, audio_only, &mut out, cfg);
    (r, String::from_utf8(out).unwrap())
}

/// Makes a tiny test video-only mp4 and audio-only m4a with ffmpeg itself.
fn media(ffmpeg: &Path, dir: &Path) -> (Vec<u8>, Vec<u8>) {
    let v = dir.join("gen-v.mp4");
    let a = dir.join("gen-a.m4a");
    let ok = |args: &[&str]| {
        Command::new(ffmpeg)
            .args(["-y", "-loglevel", "error"])
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(ok(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=duration=1:size=64x64:rate=10",
        "-c:v",
        "mpeg4",
        v.to_str().unwrap()
    ]));
    assert!(ok(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
        "-c:a",
        "aac",
        a.to_str().unwrap()
    ]));
    (std::fs::read(v).unwrap(), std::fs::read(a).unwrap())
}

/// Stream kinds ffmpeg reports for `file`, from `ffmpeg -i` (stderr).
fn probe(ffmpeg: &Path, file: &Path) -> String {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

macro_rules! need_ffmpeg {
    () => {
        match find_ffmpeg() {
            Some(p) => p,
            None => {
                eprintln!("skipped: ffmpeg is not installed");
                return;
            }
        }
    };
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn test_muxed_file_is_saved_under_the_yt_dlp_name() {
    let dir = scratch("single");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        200,
        "video/mp4",
        b"MP4DATA".to_vec(),
    );
    let (r, log) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(
        std::fs::read(dir.join("My_-_Movie-[vid42].mp4")).unwrap(),
        b"MP4DATA"
    );
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp4"]);
    // nothing here needs ffmpeg, so nothing warns about it
    assert!(!log.contains("WARNING"), "{log}");
    assert!(log.contains("[download] Destination: "));
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_video_and_audio_are_merged_into_one_file() {
    let ffmpeg = need_ffmpeg!();
    let dir = scratch("merge");
    let (v, a) = media(&ffmpeg, &dir);
    for g in ["gen-v.mp4", "gen-a.m4a"] {
        std::fs::remove_file(dir.join(g)).unwrap();
    }
    let i = info(vec![
        fmt("137", "mp4", "mpeg4", "none"),
        fmt("140", "m4a", "none", "aac"),
    ]);
    let f = MockFetcher::new()
        .route("https://cdn.example.com/137.mp4", 200, "video/mp4", v)
        .route("https://cdn.example.com/140.m4a", 200, "audio/mp4", a);
    let (r, log) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(
        names(&dir),
        ["My_-_Movie-[vid42].mp4"],
        "halves are deleted"
    );
    let info_text = probe(&ffmpeg, &dir.join("My_-_Movie-[vid42].mp4"));
    assert!(
        info_text.contains("Video:") && info_text.contains("Audio:"),
        "{info_text}"
    );
    let dests: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("[download] Destination: "))
        .collect();
    assert_eq!(dests.len(), 2, "{log}");
    assert!(dests[0].ends_with("My_-_Movie-[vid42].f137.mp4"));
    assert!(dests[1].ends_with("My_-_Movie-[vid42].f140.m4a"));
    assert!(log.contains("[Merger] Merging formats into \"My_-_Movie-[vid42].mp4\""));
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_failed_merge_keeps_the_halves_and_leaves_no_temp_file() {
    let dir = scratch("badmerge");
    let i = info(vec![
        fmt("137", "mp4", "mpeg4", "none"),
        fmt("140", "m4a", "none", "aac"),
    ]);
    let f = MockFetcher::new()
        .route(
            "https://cdn.example.com/137.mp4",
            200,
            "video/mp4",
            b"not a video".to_vec(),
        )
        .route(
            "https://cdn.example.com/140.m4a",
            200,
            "audio/mp4",
            b"not audio".to_vec(),
        );
    let (r, _) = run(&f, &i, false, &config(&dir));
    let e = r.unwrap_err();
    assert!(matches!(e, Error::Postprocessing(_)), "{e}");
    assert_eq!(
        names(&dir),
        ["My_-_Movie-[vid42].f137.mp4", "My_-_Movie-[vid42].f140.m4a"]
    );
}

#[test]
fn test_no_downloadable_format_is_reported_like_yt_dlp() {
    let dir = scratch("noformat");
    let mut hls = fmt("rtmp", "mp4", "avc1", "mp4a");
    hls.protocol = Some("rtmp".into());
    let modes: &[bool] = &[false, true];
    for &audio_only in modes {
        let (r, _) = run(
            &MockFetcher::new(),
            &info(vec![hls.clone()]),
            audio_only,
            &config(&dir),
        );
        assert_eq!(
            r.unwrap_err().to_string(),
            "Requested format is not available"
        );
    }
}

#[test]
fn test_refused_media_is_an_error_with_the_status() {
    let dir = scratch("refused");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        403,
        "text/plain",
        b"no".to_vec(),
    );
    let (r, _) = run(&f, &i, false, &config(&dir));
    assert_eq!(
        r.unwrap_err().to_string(),
        "unable to download video data: HTTP Error 403: Forbidden"
    );
    assert!(names(&dir).is_empty());
}

#[test]
fn test_a_web_page_is_not_saved_as_a_video() {
    let dir = scratch("sniff-page");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        200,
        "text/html; charset=utf-8",
        b"<!DOCTYPE html><html><body>Please log in</body></html>".to_vec(),
    );
    let (r, _) = run(&f, &i, false, &config(&dir));
    let message = r.unwrap_err().to_string();
    assert!(message.contains("web page, not a video"), "{message}");
    let saved: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert!(
        saved.iter().all(|e| e.metadata().unwrap().len() == 0
            || !e.file_name().to_string_lossy().contains(".mp4")),
        "{saved:?}"
    );
}

/// A direct link that serves an HLS playlist (KVS sites redirect `get_file/...mp4/` to one) is
/// downloaded as HLS: the file holds the segments, never the 982-byte playlist.
#[test]
fn test_a_playlist_served_as_a_file_is_downloaded_as_hls() {
    let dir = scratch("sniff-playlist");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nseg0.ts\n#EXTINF:1,\nseg1.ts\n#EXT-X-ENDLIST\n";
    let f = MockFetcher::new()
        .route(
            "https://cdn.example.com/18.mp4",
            200,
            "application/vnd.apple.mpegurl",
            playlist.as_bytes().to_vec(),
        )
        .route(
            "https://cdn.example.com/seg0.ts",
            200,
            "video/mp2t",
            b"AAAA".to_vec(),
        )
        .route(
            "https://cdn.example.com/seg1.ts",
            200,
            "video/mp2t",
            b"BBBB".to_vec(),
        );
    let (r, _) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().ends_with(".mp4"))
        .expect("an .mp4 was written");
    assert_eq!(std::fs::read(file.path()).unwrap(), b"AAAABBBB");
}

// ---- merging without ffmpeg (pure Rust) --------------------------------------

/// Tracks of a downloaded file as `(family, kinds)`.
fn tracks_of(path: &Path) -> (Family, Vec<TrackKind>) {
    let mut f = std::fs::File::open(path).unwrap();
    let (family, tracks) = demux(&mut f).unwrap();
    (family, tracks.iter().map(|t| t.meta.kind).collect())
}

fn merge_site(video: (&str, &str), audio: (&str, &str)) -> MockFetcher {
    MockFetcher::new()
        .route(
            &format!("https://cdn.example.com/{}", video.0),
            200,
            "video/mp4",
            fixture_bytes(&format!("container/{}", video.1)),
        )
        .route(
            &format!("https://cdn.example.com/{}", audio.0),
            200,
            "audio/mp4",
            fixture_bytes(&format!("container/{}", audio.1)),
        )
}

/// Video and audio join into one mp4 with no ffmpeg anywhere: the halves are
/// deleted, the log is yt-dlp's, and the result has both tracks.
#[test]
fn test_mp4_pair_is_merged_without_ffmpeg() {
    let dir = scratch("pure-mp4");
    let i = info(vec![
        fmt("137", "mp4", "avc1.64001f", "none"),
        fmt("140", "m4a", "none", "mp4a.40.2"),
    ]);
    let f = merge_site(("137.mp4", "v_h264.mp4"), ("140.m4a", "a_aac.m4a"));
    let (r, log) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp4"], "{log}");
    assert!(log.contains("[Merger] Merging formats into \"My_-_Movie-[vid42].mp4\""));
    assert!(!log.contains("WARNING") && !log.contains("ERROR"), "{log}");
    let (family, kinds) = tracks_of(&dir.join("My_-_Movie-[vid42].mp4"));
    assert_eq!(family, Family::Mp4);
    assert_eq!(kinds, [TrackKind::Video, TrackKind::Audio]);

    let path = dir.join("My_-_Movie-[vid42].mp4");
    let before = std::fs::read(&path).unwrap();
    let (r, log) = run(&MockFetcher::new(), &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(
        log.contains(&format!(
            "[download] {} has already been downloaded",
            path.display()
        )),
        "{log}"
    );
    assert!(!log.contains("[Merger]"), "{log}");
}

/// A WebM pair (what a big video website serves) joins into a .webm.
#[test]
fn test_webm_pair_is_merged_into_webm_without_ffmpeg() {
    let dir = scratch("pure-webm");
    let i = info(vec![
        fmt("247", "webm", "vp9", "none"),
        fmt("251", "webm", "none", "opus"),
    ]);
    let f = merge_site(("247.webm", "v_vp9.webm"), ("251.webm", "a_opus.webm"));
    let path = dir.join("My_-_Movie-[vid42].webm");
    for existing in [
        None,
        // Builds 50–55 saved audio alone under the video name.
        Some(fixture_bytes("container/a_opus.webm")),
        Some(b"corrupt".to_vec()),
    ] {
        if let Some(bytes) = existing {
            std::fs::write(&path, bytes).unwrap();
        }
        let (r, log) = run(&f, &i, false, &config(&dir));
        r.unwrap();
        assert_eq!(names(&dir), ["My_-_Movie-[vid42].webm"], "{log}");
        let (family, kinds) = tracks_of(&path);
        assert_eq!(family, Family::Matroska);
        assert_eq!(kinds, [TrackKind::Video, TrackKind::Audio]);
    }
}

/// AV1 in an mp4 plus Opus in a webm only fit WebM together, so that is what
/// is written: a mixed-container merge.
#[test]
fn test_av1_mp4_and_opus_webm_merge_into_webm() {
    let dir = scratch("pure-av1");
    let i = info(vec![
        fmt("399", "mp4", "av01.0.08M.08", "none"),
        fmt("251", "webm", "none", "opus"),
    ]);
    let f = merge_site(("399.mp4", "v_av1.mp4"), ("251.webm", "a_opus.webm"));
    let (r, _) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].webm"]);
}

/// Formats that name a WebM video for an MP4 audio target are not joined in
/// pure Rust; with no ffmpeg the best single file is saved and yt-dlp's
/// warning says why.
#[test]
fn test_unjoinable_pair_without_ffmpeg_falls_back_to_the_best_single_file() {
    let dir = scratch("pure-fallback");
    let i = info(vec![
        fmt("137", "webm", "avc1.64001f", "none"),
        fmt("140", "m4a", "none", "mp4a.40.2"),
        fmt("18", "mp4", "avc1", "mp4a"),
    ]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        200,
        "video/mp4",
        b"MUXED".to_vec(),
    );
    let (r, log) = run(&f, &i, false, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp4"]);
    assert!(
        log.contains("WARNING: the best video and audio streams cannot be joined"),
        "{log}"
    );
}

/// Corrupt halves are a postprocessing error with the real reason, the halves
/// stay on disk and no temp file is left (no ffmpeg to fall back to).
#[test]
fn test_corrupt_halves_report_the_container_error() {
    let dir = scratch("pure-corrupt");
    let i = info(vec![
        fmt("137", "mp4", "avc1", "none"),
        fmt("140", "m4a", "none", "mp4a"),
    ]);
    let f = MockFetcher::new()
        .route(
            "https://cdn.example.com/137.mp4",
            200,
            "video/mp4",
            b"not a video file".to_vec(),
        )
        .route(
            "https://cdn.example.com/140.m4a",
            200,
            "audio/mp4",
            b"not audio at all".to_vec(),
        );
    let (r, _) = run(&f, &i, false, &config(&dir));
    let e = r.unwrap_err();
    assert!(
        matches!(&e, Error::Postprocessing(m) if m.contains("malformed media")),
        "{e}"
    );
    assert_eq!(
        names(&dir),
        ["My_-_Movie-[vid42].f137.mp4", "My_-_Movie-[vid42].f140.m4a"]
    );
}

/// The streams say MP4 but the video file is really WebM, which cannot be rewrapped as MP4
/// without re-encoding: the user gets the reason and both halves stay.
#[test]
fn test_refused_merge_reports_why_and_keeps_the_halves() {
    let dir = scratch("pure-refused");
    let i = info(vec![
        fmt("137", "mp4", "avc1", "none"),
        fmt("140", "m4a", "none", "mp4a"),
    ]);
    let f = merge_site(("137.mp4", "v_vp9.webm"), ("140.m4a", "a_aac.m4a"));
    let (r, _) = run(&f, &i, false, &config(&dir));
    let msg = r.unwrap_err().to_string();
    assert!(msg.starts_with("Postprocessing: unsupported:"), "{msg}");
    assert_eq!(
        names(&dir),
        ["My_-_Movie-[vid42].f137.mp4", "My_-_Movie-[vid42].f140.m4a"]
    );
}

#[test]
fn test_merge_keeps_distinct_parts_inside_download_folder() {
    for (case, v, a) in [
        ("paths", "v/../../x", "a/../../x"),
        ("collision", "x/y", r"x\y"),
    ] {
        let parent = scratch(case);
        let dir = parent.join("downloads");
        std::fs::create_dir(&dir).unwrap();
        let mut video = fmt("v", "webm", "vp9", "none");
        let mut audio = fmt("a", "webm", "none", "opus");
        video.format_id = v.into();
        audio.format_id = a.into();
        let f = merge_site(("v.webm", "v_vp9.webm"), ("a.webm", "a_opus.webm"));
        run(&f, &info(vec![video, audio]), false, &config(&dir))
            .0
            .unwrap();
        assert_eq!(names(&parent), ["downloads"]);
        assert_eq!(names(&dir), ["My_-_Movie-[vid42].webm"]);
        assert_eq!(
            tracks_of(&dir.join("My_-_Movie-[vid42].webm")).1,
            [TrackKind::Video, TrackKind::Audio]
        );
    }
}

/// Some sites serve the video from a script. Its extension says nothing about the file.
#[test]
fn test_a_video_served_by_a_script_is_saved_as_mp4() {
    let url = "https://cdn.example.com/get.php?id=5";
    let f = MockFetcher::new().route(url, 200, "video/mp4", b"media".to_vec());
    let dir = scratch("script");
    let format = telluride::scrape::format_from_url("hd", url);
    run(&f, &info(vec![format]), false, &config(&dir))
        .0
        .unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp4"]);
}

/// Less common media keeps its own name. The list of extensions must not refuse or rename it.
#[test]
fn test_uncommon_media_keeps_its_extension() {
    for ext in ["ac3", "midi", "webp", "m2ts", "MP2"] {
        let url = format!("https://cdn.example.com/a.{ext}");
        let f = MockFetcher::new().route(&url, 200, "application/octet-stream", b"media".to_vec());
        let dir = scratch(&format!("uncommon-{ext}"));
        let format = telluride::scrape::format_from_url("hd", &url);
        run(&f, &info(vec![format]), false, &config(&dir))
            .0
            .unwrap();
        let name = format!("My_-_Movie-[vid42].{}", ext.to_ascii_lowercase());
        assert_eq!(names(&dir), [name]);
    }
}

/// A direct link whose media type is not a listed one is found and can also be saved.
#[test]
fn test_a_link_of_an_unlisted_media_type_is_saved() {
    let url = "https://cdn.example.com/stream/42";
    let f = MockFetcher::new().route(url, 200, "video/raw", b"media".to_vec());
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let found = telluride::app::extract_video(&ctx, url).unwrap();
    let dir = scratch("unlisted");
    run(&f, &found, false, &config(&dir)).0.unwrap();
    assert_eq!(names(&dir), ["42-[42].mp4"]);
}
