//! The Matroska/WebM reader and writer: real fixtures, hand-built files for
//! every element variant (unknown sizes, block groups, lacing), and hostile
//! input.

mod common;
use common::container::*;
use common::fixture_bytes;
use std::io::Cursor;
use telluride::container::mkv_read::{codec_of, read_header, read_tracks, Elements, Header};
use telluride::container::mkv_write::{codec_id, id_bytes, vint, MkvWriter};
use telluride::container::{Codec, MuxError, Track, TrackKind, TrackMeta};

fn read(bytes: Vec<u8>) -> Result<Vec<Track>, MuxError> {
    read_tracks(&mut Cursor::new(bytes))
}

fn fixture_tracks(name: &str) -> Vec<Track> {
    read(fixture_bytes(&format!("container/{name}"))).unwrap()
}

/// The VP9 fixture: 20 frames at 10 fps in milliseconds, key frames flagged.
#[test]
fn test_vp9_webm_fixture_is_read() {
    let t = &fixture_tracks("v_vp9.webm")[0];
    assert_eq!(t.meta.kind, TrackKind::Video);
    assert_eq!(t.meta.codec, Codec::Vp9);
    assert_eq!(
        (t.meta.width, t.meta.height, t.meta.timescale),
        (64, 64, 1000)
    );
    assert_eq!(t.samples.len(), 20);
    assert!(t.samples[0].sync);
    assert_eq!(t.samples.iter().filter(|s| s.sync).count(), 2);
    assert!(t.samples.windows(2).all(|w| w[1].dts > w[0].dts));
    assert!(
        t.samples.iter().all(|s| s.dur > 0),
        "durations are filled in"
    );
}

/// The Opus fixture: 20 ms packets, an OpusHead and a codec delay.
#[test]
fn test_opus_webm_fixture_is_read() {
    let t = &fixture_tracks("a_opus.webm")[0];
    assert_eq!(t.meta.kind, TrackKind::Audio);
    assert_eq!(t.meta.codec, Codec::Opus);
    assert_eq!(&t.meta.config[..8], b"OpusHead");
    assert!(t.meta.codec_delay_ns > 0 && t.meta.seek_preroll_ns > 0);
    assert_eq!(t.meta.channels, 1);
    assert_eq!(
        t.meta.sample_rate, 24000,
        "the encoder's rate, as ffmpeg wrote it"
    );
    assert_eq!(t.samples.len(), 101);
    assert!(t.samples.iter().all(|s| s.sync && s.dur > 0 && s.dur <= 20));
}

/// Prefixes and single-byte corruptions of the fixtures are survivable.
#[test]
fn test_damaged_webm_never_panics() {
    for name in ["v_vp9.webm", "a_opus.webm"] {
        let bytes = fixture_bytes(&format!("container/{name}"));
        for n in (0..bytes.len()).step_by(5) {
            let _ = read(bytes[..n].to_vec());
        }
        for i in 0..bytes.len().min(600) {
            for x in [0x00u8, 0xFF, 0x7F] {
                let mut b = bytes.clone();
                b[i] ^= x;
                let _ = read(b);
            }
        }
    }
}

