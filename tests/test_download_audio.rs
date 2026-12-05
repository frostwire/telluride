//! Audio-only downloads (`-a`) without ffmpeg: an audio stream is saved as it is under a
//! truthful extension (an mp3 is copied through, AAC stays .m4a, Opus stays .webm), a muxed file
//! gives up its audio track in pure Rust, and nothing is ever transcoded.

mod common;
use common::{fixture_bytes, MockFetcher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use telluride::container::{demux, merge, Family, Target, TrackKind};
use telluride::download::transfer::TransferConfig;
use telluride::download::{audio_ext, download_with, Config};
use telluride::error::Error;
use telluride::extractor::Context;
use telluride::model::{Format, Info};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-audio-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path) -> Config {
    Config {
        dir: dir.to_path_buf(),
        ffmpeg: None,
        transfer: TransferConfig {
            retries: 1,
            backoff: std::time::Duration::ZERO,
            progress_interval: std::time::Duration::ZERO,
        },
        skip_unavailable_fragments: true,
    }
}

fn fmt(id: &str, ext: &str, vcodec: &str, acodec: &str) -> Format {
    Format {
        vcodec: vcodec.into(),
        acodec: acodec.into(),
        ..Format::new(id, format!("https://cdn.example.com/{id}.{ext}"), ext)
    }
}

fn info(formats: Vec<Format>) -> Info {
    Info {
        id: "vid42".into(),
        title: "My: Song?".into(),
        formats,
        ..Info::default()
    }
}

