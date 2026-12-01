//! The downloader end to end over a `MockFetcher`: single files, ffmpeg merge,
//! mp3 extraction, missing and failing ffmpeg. Tests that need a real ffmpeg
//! are skipped (not failed) when none is installed.

mod common;
use common::MockFetcher;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telluride::download::ffmpeg::{find_ffmpeg, find_in, MISSING_MESSAGE};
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

fn config(dir: &Path, ffmpeg: Option<PathBuf>) -> Config {
    Config {
        dir: dir.to_path_buf(),
        ffmpeg,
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
    let (r, log) = run(&f, &i, false, &config(&dir, None));
    r.unwrap();
    assert_eq!(
        std::fs::read(dir.join("My_-_Movie-[vid42].mp4")).unwrap(),
        b"MP4DATA"
    );
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp4"]);
    assert!(log.contains("WARNING: ffmpeg not found"));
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
    let (r, log) = run(&f, &i, false, &config(&dir, Some(ffmpeg.clone())));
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
fn test_audio_only_converts_to_mp3_and_removes_the_source() {
    let ffmpeg = need_ffmpeg!();
    let dir = scratch("mp3");
    let (_, a) = media(&ffmpeg, &dir);
    std::fs::remove_file(dir.join("gen-v.mp4")).unwrap();
    std::fs::remove_file(dir.join("gen-a.m4a")).unwrap();
    let i = info(vec![
        fmt("18", "mp4", "avc1", "mp4a"),
        fmt("140", "m4a", "none", "aac"),
    ]);
    let f = MockFetcher::new().route("https://cdn.example.com/140.m4a", 200, "audio/mp4", a);
    let (r, log) = run(&f, &i, true, &config(&dir, Some(ffmpeg.clone())));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp3"]);
    let t = probe(&ffmpeg, &dir.join("My_-_Movie-[vid42].mp3"));
    assert!(t.contains("Audio: mp3"), "{t}");
    assert!(t.contains("192 kb/s"), "{t}");
    assert!(log.contains("[ExtractAudio] Destination: "));
    assert!(log.contains("Deleting original file"));
    assert!(
        log.contains("[download] Destination: My_-_Movie-[vid42].m4a")
            || log.contains("Movie-[vid42].m4a")
    );
}

#[test]
fn test_audio_only_with_an_mp3_source_replaces_it_in_place() {
    let ffmpeg = need_ffmpeg!();
    let dir = scratch("mp3src");
    let src = dir.join("src.mp3");
    assert!(Command::new(&ffmpeg)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=300:duration=1",
            "-b:a",
            "64k"
        ])
        .arg(&src)
        .status()
        .unwrap()
        .success());
    let bytes = std::fs::read(&src).unwrap();
    std::fs::remove_file(&src).unwrap();
    let i = info(vec![fmt("a", "mp3", "none", "mp3")]);
    let f = MockFetcher::new().route("https://cdn.example.com/a.mp3", 200, "audio/mpeg", bytes);
    let (r, _) = run(&f, &i, true, &config(&dir, Some(ffmpeg.clone())));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].mp3"]);
    assert!(probe(&ffmpeg, &dir.join("My_-_Movie-[vid42].mp3")).contains("192 kb/s"));
}

