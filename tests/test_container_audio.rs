//! Taking the sound of a video file in pure Rust: the audio samples are copied
//! byte for byte into an audio-only container of the same family, nothing is
//! decoded or re-encoded.

mod common;
use common::fixture_bytes;
use std::io::Cursor;
use telluride::container::{
    demux, extract_audio, extract_audio_file, merge, Codec, Family, MuxError, Target, Track,
    TrackKind,
};

/// A muxed file made from two fixtures.
fn muxed(video: &str, audio: &str, target: Target) -> Vec<u8> {
    let out = merge(
        &mut Cursor::new(fixture_bytes(&format!("container/{video}"))),
        &mut Cursor::new(fixture_bytes(&format!("container/{audio}"))),
        Cursor::new(Vec::new()),
        target,
    )
    .unwrap();
    out.into_inner()
}

/// The sample bytes of the first audio track of a file.
fn audio_payloads(bytes: &[u8]) -> (Family, Vec<Track>, Vec<Vec<u8>>) {
    let (family, tracks) = demux(&mut Cursor::new(bytes.to_vec())).unwrap();
    let data = tracks
        .iter()
        .find(|t| t.meta.kind == TrackKind::Audio)
        .map(|t| {
            t.samples
                .iter()
                .map(|s| bytes[s.offset as usize..s.offset as usize + s.size as usize].to_vec())
                .collect()
        })
        .unwrap_or_default();
    (family, tracks, data)
}

#[test]
fn test_the_audio_of_a_muxed_mp4_becomes_an_audio_only_mp4() {
    let source = muxed("v_h264.mp4", "a_aac.m4a", Target::Mp4);
    let (out, target) =
        extract_audio(&mut Cursor::new(source.clone()), Cursor::new(Vec::new())).unwrap();
    assert_eq!(target, Target::Mp4);
    let out = out.into_inner();
    let (family, tracks, data) = audio_payloads(&out);
    assert_eq!(family, Family::Mp4);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].meta.codec, Codec::Aac);
    let (_, _, original) = audio_payloads(&source);
    assert!(!data.is_empty());
    assert_eq!(data, original, "the samples are copied untouched");
}

#[test]
fn test_the_audio_of_a_muxed_webm_becomes_a_webm_with_only_audio() {
    let source = muxed("v_vp9.webm", "a_opus.webm", Target::WebM);
    let (out, target) =
        extract_audio(&mut Cursor::new(source.clone()), Cursor::new(Vec::new())).unwrap();
    assert_eq!(target, Target::WebM);
    let out = out.into_inner();
    let (family, tracks, data) = audio_payloads(&out);
    assert_eq!(family, Family::Matroska);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].meta.codec, Codec::Opus);
    let (_, _, original) = audio_payloads(&source);
    assert_eq!(data, original);
}

#[test]
fn test_a_file_without_audio_is_malformed_not_a_panic() {
    let video = fixture_bytes("container/v_h264.mp4");
    let r = extract_audio(&mut Cursor::new(video), Cursor::new(Vec::new()));
    assert!(matches!(r, Err(MuxError::Malformed(_))));
}

#[test]
fn test_extract_audio_file_reports_the_container_written() {
    let dir = std::env::temp_dir().join(format!("telluride-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.mp4");
    std::fs::write(&src, muxed("v_h264.mp4", "a_aac.m4a", Target::Mp4)).unwrap();
    let out = dir.join("out.m4a");
    assert_eq!(extract_audio_file(&src, &out).unwrap(), Target::Mp4);
    assert!(out.metadata().unwrap().len() > 0);
}