fn run(f: &MockFetcher, info: &Info, cfg: &Config) -> (Result<(), Error>, String) {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    let mut out = Vec::new();
    let r = download_with(&ctx, info, true, &mut out, cfg);
    (r, String::from_utf8(out).unwrap())
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn muxed(video: &str, audio: &str, target: Target) -> Vec<u8> {
    merge(
        &mut Cursor::new(fixture_bytes(&format!("container/{video}"))),
        &mut Cursor::new(fixture_bytes(&format!("container/{audio}"))),
        Cursor::new(Vec::new()),
        target,
    )
    .unwrap()
    .into_inner()
}

fn kinds(path: &Path) -> (Family, Vec<TrackKind>) {
    let mut f = std::fs::File::open(path).unwrap();
    let (family, tracks) = demux(&mut f).unwrap();
    (family, tracks.iter().map(|t| t.meta.kind).collect())
}

/// An mp3 stream is the final file already: it is saved byte for byte, there is nothing to
/// extract or delete, and the only destination line is the download's own.
#[test]
fn test_an_mp3_source_is_copied_through_untouched() {
    let dir = scratch("mp3");
    let bytes = b"ID3\x03\x00\x00\x00\x00\x00\x00\xff\xfb\x90\x64 pretend mpeg audio".to_vec();
    let i = info(vec![
        fmt("18", "mp4", "avc1", "mp4a"),
        fmt("a", "mp3", "none", "mp3"),
    ]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/a.mp3",
        200,
        "audio/mpeg",
        bytes.clone(),
    );
    let (r, log) = run(&f, &i, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Song-[vid42].mp3"], "{log}");
    assert_eq!(
        std::fs::read(dir.join("My_-_Song-[vid42].mp3")).unwrap(),
        bytes
    );
    assert!(log.contains("[download] Destination: "), "{log}");
    assert!(!log.contains("[ExtractAudio]"), "{log}");
    assert!(!log.contains("Deleting original file"), "{log}");
}

/// AAC in an MP4 container is saved as .m4a, whatever extension the site gave it.
#[test]
fn test_an_aac_source_is_saved_as_m4a_byte_for_byte() {
    let dir = scratch("aac");
    let bytes = fixture_bytes("container/a_aac.m4a");
    let i = info(vec![fmt("140", "mp4", "none", "mp4a.40.2")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/140.mp4",
        200,
        "audio/mp4",
        bytes.clone(),
    );
    let (r, log) = run(&f, &i, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Song-[vid42].m4a"], "{log}");
    assert_eq!(
        std::fs::read(dir.join("My_-_Song-[vid42].m4a")).unwrap(),
        bytes
    );
    assert!(!log.contains("[ExtractAudio]"), "{log}");
}

/// Opus in WebM stays a .webm, copied as it is.
#[test]
fn test_an_opus_webm_source_is_saved_as_webm_byte_for_byte() {
    let dir = scratch("opus");
    let bytes = fixture_bytes("container/a_opus.webm");
    let i = info(vec![fmt("251", "webm", "none", "opus")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/251.webm",
        200,
        "audio/webm",
        bytes.clone(),
    );
    let (r, _) = run(&f, &i, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Song-[vid42].webm"]);
    assert_eq!(
        std::fs::read(dir.join("My_-_Song-[vid42].webm")).unwrap(),
        bytes
    );
}

/// A site that only has a muxed mp4: its audio track is copied out as an audio-only .m4a, the
/// download is deleted and yt-dlp's `[ExtractAudio]` line names the final file.
#[test]
fn test_the_audio_of_a_muxed_mp4_is_copied_out_as_m4a() {
    let dir = scratch("muxed-mp4");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        200,
        "video/mp4",
        muxed("v_h264.mp4", "a_aac.m4a", Target::Mp4),
    );
    let (r, log) = run(&f, &i, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Song-[vid42].m4a"], "{log}");
    assert_eq!(
        kinds(&dir.join("My_-_Song-[vid42].m4a")),
        (Family::Mp4, vec![TrackKind::Audio])
    );
    let line = log
        .lines()
        .find(|l| l.starts_with("[ExtractAudio] Destination: "))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(line.ends_with("My_-_Song-[vid42].m4a"), "{line}");
    assert!(log.contains("Deleting original file"), "{log}");
}

/// A muxed webm gives a .webm that holds only the Opus track.
#[test]
fn test_the_audio_of_a_muxed_webm_is_copied_out_as_webm() {
    let dir = scratch("muxed-webm");
    let i = info(vec![fmt("43", "webm", "vp9", "opus")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/43.webm",
        200,
        "video/webm",
        muxed("v_vp9.webm", "a_opus.webm", Target::WebM),
    );
    let (r, log) = run(&f, &i, &config(&dir));
    r.unwrap();
    assert_eq!(names(&dir), ["My_-_Song-[vid42].webm"], "{log}");
    assert_eq!(
        kinds(&dir.join("My_-_Song-[vid42].webm")),
        (Family::Matroska, vec![TrackKind::Audio])
    );
}

/// A muxed file whose audio cannot be copied out is an error that names the problem and leaves
/// no half-written file; the download stays.
#[test]
fn test_a_muxed_file_that_cannot_be_split_is_a_postprocessing_error() {
    let dir = scratch("garbage");
    let i = info(vec![fmt("18", "mp4", "avc1", "mp4a")]);
    let f = MockFetcher::new().route(
        "https://cdn.example.com/18.mp4",
        200,
        "video/mp4",
        b"this is not a media file at all".to_vec(),
    );
    let (r, _) = run(&f, &i, &config(&dir));
    assert!(matches!(r, Err(Error::Postprocessing(_))));
    assert_eq!(names(&dir), ["My_-_Song-[vid42].f18.mp4"]);
}

/// A fake ffmpeg that records every call: audio-only mode never starts it, even when it is
/// offered and works.
#[test]
#[cfg(unix)]
fn test_no_ffmpeg_is_started_even_when_one_is_available() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("fake-ffmpeg");
    let marker = dir.join("ffmpeg-was-run");
    let fake = dir.join("ffmpeg");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = scratch("fake-ffmpeg-out");
    let mut cfg = config(&out);
    cfg.ffmpeg = Some(fake);
    for (i, bytes) in [
        (
            info(vec![fmt("a", "mp3", "none", "mp3")]),
            b"mp3 bytes".to_vec(),
        ),
        (
            info(vec![fmt("18", "mp4", "avc1", "mp4a")]),
            muxed("v_h264.mp4", "a_aac.m4a", Target::Mp4),
        ),
    ] {
        let url = i.formats[0].url.clone();
        let f = MockFetcher::new().route(&url, 200, "application/octet-stream", bytes);
        let (r, log) = run(&f, &i, &cfg);
        r.unwrap();
        assert!(!log.contains("ERROR"), "{log}");
        for n in names(&out) {
            std::fs::remove_file(out.join(n)).unwrap();
        }
    }
    assert!(!marker.exists(), "ffmpeg was started");
}

/// The extension names the content, so it is not always .mp3.
#[test]
fn test_audio_ext_names_what_the_file_holds() {
    let cases = [
        ("mp3", "mp3", "mp3"),
        ("m4a", "mp4a.40.2", "m4a"),
        ("mp4", "aac", "m4a"),
        ("webm", "opus", "webm"),
        ("weba", "opus", "webm"),
        ("opus", "opus", "opus"),
        ("ogg", "vorbis", "ogg"),
        ("flac", "flac", "flac"),
    ];
    for (ext, acodec, want) in cases {
        let f = fmt("a", ext, "none", acodec);
        assert_eq!(audio_ext(&f), want, "{ext} {acodec}");
    }
}
