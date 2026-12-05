//! Merging a video file and an audio file in pure Rust: every container
//! combination the downloader produces, with the samples compared byte for
//! byte against the inputs, and (when ffmpeg is installed) the result judged
//! by `ffprobe` and compared with what `ffmpeg -c copy` makes of the same
//! inputs. The ffmpeg parts are skipped when it is absent.

mod common;
use common::container::*;
use common::fixture_bytes;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telluride::container::{
    demux, merge, merge_files, Codec, Family, MuxError, Target, Track, TrackKind,
};

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/container")
        .join(name)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-merge-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every sample of the first track of `kind` in a file, as bytes.
fn payloads(bytes: &[u8], kind: TrackKind) -> (Family, Track, Vec<Vec<u8>>) {
    let (family, tracks) = demux(&mut Cursor::new(bytes.to_vec())).unwrap();
    let t = tracks.into_iter().find(|t| t.meta.kind == kind).unwrap();
    let data = t
        .samples
        .iter()
        .map(|s| bytes[s.offset as usize..s.offset as usize + s.size as usize].to_vec())
        .collect();
    (family, t, data)
}

/// Merges two fixtures into `out` and checks that the output holds exactly the
/// video samples of the first and the audio samples of the second, in order.
fn merge_and_compare(
    video: &str,
    audio: &str,
    target: Target,
    out_name: &str,
) -> (PathBuf, Vec<Track>) {
    let dir = scratch(out_name);
    let out = dir.join(out_name);
    merge_files(&fixture_path(video), &fixture_path(audio), &out, target).unwrap();
    let merged = std::fs::read(&out).unwrap();
    let (_, mv, vdata) = payloads(
        &fixture_bytes(&format!("container/{video}")),
        TrackKind::Video,
    );
    let (_, ma, adata) = payloads(
        &fixture_bytes(&format!("container/{audio}")),
        TrackKind::Audio,
    );
    let (_, ov, ovdata) = payloads(&merged, TrackKind::Video);
    let (_, oa, oadata) = payloads(&merged, TrackKind::Audio);
    assert_eq!(
        ovdata, vdata,
        "{out_name}: video samples are copied unchanged"
    );
    // the Matroska writer drops audio priming packets that fall before time zero
    assert!(
        oadata.len() <= adata.len() && oadata.len() + 2 >= adata.len(),
        "{out_name}"
    );
    assert_eq!(
        oadata[..],
        adata[adata.len() - oadata.len()..],
        "{out_name}: audio samples are copied unchanged"
    );
    assert_eq!(ov.meta.codec, mv.meta.codec, "{out_name}");
    assert_eq!(oa.meta.codec, ma.meta.codec, "{out_name}");
    assert_eq!(
        (ov.meta.width, ov.meta.height),
        (mv.meta.width, mv.meta.height)
    );
    (out, vec![ov, oa])
}

fn which(tool: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|d| Path::new(d).join(tool))
        .find(|p| p.is_file())
}

/// `(codec_name, frames, start_time)` per stream from ffprobe.
fn ffprobe(file: &Path) -> Vec<(String, u64, f64)> {
    let out = Command::new(which("ffprobe").unwrap())
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_name,nb_read_frames,start_time",
            "-of",
            "csv=p=0",
        ])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            (
                f[0].to_string(),
                f[2].parse().unwrap_or(0),
                f[1].parse().unwrap_or(0.0),
            )
        })
        .collect()
}

/// ffprobe decodes every frame without a single error.
fn decodes_cleanly(file: &Path) -> bool {
    let out = Command::new(which("ffmpeg").unwrap())
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    out.status.success() && out.stderr.is_empty()
}

/// The oracle test: for each combination ffmpeg's own `-c copy` merge has the
/// same codecs and frame counts as ours, and ours decodes cleanly.
#[test]
fn test_merge_agrees_with_ffmpeg_on_codecs_and_frame_counts() {
    if which("ffprobe").is_none() || which("ffmpeg").is_none() {
        eprintln!("skipped: ffprobe/ffmpeg are not installed");
        return;
    }
    let cases = [
        ("v_h264.mp4", "a_aac.m4a", Target::Mp4, "mp4"),
        ("v_h264_frag.mp4", "a_aac_frag.m4a", Target::Mp4, "mp4"),
        ("v_h264.mp4", "a_aac_frag.m4a", Target::Mp4, "mp4"),
        ("v_av1.mp4", "a_opus.mp4", Target::Mp4, "mp4"),
        ("v_vp9.webm", "a_opus.webm", Target::WebM, "webm"),
        ("v_av1.mp4", "a_opus.webm", Target::WebM, "webm"),
        ("v_h264.mp4", "a_opus.webm", Target::Matroska, "mkv"),
        ("v_h264_frag.mp4", "a_aac_frag.m4a", Target::Matroska, "mkv"),
        ("v_vp9.webm", "a_aac.m4a", Target::Matroska, "mkv"),
    ];
    for (v, a, target, ext) in cases {
        let name = format!("oracle-{v}-{a}.{ext}");
        let (ours, _) = merge_and_compare(v, a, target, &name);
        let theirs = scratch(&format!("ffmpeg-{name}")).join(&name);
        let ok = Command::new(which("ffmpeg").unwrap())
            .args(["-y", "-v", "error", "-i"])
            .arg(fixture_path(v))
            .arg("-i")
            .arg(fixture_path(a))
            .args(["-c", "copy", "-map", "0:v:0", "-map", "1:a:0"])
            .args(if ext == "mkv" {
                vec![]
            } else {
                vec!["-strict", "-2"]
            })
            .arg(&theirs)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg could not make the reference for {name}");
        let (o, t) = (ffprobe(&ours), ffprobe(&theirs));
        assert_eq!(o.len(), 2, "{name}: {o:?}");
        for (x, y) in o.iter().zip(&t) {
            assert_eq!(x.0, y.0, "{name}: codec");
            assert_eq!(x.1, y.1, "{name}: frame count ({o:?} vs {t:?})");
        }
        assert!(decodes_cleanly(&ours), "{name} does not decode cleanly");
    }
}