/// Element ids and sizes of every width, the unknown-size marker, and bad
/// markers.
#[test]
fn test_read_header_forms() {
    let h = |b: &[u8]| read_header(&mut &b[..]);
    assert_eq!(
        h(&[0xA3, 0x85]).unwrap(),
        Some(Header {
            id: 0xA3,
            size: Some(5),
            len: 2
        })
    );
    assert_eq!(
        h(&[0x42, 0x86, 0x81]).unwrap(),
        Some(Header {
            id: 0x4286,
            size: Some(1),
            len: 3
        })
    );
    assert_eq!(
        h(&[0x1A, 0x45, 0xDF, 0xA3, 0x01, 0, 0, 0, 0, 0, 0, 5])
            .unwrap()
            .unwrap()
            .size,
        Some(5)
    );
    assert_eq!(h(&[0xA3, 0xFF]).unwrap().unwrap().size, None);
    assert_eq!(
        h(&[0xA3, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
            .unwrap()
            .unwrap()
            .size,
        None
    );
    assert_eq!(h(&[]).unwrap(), None);
    assert!(h(&[0x08]).is_err(), "five-byte ids do not exist");
    assert!(h(&[0xA3, 0x00]).is_err(), "a zero size byte is invalid");
    assert!(h(&[0x1A, 0x45]).is_err(), "cut id");
}

/// `Elements` walks a loaded master element and stops at the first problem.
#[test]
fn test_elements_iteration() {
    let data = cat(&[&el_u(0xD7, 1), &el_u(0x83, 2)]);
    assert_eq!(Elements::new(&data).count(), 2);
    assert!(Elements::new(&[0xD7, 0x85, 1]).next().unwrap().is_err());
    assert!(
        Elements::new(&[0xD7, 0xFF]).next().unwrap().is_err(),
        "unknown size in a loaded element"
    );
    assert!(Elements::new(&[0x00]).next().unwrap().is_err());
}

#[test]
fn test_codec_ids_map_both_ways() {
    for (id, codec) in [
        ("V_MPEG4/ISO/AVC", Codec::H264),
        ("V_MPEGH/ISO/HEVC", Codec::H265),
        ("V_AV1", Codec::Av1),
        ("V_VP9", Codec::Vp9),
        ("V_VP8", Codec::Vp8),
        ("A_OPUS", Codec::Opus),
        ("A_VORBIS", Codec::Vorbis),
        ("A_MPEG/L3", Codec::Mp3),
        ("A_AAC/MPEG4/LC", Codec::Aac),
        ("V_UNCOMPRESSED", Codec::Other),
    ] {
        assert_eq!(codec_of(id), codec, "{id}");
    }
    for (codec, id) in [
        (Codec::H264, "V_MPEG4/ISO/AVC"),
        (Codec::H265, "V_MPEGH/ISO/HEVC"),
        (Codec::Av1, "V_AV1"),
        (Codec::Vp9, "V_VP9"),
        (Codec::Vp8, "V_VP8"),
        (Codec::Aac, "A_AAC"),
        (Codec::Opus, "A_OPUS"),
        (Codec::Mp3, "A_MPEG/L3"),
    ] {
        assert_eq!(
            codec_id(&TrackMeta::new(TrackKind::Video, codec, 1000)).unwrap(),
            id
        );
    }
    assert!(codec_id(&TrackMeta::new(TrackKind::Audio, Codec::Vorbis, 1000)).is_err());
    let mut kept = TrackMeta::new(TrackKind::Audio, Codec::Other, 1000);
    kept.codec_id = "A_DTS".into();
    assert_eq!(codec_id(&kept).unwrap(), "A_DTS");
}

#[test]
fn test_vint_and_ids() {
    assert_eq!(vint(0), vec![0x80]);
    assert_eq!(vint(126), vec![0xFE]);
    assert_eq!(
        vint(127),
        vec![0x40, 0x7F],
        "127 is the reserved one-byte marker"
    );
    assert_eq!(vint(16_382).len(), 2);
    assert_eq!(vint(16_383).len(), 3);
    assert_eq!(vint(1 << 50).len(), 8);
    assert_eq!(vint(u64::MAX >> 8).len(), 8);
    assert_eq!(id_bytes(0x1A45DFA3).len(), 4);
    assert_eq!(id_bytes(0x4286), vec![0x42, 0x86]);
    assert_eq!(id_bytes(0xA3), vec![0xA3]);
}

fn vp9_track() -> Vec<u8> {
    track_entry(
        1,
        1,
        "V_VP9",
        &[],
        &el(
            0xE0,
            &cat(&[
                &el_u(0xB0, 320),
                &el_u(0xBA, 240),
                &el(0x55B0, &el_u(0x55B9, 1)),
            ]),
        ),
    )
}

fn segment(children: Vec<Vec<u8>>) -> Vec<u8> {
    matroska("webm", &children)
}

/// Blocks in `BlockGroup`s: a `ReferenceBlock` makes a non-sync frame and a
/// `BlockDuration` gives the duration.
#[test]
fn test_block_groups_and_durations() {
    let group = |rel: i16, reference: bool| {
        let mut g = el(0xA1, &cat(&[&[0x81], &rel.to_be_bytes(), &[0], b"data"]));
        g.extend(el_u(0x9B, 33));
        if reference {
            g.extend(el(0xFB, &[0xFF]));
        }
        el(0xA0, &g)
    };
    let cluster = el(
        0x1F43_B675,
        &cat(&[&el_u(0xE7, 1000), &group(0, false), &group(33, true)]),
    );
    let tracks = read(segment(vec![el(0x1654_AE6B, &vp9_track()), cluster])).unwrap();
    let t = &tracks[0];
    assert_eq!(t.samples.len(), 2);
    assert!(t.samples[0].sync && !t.samples[1].sync);
    assert_eq!(t.samples[1].dts, 1033);
    assert_eq!(t.samples[0].dur, 33);
    assert_eq!(
        t.meta.mkv_extra,
        el(0x55B0, &el_u(0x55B9, 1)),
        "colour metadata is kept"
    );
    assert_eq!((t.meta.width, t.meta.height), (320, 240));
}

/// A segment and a cluster of unknown size (live recordings) are scanned to
/// the next top-level element or the end of the file.
#[test]
fn test_unknown_size_segment_and_clusters() {
    let unknown = |id: u32, payload: &[u8]| {
        cat(&[
            &id_bytes(id),
            &[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            payload,
        ])
    };
    let c1 = unknown(
        0x1F43_B675,
        &cat(&[
            &el_u(0xE7, 0),
            &simple_block(1, 0, 0x80, b"aa"),
            &simple_block(1, 40, 0, b"bb"),
        ]),
    );
    let c2 = unknown(
        0x1F43_B675,
        &cat(&[&el_u(0xE7, 80), &simple_block(1, 0, 0x80, b"cc")]),
    );
    let cues = el(0x1C53_BB6B, &[]);
    let seg = unknown(
        0x1853_8067,
        &cat(&[&el(0x1654_AE6B, &vp9_track()), &c1, &c2, &cues]),
    );
    let tracks = read(cat(&[&ebml_header("matroska"), &seg])).unwrap();
    assert_eq!(tracks[0].samples.len(), 3);
    assert_eq!(tracks[0].samples[2].dts, 80);
    assert!(tracks[0].samples[0].sync && !tracks[0].samples[1].sync);
}

/// Laced blocks, content encodings, an odd timestamp scale and foreign
/// document types are refused as unsupported, not misread.
#[test]
fn test_unsupported_matroska_features() {
    let cluster = |flags: u8| {
        el(
            0x1F43_B675,
            &cat(&[&el_u(0xE7, 0), &simple_block(1, 0, flags, b"x")]),
        )
    };
    let tracks = el(0x1654_AE6B, &vp9_track());
    let e = read(segment(vec![tracks.clone(), cluster(0x82)])).unwrap_err();
    assert!(matches!(e, MuxError::Unsupported(_)), "{e}");
    let encrypted = track_entry(1, 1, "V_VP9", &[], &el(0x6D80, &el_u(0x6240, 0)));
    let e = read(segment(vec![el(0x1654_AE6B, &encrypted), cluster(0x80)])).unwrap_err();
    assert!(matches!(e, MuxError::Unsupported(_)), "{e}");
    let info = el(0x1549_A966, &el_u(0x2A_D7B1, 7));
    let e = read(segment(vec![info, tracks.clone(), cluster(0x80)])).unwrap_err();
    assert!(matches!(e, MuxError::Unsupported(_)), "{e}");
    let e = read(matroska("ogg", &[tracks.clone(), cluster(0x80)])).unwrap_err();
    assert!(matches!(e, MuxError::Unsupported(_)), "{e}");
}

/// A different timestamp scale changes the track timescale; subtitle tracks
/// and blocks of unknown tracks are ignored; default durations apply.
#[test]
fn test_timestamp_scale_and_ignored_tracks() {
    let info = el(0x1549_A966, &el_u(0x2A_D7B1, 100_000));
    let tracks = el(
        0x1654_AE6B,
        &cat(&[
            &track_entry(1, 2, "A_OPUS", b"OpusHead", &el_u(0x23_E383, 20_000_000)),
            &track_entry(2, 17, "S_TEXT/UTF8", &[], &[]),
        ]),
    );
    let cluster = el(
        0x1F43_B675,
        &cat(&[
            &el_u(0xE7, 0),
            &simple_block(1, 0, 0x80, b"a"),
            &simple_block(2, 0, 0x80, b"t"),
            &simple_block(9, 0, 0x80, b"?"),
        ]),
    );
    let t = &read(segment(vec![info, tracks, cluster])).unwrap();
    assert_eq!(
        t.len(),
        1,
        "the subtitle track is not a video or audio track"
    );
    assert_eq!(t[0].meta.timescale, 10_000);
    assert_eq!(t[0].samples[0].dur, 200, "20 ms at 0.1 ms ticks");
}

/// Structural problems: no EBML header, a block before the cluster timecode,
/// a child that overruns, an unknown-size element that is not a cluster, a
/// block header that is cut short, a track that is absent from the file.
#[test]
fn test_matroska_structural_errors() {
    assert!(read(vec![]).is_err());
    assert!(read(el(0x4282, b"webm")).is_err(), "no EBML header");
    let tracks = el(0x1654_AE6B, &vp9_track());
    let early = el(0x1F43_B675, &simple_block(1, 0, 0x80, b"x"));
    assert!(read(segment(vec![tracks.clone(), early])).is_err());
    let overrun = cat(&[&id_bytes(0x1F43_B675), &vint(100), &el_u(0xE7, 0)]);
    assert!(
        read(cat(&[&ebml_header("webm"), &overrun])).is_ok(),
        "top-level junk is skipped"
    );
    let unknown_info = cat(&[&id_bytes(0x1549_A966), &[0xFF]]);
    assert!(read(segment(vec![unknown_info])).is_err());
    let short = el(0x1F43_B675, &cat(&[&el_u(0xE7, 0), &el(0xA3, &[0x81, 0])]));
    assert!(read(segment(vec![tracks.clone(), short])).is_err());
    let no_blocks = read(segment(vec![tracks.clone()])).unwrap();
    assert!(no_blocks.is_empty());
    let inner_unknown = el(0x1F43_B675, &cat(&[&el_u(0xE7, 0), &[0xA3, 0xFF]]));
    assert!(read(segment(vec![tracks.clone(), inner_unknown])).is_err());
    let big_child = el(0x1F43_B675, &cat(&[&el_u(0xE7, 0), &[0xA3, 0x90, 0x81]]));
    assert!(read(segment(vec![tracks, big_child])).is_err());
}

/// Sample positions must be inside the file.
#[test]
fn test_block_outside_the_file_is_malformed() {
    let tracks = el(0x1654_AE6B, &vp9_track());
    let mut cluster = el(
        0x1F43_B675,
        &cat(&[&el_u(0xE7, 0), &simple_block(1, 0, 0x80, b"payload")]),
    );
    let file = segment(vec![tracks, std::mem::take(&mut cluster)]);
    let cut = file[..file.len() - 3].to_vec();
    assert!(read(cut).is_err());
}

// ---- writer ------------------------------------------------------------------

fn vp9_meta() -> TrackMeta {
    let mut m = TrackMeta::new(TrackKind::Video, Codec::Vp9, 1000);
    m.width = 64;
    m.height = 32;
    m
}

fn opus_meta() -> TrackMeta {
    let mut m = TrackMeta::new(TrackKind::Audio, Codec::Opus, 1000);
    m.config = b"OpusHead\x01\x01\x38\x01\x80\xbb\0\0\0\0\0".to_vec();
    m.channels = 1;
    m.sample_rate = 48000;
    m.codec_delay_ns = 6_500_000;
    m
}

/// Blocks written come back with their times, sync flags and data; a long
/// timeline is split into several clusters with a cue per key frame cluster.
#[test]
fn test_writer_roundtrip_with_many_clusters() {
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), true, &[vp9_meta(), opus_meta()]).unwrap();
    for s in 0..80i64 {
        w.write_block(0, s * 1000, 1000, true, &[s as u8; 10])
            .unwrap();
        for k in 0..50 {
            w.write_block(1, s * 1000 + k * 20, 20, true, &[7; 3])
                .unwrap();
        }
    }
    let mut out = w.finish().unwrap();
    let tracks = read_tracks(&mut out).unwrap();
    assert_eq!(tracks[0].samples.len(), 80);
    assert_eq!(tracks[1].samples.len(), 80 * 50);
    assert_eq!(tracks[0].samples[79].dts, 79_000);
    assert_eq!(tracks[0].meta.codec, Codec::Vp9);
    assert_eq!((tracks[0].meta.width, tracks[0].meta.height), (64, 32));
    assert_eq!(tracks[1].meta.codec_delay_ns, 6_500_000);
    let bytes = out.into_inner();
    let clusters = bytes
        .windows(4)
        .filter(|w| *w == [0x1F, 0x43, 0xB6, 0x75])
        .count();
    assert!(clusters >= 15, "5 s clusters over 80 s: {clusters}");
    for (i, s) in tracks[0].samples.iter().enumerate() {
        assert!(bytes[s.offset as usize..][..s.size as usize]
            .iter()
            .all(|b| *b == i as u8));
    }
}

/// Audio-only files cut clusters on any packet, a huge jump forces a cluster
/// boundary, and the doc type is `matroska` when a codec is not WebM's.
#[test]
fn test_writer_audio_only_jumps_and_doc_types() {
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), true, &[opus_meta()]).unwrap();
    w.write_block(0, 0, 20, true, &[1]).unwrap();
    w.write_block(0, 6_000, 20, true, &[1]).unwrap();
    w.write_block(0, 100_000, 20, true, &[1]).unwrap();
    let mut out = w.finish().unwrap();
    assert_eq!(read_tracks(&mut out).unwrap()[0].samples.len(), 3);
    let bytes = out.into_inner();
    assert!(bytes.windows(4).any(|w| w == b"webm"));
    let mut aac = TrackMeta::new(TrackKind::Audio, Codec::Aac, 1000);
    aac.config = vec![0x12, 0x10];
    aac.channels = 2;
    aac.sample_rate = 44100;
    let w = MkvWriter::new(Cursor::new(Vec::new()), true, &[aac.clone()]).unwrap();
    assert!(w
        .finish()
        .unwrap()
        .into_inner()
        .windows(8)
        .any(|w| w == b"matroska"));
    let w = MkvWriter::new(Cursor::new(Vec::new()), false, &[opus_meta()]).unwrap();
    assert!(w
        .finish()
        .unwrap()
        .into_inner()
        .windows(8)
        .any(|w| w == b"matroska"));
}