#[test]
fn test_audio_only_without_ffmpeg_fails_with_yt_dlps_wording_before_downloading() {
    let dir = scratch("noffmpeg");
    let i = info(vec![fmt("140", "m4a", "none", "aac")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/140.m4a",
        200,
        "audio/mp4",
        b"x".to_vec(),
    );
    let (r, _) = run(&f, &i, true, &config(&dir, None));
    let e = r.unwrap_err();
    assert!(matches!(e, Error::Postprocessing(_)));
    assert_eq!(
        e.to_string(),
        "Postprocessing: ffprobe and ffmpeg not found. Please install or provide the path using --ffmpeg-location"
    );
    assert!(MISSING_MESSAGE.starts_with("ffprobe and ffmpeg not found"));
    assert!(f.requested().is_empty());
}

#[test]
fn test_failed_merge_keeps_the_halves_and_leaves_no_temp_file() {
    let ffmpeg = need_ffmpeg!();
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
    let (r, _) = run(&f, &i, false, &config(&dir, Some(ffmpeg)));
    let e = r.unwrap_err();
    assert!(matches!(e, Error::Postprocessing(m) if m.starts_with("ffmpeg failed")));
    assert_eq!(
        names(&dir),
        ["My_-_Movie-[vid42].f137.mp4", "My_-_Movie-[vid42].f140.m4a"]
    );
}

#[test]
fn test_failed_mp3_conversion_is_a_postprocessing_error() {
    let ffmpeg = need_ffmpeg!();
    let dir = scratch("badmp3");
    let i = info(vec![fmt("140", "m4a", "none", "aac")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/140.m4a",
        200,
        "audio/mp4",
        b"garbage".to_vec(),
    );
    let (r, _) = run(&f, &i, true, &config(&dir, Some(ffmpeg)));
    assert!(matches!(r, Err(Error::Postprocessing(_))));
    assert_eq!(names(&dir), ["My_-_Movie-[vid42].m4a"]);
}

#[test]
fn test_ffmpeg_that_cannot_run_is_a_postprocessing_error() {
    let dir = scratch("nonexec");
    let fake = dir.join("ffmpeg");
    std::fs::write(&fake, b"not a program").unwrap();
    let i = info(vec![fmt("140", "m4a", "none", "aac")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/140.m4a",
        200,
        "audio/mp4",
        b"x".to_vec(),
    );
    let (r, _) = run(&f, &i, true, &config(&dir, Some(fake)));
    let msg = r.unwrap_err().to_string();
    assert!(
        msg.starts_with("Postprocessing: could not run ffmpeg"),
        "{msg}"
    );
}

#[test]
fn test_no_downloadable_format_is_reported_like_yt_dlp() {
    let dir = scratch("noformat");
    let mut hls = fmt("rtmp", "mp4", "avc1", "mp4a");
    hls.protocol = Some("rtmp".into());
    // Audio extraction needs ffmpeg before any format is considered (as in
    // yt-dlp), so that half of the check only runs where ffmpeg is installed.
    let modes: &[bool] = if find_ffmpeg().is_some() {
        &[false, true]
    } else {
        &[false]
    };
    for &audio_only in modes {
        let (r, _) = run(
            &MockFetcher::new(),
            &info(vec![hls.clone()]),
            audio_only,
            &config(&dir, find_ffmpeg()),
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
    let (r, _) = run(&f, &i, false, &config(&dir, None));
    assert_eq!(
        r.unwrap_err().to_string(),
        "unable to download video data: HTTP Error 403: Forbidden"
    );
    assert!(names(&dir).is_empty());
}

#[test]
fn test_ffmpeg_lookup_prefers_the_executable_dir_then_path() {
    let beside = scratch("beside");
    let onpath = scratch("onpath");
    let name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    assert_eq!(find_in(None, None), None);
    std::fs::write(onpath.join(&name), b"").unwrap();
    let path_var = std::env::join_paths([&onpath]).unwrap();
    assert_eq!(
        find_in(Some(&path_var), Some(&beside)),
        Some(onpath.join(&name))
    );
    std::fs::write(beside.join(&name), b"").unwrap();
    assert_eq!(
        find_in(Some(&path_var), Some(&beside)),
        Some(beside.join(&name))
    );
}

/// A direct link that answers 200 with a web page is an error, not a finished download.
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
    let (r, _) = run(&f, &i, false, &config(&dir, None));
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
    let (r, _) = run(&f, &i, false, &config(&dir, None));
    r.unwrap();
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().ends_with(".mp4"))
        .expect("an .mp4 was written");
    assert_eq!(std::fs::read(file.path()).unwrap(), b"AAAABBBB");
}