#[test]
fn test_progressive_mp4_pair_into_mp4() {
    let (out, tracks) = merge_and_compare("v_h264.mp4", "a_aac.m4a", Target::Mp4, "a.mp4");
    assert_eq!(tracks[0].samples.len(), 20);
    assert_eq!(tracks[1].samples.len(), 45);
    // the output is progressive: ftyp, mdat, then moov
    let bytes = std::fs::read(out).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
}

#[test]
fn test_fragmented_pair_into_progressive_mp4() {
    merge_and_compare("v_h264_frag.mp4", "a_aac_frag.m4a", Target::Mp4, "frag.mp4");
}

#[test]
fn test_fragmented_video_with_progressive_audio_into_mp4() {
    merge_and_compare("v_h264_frag.mp4", "a_aac.m4a", Target::Mp4, "mixed.mp4");
}

#[test]
fn test_av1_with_opus_in_mp4() {
    let (_, t) = merge_and_compare("v_av1.mp4", "a_opus.mp4", Target::Mp4, "av1.mp4");
    assert_eq!(t[0].meta.codec, Codec::Av1);
    assert_eq!(t[1].meta.codec, Codec::Opus);
}

#[test]
fn test_vp9_and_opus_webm_into_webm() {
    let (out, t) = merge_and_compare("v_vp9.webm", "a_opus.webm", Target::WebM, "a.webm");
    assert_eq!(t[0].samples.len(), 20);
    assert!(std::fs::read(out).unwrap().windows(4).any(|w| w == b"webm"));
}

#[test]
fn test_mp4_av1_with_webm_opus_into_webm() {
    merge_and_compare("v_av1.mp4", "a_opus.webm", Target::WebM, "mixed.webm");
}

#[test]
fn test_h264_mp4_with_opus_into_mkv() {
    let (out, _) = merge_and_compare("v_h264.mp4", "a_opus.webm", Target::Matroska, "h264.mkv");
    assert!(std::fs::read(out)
        .unwrap()
        .windows(8)
        .any(|w| w == b"matroska"));
}

#[test]
fn test_aac_in_mkv_keeps_its_audio_specific_config() {
    let (_, t) = merge_and_compare("v_vp9.webm", "a_aac.m4a", Target::Matroska, "aac.mkv");
    let src = &payloads(&fixture_bytes("container/a_aac.m4a"), TrackKind::Audio).1;
    assert_eq!(t[1].meta.config, src.meta.config);
    assert_eq!(t[1].meta.codec, Codec::Aac);
}

/// The first presented video frame of a B-frame stream is at time zero in
/// Matroska output (the edit list of the source was applied).
#[test]
fn test_b_frame_delay_is_applied_when_writing_matroska() {
    let (_, t) = merge_and_compare("v_h264.mp4", "a_opus.webm", Target::Matroska, "bframes.mkv");
    let first = t[0].samples.iter().map(|s| s.dts).min().unwrap();
    assert_eq!(first, 0);
}

/// WebM and Matroska inputs cannot be written as MP4, and the error says so.
#[test]
fn test_matroska_inputs_cannot_become_mp4() {
    let r = merge(
        &mut Cursor::new(fixture_bytes("container/v_vp9.webm")),
        &mut Cursor::new(fixture_bytes("container/a_aac.m4a")),
        Cursor::new(Vec::new()),
        Target::Mp4,
    );
    assert!(matches!(r, Err(MuxError::Unsupported(m)) if m.contains("MP4")));
}