/// Misuse is an error: unknown tracks, negative times, unmapped codecs.
#[test]
fn test_writer_errors() {
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), true, &[vp9_meta()]).unwrap();
    assert!(w.write_block(3, 0, 1, true, &[1]).is_err());
    assert!(w.write_block(0, -1, 1, true, &[1]).is_err());
    let vorbis = TrackMeta::new(TrackKind::Audio, Codec::Vorbis, 1000);
    assert!(matches!(
        MkvWriter::new(Cursor::new(Vec::new()), true, &[vorbis]),
        Err(MuxError::Unsupported(_))
    ));
}

/// Non-key blocks inside one cluster are written with the flag clear and the
/// block times relative to the cluster may go negative (B-frame order).
#[test]
fn test_writer_out_of_order_times_inside_a_cluster() {
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), true, &[vp9_meta()]).unwrap();
    w.write_block(0, 100, 33, true, &[1]).unwrap();
    w.write_block(0, 166, 33, false, &[2]).unwrap();
    w.write_block(0, 133, 33, false, &[3]).unwrap();
    let mut out = w.finish().unwrap();
    let t = &read_tracks(&mut out).unwrap()[0];
    let times: Vec<i64> = t.samples.iter().map(|s| s.dts).collect();
    assert_eq!(times, [100, 166, 133]);
    assert!(t.samples[0].sync && !t.samples[1].sync);
}

/// Regression (found by the `mkv_read` fuzz target): a segment whose declared
/// size ends before its first child starts made `elem_end - body` underflow.
/// The element is now refused as malformed.
#[test]
fn test_child_starting_past_the_segment_end_is_malformed() {
    let bytes = fixture_bytes("fuzz/mkv_read/regression-child-past-segment-end");
    assert!(matches!(read(bytes), Err(MuxError::Malformed(_))));
}