/// Missing streams and mismatched inputs are reported, not merged.
#[test]
fn test_missing_streams_and_garbage_are_errors() {
    let audio = fixture_bytes("container/a_aac.m4a");
    let video = fixture_bytes("container/v_h264.mp4");
    let r = merge(
        &mut Cursor::new(audio.clone()),
        &mut Cursor::new(audio.clone()),
        Cursor::new(Vec::new()),
        Target::Mp4,
    );
    assert!(matches!(r, Err(MuxError::Malformed(m)) if m.contains("no video")));
    let r = merge(
        &mut Cursor::new(video.clone()),
        &mut Cursor::new(video.clone()),
        Cursor::new(Vec::new()),
        Target::Mp4,
    );
    assert!(matches!(r, Err(MuxError::Malformed(m)) if m.contains("no audio")));
    let r = merge(
        &mut Cursor::new(b"hello world, not media".to_vec()),
        &mut Cursor::new(audio),
        Cursor::new(Vec::new()),
        Target::WebM,
    );
    assert!(matches!(r, Err(MuxError::Malformed(_))));
    assert!(merge_files(
        Path::new("/nonexistent/v.mp4"),
        Path::new("/nonexistent/a.m4a"),
        Path::new("/tmp/x.mp4"),
        Target::Mp4
    )
    .is_err());
}

/// A codec Matroska has no id for cannot go into a Matroska file.
#[test]
fn test_unmappable_codecs_are_refused_for_matroska() {
    let mut a = Prog::audio(4, 3);
    a.entry = audio_entry(b"ec-3", 0, 6, 48000, &bx(b"dec3", &[0; 5]));
    let audio = progressive(&[a]);
    let r = merge(
        &mut Cursor::new(fixture_bytes("container/v_vp9.webm")),
        &mut Cursor::new(audio.clone()),
        Cursor::new(Vec::new()),
        Target::Matroska,
    );
    assert!(matches!(r, Err(MuxError::Unsupported(_))));
    // ...but the same pair is fine in MP4 when the video is MP4 too
    let video = progressive(&[Prog::video(6, 4)]);
    let out = merge(
        &mut Cursor::new(video),
        &mut Cursor::new(audio),
        Cursor::new(Vec::new()),
        Target::Mp4,
    )
    .unwrap();
    let (_, tracks) = demux(&mut Cursor::new(out.into_inner())).unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(
        tracks[1].meta.codec,
        Codec::Other,
        "an unknown entry is copied verbatim"
    );
}

#[test]
fn test_target_from_extension() {
    for (ext, t) in [
        ("mp4", Target::Mp4),
        ("m4a", Target::Mp4),
        ("m4v", Target::Mp4),
        ("mov", Target::Mp4),
        ("webm", Target::WebM),
        ("mkv", Target::Matroska),
        ("mka", Target::Matroska),
    ] {
        assert_eq!(Target::from_ext(ext), Some(t), "{ext}");
    }
    assert_eq!(Target::from_ext("avi"), None);
    assert_eq!(Target::from_ext(""), None);
}

/// Hand-built inputs with different timelines: when the audio starts late the
/// output keeps the offset (MP4 edit list, Matroska block times).
#[test]
fn test_late_audio_start_is_preserved() {
    let mut audio = Prog::audio(10, 3);
    audio.edits = vec![(1000, -1), (230, 0)]; // 1 s of silence first
    let video = progressive(&[Prog::video(10, 4)]);
    let audio = progressive(&[audio]);
    let mp4 = merge(
        &mut Cursor::new(video.clone()),
        &mut Cursor::new(audio.clone()),
        Cursor::new(Vec::new()),
        Target::Mp4,
    )
    .unwrap();
    let (_, tracks) = demux(&mut Cursor::new(mp4.into_inner())).unwrap();
    assert!(
        (tracks[1].meta.delay as f64 / f64::from(tracks[1].meta.timescale) - 1.0).abs() < 0.001
    );
    let mkv = merge(
        &mut Cursor::new(video),
        &mut Cursor::new(audio),
        Cursor::new(Vec::new()),
        Target::Matroska,
    )
    .unwrap();
    let (_, tracks) = demux(&mut Cursor::new(mkv.into_inner())).unwrap();
    assert_eq!(tracks[1].samples[0].dts, 1000, "audio starts one second in");
    assert_eq!(tracks[0].samples[0].dts, 0);
}

/// Audio priming before time zero is dropped for Matroska, video times below
/// zero are clamped.
#[test]
fn test_negative_times_in_matroska_output() {
    let mut audio = Prog::audio(6, 3);
    audio.edits = vec![(300, 2048)]; // skip the first 2048 ticks (two packets)
    let mut video = Prog::video(6, 4);
    video.edits = vec![(600, 300)];
    video.samples[0].sync = true;
    let mkv = merge(
        &mut Cursor::new(progressive(&[video])),
        &mut Cursor::new(progressive(&[audio])),
        Cursor::new(Vec::new()),
        Target::Matroska,
    )
    .unwrap();
    let (_, tracks) = demux(&mut Cursor::new(mkv.into_inner())).unwrap();
    assert_eq!(
        tracks[1].samples.len(),
        4,
        "two priming packets are dropped"
    );
    assert_eq!(tracks[0].samples.len(), 6);
    assert_eq!(
        tracks[0].samples[0].dts, 0,
        "frames before the edit start are clamped to zero"
    );
}
