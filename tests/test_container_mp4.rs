//! The MP4 reader and writer: real fixtures (progressive and fragmented, AVC,
//! AV1, AAC, Opus), hand-built files for every box variant, and hostile input.

mod common;
use common::container::*;
use common::fixture_bytes;
use std::io::Cursor;
use telluride::container::mp4_read::{find, opus_head_from_dops, parse_esds, read_tracks, Boxes};
use telluride::container::mp4_write::{Mp4Writer, SampleMeta};
use telluride::container::{Codec, MuxError, Track, TrackKind, TrackMeta};

fn read(bytes: Vec<u8>) -> Result<Vec<Track>, MuxError> {
    read_tracks(&mut Cursor::new(bytes))
}

fn fixture_tracks(name: &str) -> Vec<Track> {
    read(fixture_bytes(&format!("container/{name}"))).unwrap()
}

/// The progressive AVC fixture: one 64x64 video track of 20 samples, key
/// frames flagged, B-frame composition offsets present, an `avcC` config.
#[test]
fn test_progressive_avc_fixture_is_read() {
    let tracks = fixture_tracks("v_h264.mp4");
    assert_eq!(tracks.len(), 1);
    let t = &tracks[0];
    assert_eq!(t.meta.kind, TrackKind::Video);
    assert_eq!(t.meta.codec, Codec::H264);
    assert_eq!((t.meta.width, t.meta.height), (64, 64));
    assert_eq!(t.samples.len(), 20);
    assert!(t.samples[0].sync);
    assert!(t.samples.iter().any(|s| !s.sync));
    assert!(
        t.samples.iter().any(|s| s.cto != 0),
        "B-frames have composition offsets"
    );
    assert_eq!(t.meta.config[0], 1, "avcC version");
    assert!(t.meta.mp4_entry.is_some());
    let total: i64 = t.samples.iter().map(|s| i64::from(s.dur)).sum();
    assert_eq!(
        total,
        i64::from(t.meta.timescale) * 2,
        "two seconds of video"
    );
}

/// The fragmented AVC fixture reads to the same frame count and sizes' sum as
/// the progressive one (two encodes of the same input).
#[test]
fn test_fragmented_avc_fixture_is_read_like_the_progressive_one() {
    let frag = &fixture_tracks("v_h264_frag.mp4")[0];
    let prog = &fixture_tracks("v_h264.mp4")[0];
    assert_eq!(frag.samples.len(), prog.samples.len());
    assert_eq!(frag.meta.codec, Codec::H264);
    assert!(frag.samples[0].sync);
    let syncs = |t: &Track| t.samples.iter().filter(|s| s.sync).count();
    assert_eq!(syncs(frag), syncs(prog));
    assert!(frag
        .samples
        .windows(2)
        .all(|w| w[1].dts == w[0].dts + i64::from(w[0].dur)));
}

/// AAC in `.m4a`, progressive and fragmented: the config is the 2-byte
/// AudioSpecificConfig and every packet is 1024 samples.
#[test]
fn test_aac_fixtures_are_read() {
    for name in ["a_aac.m4a", "a_aac_frag.m4a"] {
        let t = &fixture_tracks(name)[0];
        assert_eq!(t.meta.kind, TrackKind::Audio, "{name}");
        assert_eq!(t.meta.codec, Codec::Aac, "{name}");
        assert!(t.meta.config.len() >= 2, "{name}: AudioSpecificConfig");
        assert_eq!((t.meta.channels, t.meta.sample_rate), (1, 22050), "{name}");
        assert!(
            t.samples.len() >= 44 && t.samples.iter().all(|s| s.sync && s.dur <= 1024),
            "{name}"
        );
    }
}

/// AV1 and Opus sample entries are recognised; Opus gets an OpusHead config.
#[test]
fn test_av1_and_opus_entries_are_mapped() {
    let av1 = &fixture_tracks("v_av1.mp4")[0];
    assert_eq!(av1.meta.codec, Codec::Av1);
    assert_eq!(av1.meta.config[0] & 0x80, 0x80, "av1C marker bit");
    let opus = &fixture_tracks("a_opus.mp4")[0];
    assert_eq!(opus.meta.codec, Codec::Opus);
    assert_eq!(&opus.meta.config[..8], b"OpusHead");
    assert!(opus.meta.codec_delay_ns > 0);
    assert_eq!(opus.meta.seek_preroll_ns, 80_000_000);
}

/// Every prefix of every fixture parses or fails with an error: no panics, no
/// huge allocations (the loop would be very slow otherwise).
#[test]
fn test_truncated_fixtures_never_panic() {
    for name in ["v_h264.mp4", "v_h264_frag.mp4", "a_aac.m4a", "a_opus.mp4"] {
        let bytes = fixture_bytes(&format!("container/{name}"));
        for n in (0..bytes.len()).step_by(7) {
            let _ = read(bytes[..n].to_vec());
        }
    }
}

/// Flipping any one byte of the headers of a fixture is survivable.
#[test]
fn test_corrupted_fixture_headers_never_panic() {
    let bytes = fixture_bytes("container/v_h264.mp4");
    for i in 0..bytes.len().min(900) {
        for x in [0x00u8, 0xFF, 0x80] {
            let mut b = bytes.clone();
            b[i] ^= x;
            let _ = read(b);
        }
    }
}

/// A hand-built progressive file: chunking, `stss`, a shorter last chunk and
/// the data each sample points at.
#[test]
fn test_hand_built_progressive_file_roundtrips_sample_tables() {
    let v = Prog::video(8, 5);
    let a = Prog::audio(7, 9);
    let tracks = read(progressive(&[v, a])).unwrap();
    assert_eq!(tracks.len(), 2);
    let bytes = progressive(&[Prog::video(8, 5), Prog::audio(7, 9)]);
    for (ti, t) in tracks.iter().enumerate() {
        for (i, s) in t.samples.iter().enumerate() {
            let at = s.offset as usize;
            let data = &bytes[at..at + s.size as usize];
            assert!(
                data.iter().all(|b| *b == fill(ti as u32 + 1, i)),
                "track {ti} sample {i}"
            );
        }
    }
    assert_eq!(tracks[0].samples.iter().filter(|s| s.sync).count(), 2);
    assert_eq!(tracks[0].samples[3].dts, 300);
    assert!(tracks[1].samples.iter().all(|s| s.sync));
}

/// 64-bit chunk offsets, a constant sample size and signed composition
/// offsets (ctts version 1) are all understood.
#[test]
fn test_co64_constant_size_and_signed_ctts() {
    let mut v = Prog::video(6, 4);
    v.co64 = true;
    v.constant_size = true;
    v.ctts_version = 1;
    for (i, s) in v.samples.iter_mut().enumerate() {
        s.cto = if i == 0 { -200 } else { 100 };
    }
    let t = &read(progressive(&[v])).unwrap()[0];
    assert_eq!(t.samples.len(), 6);
    assert_eq!(t.samples[0].cto, -200);
    assert_eq!(t.samples[1].cto, 100);
    assert!(t.samples.iter().all(|s| s.size == 4));
}

/// A version-0 `ctts` offset that does not fit a signed value is refused.
#[test]
fn test_unsigned_ctts_offset_too_large_is_malformed() {
    let mut v = Prog::video(2, 4);
    v.samples[0].cto = -1; // written as 0xFFFFFFFF in a version-0 table
    let e = read(progressive(&[v])).unwrap_err();
    assert!(matches!(e, MuxError::Malformed(_)), "{e}");
}

/// A leading empty edit becomes `delay` (rescaled to the track timescale) and
/// the first media edit `media_time`.
#[test]
fn test_edit_list_becomes_delay_and_media_time() {
    let mut a = Prog::audio(4, 3);
    a.edits = vec![(500, -1), (2000, 1024)];
    let t = &read(progressive(&[a])).unwrap()[0];
    assert_eq!(t.meta.media_time, 1024);
    assert_eq!(t.meta.delay, 22050, "500 ms at 44100 Hz");
}

/// Tracks that are neither video nor audio (text, hints) are skipped.
#[test]
fn test_other_handlers_are_skipped() {
    let mut text = Prog::audio(2, 3);
    text.handler = *b"text";
    let tracks = read(progressive(&[Prog::video(3, 4), text])).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].meta.kind, TrackKind::Video);
}

/// Sample entries this crate has no name for are kept verbatim as `Other`,
/// and the QuickTime sound description versions are skipped correctly.
#[test]
fn test_unknown_and_versioned_audio_entries() {
    let mut a = Prog::audio(2, 3);
    a.entry = audio_entry(b"ec-3", 0, 6, 48000, &bx(b"dec3", &[0; 5]));
    let t = &read(progressive(&[a])).unwrap()[0];
    assert_eq!(t.meta.codec, Codec::Other);
    assert_eq!(t.meta.channels, 6);
    assert_eq!(t.meta.sample_rate, 48000);
    for version in [1u16, 2] {
        let mut a = Prog::audio(2, 3);
        a.entry = audio_entry(b"mp4a", version, 2, 44100, &esds(0x40, &[0x12, 0x10]));
        let t = &read(progressive(&[a])).unwrap()[0];
        assert_eq!(t.meta.codec, Codec::Aac, "version {version}");
    }
}

/// `mp4a` with an MP3 object type is MP3, with an unknown one stays Other, and
/// a missing `esds` leaves the entry unmapped.
#[test]
fn test_mp4a_object_types() {
    let cases: [(Vec<u8>, Codec); 3] = [
        (esds(0x6B, &[1]), Codec::Mp3),
        (esds(0x20, &[1]), Codec::Other),
        (bx(b"free", &[]), Codec::Other),
    ];
    for (child, want) in cases {
        let mut a = Prog::audio(2, 3);
        a.entry = audio_entry(b"mp4a", 0, 2, 44100, &child);
        assert_eq!(read(progressive(&[a])).unwrap()[0].meta.codec, want);
    }
}

/// HEVC, VP9 and VP8 sample entries.
#[test]
fn test_video_entry_kinds() {
    for (kind, child, want) in [
        (b"hvc1", b"hvcC", Codec::H265),
        (b"hev1", b"hvcC", Codec::H265),
        (b"vp09", b"vpcC", Codec::Vp9),
        (b"vp08", b"vpcC", Codec::Vp8),
        (b"avc3", b"avcC", Codec::H264),
        (b"avc1", b"zzzz", Codec::Other),
        (b"mp4v", b"esds", Codec::Other),
    ] {
        let mut v = Prog::video(2, 3);
        v.entry = video_entry(kind, child, 32, 32);
        assert_eq!(
            read(progressive(&[v])).unwrap()[0].meta.codec,
            want,
            "{kind:?}"
        );
    }
}

fn dops(channels: u8, family: u8, mapping: &[u8]) -> Vec<u8> {
    let mut d = vec![0, channels, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, family];
    d.extend_from_slice(mapping);
    d
}

/// `dOps` converts to a little-endian OpusHead, with the channel mapping table
/// when the family needs one, and short input is refused.
#[test]
fn test_opus_head_from_dops() {
    let head = opus_head_from_dops(&dops(2, 0, &[])).unwrap();
    assert_eq!(head.len(), 19);
    assert_eq!(&head[12..16], &48000u32.to_le_bytes());
    let head = opus_head_from_dops(&dops(6, 1, &[4, 2, 0, 4, 1, 2, 3, 5])).unwrap();
    assert_eq!(head.len(), 19 + 8);
    assert!(opus_head_from_dops(&dops(6, 1, &[4])).is_none());
    assert!(opus_head_from_dops(&[0, 2]).is_none());
}

/// The `esds` parser follows optional ES descriptor fields and refuses
/// truncated or mis-tagged descriptors.
#[test]
fn test_parse_esds_variants() {
    let plain = esds(0x40, &[0x12, 0x10]);
    let payload = &plain[8..];
    assert_eq!(parse_esds(payload), Some((0x40, vec![0x12, 0x10])));
    // ES_Descr with stream dependence (0x80), URL (0x40) and OCR (0x20) flags
    let dec_specific = [5u8, 2, 0x12, 0x10];
    let mut dec = vec![0x40u8, 0x15, 0, 0, 0];
    dec.extend([0u8; 8]);
    dec.extend(dec_specific);
    let dec = [&[4u8, dec.len() as u8][..], &dec].concat();
    let mut es = vec![0u8, 1, 0xE0, 0, 0, 2, b'u', b'r', 0, 0];
    es.extend(&dec);
    let body = [&[0u8; 4][..], &[3, es.len() as u8][..], &es].concat();
    assert_eq!(parse_esds(&body), Some((0x40, vec![0x12, 0x10])));
    assert_eq!(parse_esds(&[0, 0, 0, 0, 9, 1, 0]), None);
    assert_eq!(
        parse_esds(&[0, 0, 0, 0, 3, 0x81, 0x80, 0x80, 0x80, 0x80, 1]),
        None
    );
    assert_eq!(parse_esds(&[0, 0, 0, 0, 3, 3, 0, 0, 0]), None);
    assert_eq!(parse_esds(&[]), None);
}

/// A tiny fragmented file: `trex` defaults, per-sample fields, `tfdt`, and a
/// second fragment that jumps forward (a skipped fragment).
fn fragmented(trun_flags: u32, base_offset: Option<u64>, tfdt_second: u32) -> Vec<u8> {
    let entry = video_entry(b"avc1", b"avcC", 16, 16);
    let tkhd = full(b"tkhd", 0, 3, &cat(&[&[0; 8], &b32(1), &[0; 68]]));
    let mdhd = full(
        b"mdhd",
        0,
        0,
        &cat(&[&[0; 8], &b32(1000), &b32(0), &[0; 4]]),
    );
    let hdlr = full(b"hdlr", 0, 0, &cat(&[&[0; 4], b"vide", &[0; 12], b"x\0"]));
    let stbl = bx(
        b"stbl",
        &cat(&[
            &full(b"stsd", 0, 0, &cat(&[&b32(1), &entry])),
            &full(b"stts", 0, 0, &b32(0)),
            &full(b"stsz", 0, 0, &cat(&[&b32(0), &b32(0)])),
            &full(b"stsc", 0, 0, &b32(0)),
            &full(b"stco", 0, 0, &b32(0)),
        ]),
    );
    let trak = bx(
        b"trak",
        &cat(&[
            &tkhd,
            &bx(b"mdia", &cat(&[&mdhd, &hdlr, &bx(b"minf", &stbl)])),
        ]),
    );
    let trex = full(
        b"trex",
        0,
        0,
        &cat(&[&b32(1), &b32(1), &b32(100), &b32(7), &b32(0x0001_0000)]),
    );
    let mvhd = full(
        b"mvhd",
        0,
        0,
        &cat(&[&[0; 8], &b32(1000), &b32(0), &[0; 80]]),
    );
    let moov = bx(b"moov", &cat(&[&mvhd, &trak, &bx(b"mvex", &trex)]));
    let mut out = cat(&[&bx(b"ftyp", b"iso5\0\0\0\0"), &moov]);
    for (n, tfdt) in [(0u32, 0u32), (1, tfdt_second)] {
        let tfhd_flags = if base_offset.is_some() { 0x1 } else { 0x20000 };
        let mut tfhd = b32(1);
        if let Some(b) = base_offset {
            tfhd = cat(&[&tfhd, &b.to_be_bytes()]);
        }
        let tfdt_box = full(b"tfdt", 0, 0, &b32(tfdt));
        let per = [0x100u32, 0x200, 0x400, 0x800]
            .iter()
            .filter(|b| trun_flags & **b != 0)
            .count();
        let mut trun = b32(3);
        if trun_flags & 0x1 != 0 {
            trun.extend(b32(0)); // patched below
        }
        if trun_flags & 0x4 != 0 {
            trun.extend(b32(0x0200_0000));
        }
        for i in 0..3u32 {
            if trun_flags & 0x100 != 0 {
                trun.extend(b32(100));
            }
            if trun_flags & 0x200 != 0 {
                trun.extend(b32(4 + i));
            }
            if trun_flags & 0x400 != 0 {
                trun.extend(b32(if i == 0 { 0 } else { 0x0001_0000 }));
            }
            if trun_flags & 0x800 != 0 {
                trun.extend(b32(10 * i));
            }
        }
        let _ = per;
        let build = |off: u32| {
            let mut t = trun.clone();
            if trun_flags & 0x1 != 0 {
                t[4..8].copy_from_slice(&b32(off));
            }
            let traf = bx(
                b"traf",
                &cat(&[
                    &full(b"tfhd", 0, tfhd_flags, &tfhd),
                    &tfdt_box,
                    &full(b"trun", 0, trun_flags, &t),
                ]),
            );
            bx(b"moof", &cat(&[&full(b"mfhd", 0, 0, &b32(n + 1)), &traf]))
        };
        let moof_len = build(0).len() as u32;
        let moof = build(moof_len + 8);
        let sizes_present = trun_flags & 0x200 != 0;
        let data: Vec<u8> = (0..3u32)
            .flat_map(|i| vec![n as u8 + 1; if sizes_present { 4 + i } else { 7 } as usize])
            .collect();
        out.extend(moof);
        out.extend(bx(b"mdat", &data));
    }
    out
}

/// `trex` defaults plus per-sample duration, size, flags and offsets in the
/// `trun`, with `moof`-relative data offsets.
#[test]
fn test_fragmented_trun_with_all_fields() {
    let t = &read(fragmented(0x1 | 0x100 | 0x200 | 0x400 | 0x800, None, 300)).unwrap()[0];
    assert_eq!(t.samples.len(), 6);
    assert_eq!(t.samples[0].size, 4);
    assert!(t.samples[0].sync && !t.samples[1].sync);
    assert_eq!(t.samples[2].cto, 20);
    assert_eq!(t.samples[3].dts, 300, "tfdt of the second fragment");
}

/// Defaults from `trex`, `first_sample_flags` and no data offset (the data
/// follows the previous run).
#[test]
fn test_fragmented_trun_uses_trex_defaults_and_first_sample_flags() {
    let bytes = fragmented(0x4, None, 300);
    // trun without data_offset: data starts at the moof start (base), which is
    // not where the mdat is, so only the table is checked, not the bytes
    let r = read(bytes);
    // sizes come from trex (7), offsets from the moof start: they fit the file
    let t = &r.unwrap()[0];
    assert_eq!(t.samples.len(), 6);
    assert!(t.samples.iter().all(|s| s.size == 7));
    assert!(
        t.samples[0].sync,
        "first_sample_flags clears the non-sync bit"
    );
    assert!(
        !t.samples[1].sync,
        "trex default flags 0x10000 mark a non-sync sample"
    );
}

/// An explicit `base_data_offset` in `tfhd` is honoured.
#[test]
fn test_fragmented_base_data_offset() {
    let t = &read(fragmented(0x1 | 0x100 | 0x200, Some(0), 300)).unwrap()[0];
    // data offsets count from the start of the file, not from the moof
    let moof_len = 8 + 16 + 8 + (4 + 8) + 20 + (8 + 4 + 4 + 4 + 3 * 8);
    assert!(t.samples[0].offset < 100 + moof_len as u64);
}

/// A `tfdt` that jumps forward stretches the previous sample so the timeline
/// has no hole; one that goes backwards is ignored.
#[test]
fn test_tfdt_gap_stretches_the_last_sample() {
    let t = &read(fragmented(0x1 | 0x100 | 0x200, None, 450)).unwrap()[0];
    assert_eq!(t.samples[2].dur, 100 + 150);
    assert_eq!(t.samples[3].dts, 450);
    let back = &read(fragmented(0x1 | 0x100 | 0x200, None, 50)).unwrap()[0];
    assert_eq!(
        back.samples[3].dts, 300,
        "an overlapping tfdt does not rewind"
    );
}

fn first(bytes: &[u8], kind: &[u8; 4]) -> usize {
    bytes.windows(4).position(|w| w == kind).unwrap() - 4
}

/// Structural errors: no `moov`, a `moof` before it, a box that overruns, a
/// box smaller than its header, a cut `moov`, `stz2`.
#[test]
fn test_structural_errors() {
    assert!(read(bx(b"ftyp", b"isom")).is_err(), "no moov");
    let frag = fragmented(0x1 | 0x100 | 0x200, None, 300);
    let moof_at = first(&frag, b"moof");
    let moov_at = first(&frag, b"moov");
    let moof_first = cat(&[
        &frag[..moov_at][..first(&frag, b"ftyp") + 16],
        &frag[moof_at..moof_at + 100],
    ]);
    let _ = moof_first;
    let mut moof_before_moov = frag[..moov_at].to_vec();
    moof_before_moov.extend(&frag[moof_at..]);
    assert!(read(moof_before_moov).is_err());
    let prog = progressive(&[Prog::video(3, 4)]);
    let cut = &prog[..prog.len() - 10];
    assert!(read(cut.to_vec()).is_err(), "moov cut off");
    let mut small = prog.clone();
    let at = first(&small, b"moov");
    small[at..at + 4].copy_from_slice(&4u32.to_be_bytes());
    assert!(read(small).is_err(), "box smaller than its header");
    let mut stz2 = prog.clone();
    let at = first(&stz2, b"stsz");
    stz2[at + 4..at + 8].copy_from_slice(b"stz2");
    let e = read(stz2).unwrap_err();
    assert!(matches!(e, MuxError::Unsupported(_)), "{e}");
}

/// Large (`size == 1`) and to-end-of-file (`size == 0`) box headers, and a
/// truncated `mdat` (a partial download): the tables still describe samples
/// that are inside the file, and samples beyond it are refused.
#[test]
fn test_box_size_forms_and_truncated_mdat() {
    let prog = progressive(&[Prog::video(3, 4)]);
    let mdat_at = first(&prog, b"mdat");
    let mdat_len = u32::from_be_bytes(prog[mdat_at..mdat_at + 4].try_into().unwrap()) as usize;
    // rewrite mdat with a 64-bit size
    let mut large = prog[..mdat_at].to_vec();
    large.extend(b32(1));
    large.extend(b"mdat");
    large.extend(((mdat_len + 8) as u64).to_be_bytes());
    large.extend(&prog[mdat_at + 8..]);
    // chunk offsets moved by 8: rebuild by patching stco
    let shifted = {
        let mut b = large.clone();
        let at = first(&b, b"stco");
        let n = u32::from_be_bytes(b[at + 12..at + 16].try_into().unwrap()) as usize;
        for i in 0..n {
            let p = at + 16 + i * 4;
            let o = u32::from_be_bytes(b[p..p + 4].try_into().unwrap()) + 8;
            b[p..p + 4].copy_from_slice(&o.to_be_bytes());
        }
        b
    };
    assert_eq!(read(shifted).unwrap()[0].samples.len(), 3);
    // a trailing box with size 0 runs to the end of the file
    let mut zero = prog.clone();
    zero.extend(b32(0));
    zero.extend(b"free");
    zero.extend([1, 2, 3]);
    assert_eq!(read(zero).unwrap()[0].samples.len(), 3);
    // moov first, mdat cut short: samples past the end are refused
    let moov_at = first(&prog, b"moov");
    let mut cut = prog[..moov_at - 6].to_vec();
    cut.extend(&prog[moov_at..]);
    cut[mdat_at..mdat_at + 4].copy_from_slice(&(mdat_len as u32).to_be_bytes());
    assert!(read(cut).is_err());
    // a box header cut after 8 bytes of a 16-byte large header
    let mut stub = bx(b"ftyp", b"isom");
    stub.extend(b32(1));
    stub.extend(b"free");
    assert!(read(stub).is_err());
}

/// Table counts larger than their boxes, and more samples than the cap, are
/// refused before anything is allocated.
#[test]
fn test_table_counts_are_validated() {
    let prog = progressive(&[Prog::video(3, 4)]);
    for kind in [b"stsz", b"stts", b"stsc", b"stco", b"stss"] {
        let mut b = prog.clone();
        let at = first(&b, kind);
        // entry_count (or sample_count for stsz) = u32::MAX
        let off = if kind == b"stsz" { at + 16 } else { at + 12 };
        b[off..off + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(b).is_err(), "{}", String::from_utf8_lossy(kind));
    }
    let mut constant = Prog::video(3, 4);
    constant.constant_size = true;
    let mut b = progressive(&[constant]);
    let at = first(&b, b"stsz");
    b[at + 16..at + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(read(b).is_err(), "constant-size sample count over the cap");
}

/// A track without samples (an empty `moov`-only init segment) is dropped.
#[test]
fn test_tracks_without_samples_are_dropped() {
    let mut v = Prog::video(1, 4);
    v.samples.clear();
    // an empty table can't be built by `progressive` (chunks), so cut the
    // fragmented init segment instead
    let frag = fragmented(0x1 | 0x100 | 0x200, None, 300);
    let moof_at = first(&frag, b"moof");
    let tracks = read(frag[..moof_at].to_vec()).unwrap();
    assert!(tracks.is_empty());
}

/// `Boxes` and `find` on malformed slices end instead of looping.
#[test]
fn test_box_iteration_is_total() {
    assert_eq!(Boxes::new(&[0, 0, 0]).count(), 1);
    assert!(Boxes::new(&[0, 0, 0, 3, b'a', b'b', b'c', b'd'])
        .next()
        .unwrap()
        .is_err());
    assert!(Boxes::new(&[0, 0, 0, 1, b'a', b'b', b'c', b'd', 0, 0])
        .next()
        .unwrap()
        .is_err());
    assert!(Boxes::new(&[]).next().is_none());
    assert!(find(&[0, 0, 0, 40, b'a', b'b', b'c', b'd'], b"zzzz").is_err());
}

// ---- writer ------------------------------------------------------------------

fn aac_meta() -> TrackMeta {
    let mut m = TrackMeta::new(TrackKind::Audio, Codec::Aac, 44100);
    m.config = vec![0x12, 0x10];
    m.channels = 2;
    m.sample_rate = 44100;
    m
}

/// Samples written come back in order with their sizes, durations and sync
/// flags; chunks of about a second are formed.
#[test]
fn test_writer_roundtrip_with_chunking_and_stss() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    let mut v = TrackMeta::new(TrackKind::Video, Codec::H264, 1000);
    v.config = vec![1, 66, 0xC0, 10, 0xFF, 0xE1, 0, 1, 0x67, 1, 0, 1, 0x68];
    v.width = 32;
    v.height = 16;
    let vt = w.add_track(v).unwrap();
    let at = w.add_track(aac_meta()).unwrap();
    for i in 0..30i64 {
        let m = SampleMeta {
            dts: i * 100,
            cto: if i % 3 == 0 { 0 } else { 50 },
            dur: 100,
            sync: i % 10 == 0,
        };
        w.write_sample(vt, m, &vec![i as u8; 20 + i as usize])
            .unwrap();
        let a = SampleMeta {
            dts: i * 4410,
            cto: 0,
            dur: 4410,
            sync: true,
        };
        w.write_sample(at, a, &[i as u8; 3]).unwrap();
    }
    let mut out = w.finish().unwrap();
    let tracks = read_tracks(&mut out).unwrap();
    assert_eq!(tracks.len(), 2);
    let v = &tracks[0];
    assert_eq!(v.samples.len(), 30);
    assert_eq!(v.samples.iter().filter(|s| s.sync).count(), 3);
    assert_eq!(v.samples[4].cto, 50);
    assert_eq!((v.meta.width, v.meta.height), (32, 16));
    assert_eq!(v.meta.codec, Codec::H264);
    let bytes = out.into_inner();
    for (i, s) in v.samples.iter().enumerate() {
        let d = &bytes[s.offset as usize..s.offset as usize + s.size as usize];
        assert!(d.iter().all(|b| *b == i as u8));
    }
}

/// A timeline that starts late (MPEG-TS style) and a track that starts later
/// than the other become empty edits; reading them back gives the delays.
#[test]
fn test_writer_edit_lists_for_late_starts() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    let a = w.add_track(aac_meta()).unwrap();
    let mut v = TrackMeta::new(TrackKind::Video, Codec::H264, 90000);
    v.config = vec![1, 66, 0xC0, 10, 0xFF, 0xE1, 0, 1, 0x67, 1, 0, 1, 0x68];
    let vt = w.add_track(v).unwrap();
    // audio starts at 10 s, video at 10.5 s (absolute clocks)
    for i in 0..5 {
        w.write_sample(
            a,
            SampleMeta {
                dts: 441_000 + i * 1024,
                cto: 0,
                dur: 1024,
                sync: true,
            },
            &[1],
        )
        .unwrap();
        w.write_sample(
            vt,
            SampleMeta {
                dts: 945_000 + i * 3000,
                cto: 6000,
                dur: 3000,
                sync: i == 0,
            },
            &[2],
        )
        .unwrap();
    }
    let mut out = w.finish().unwrap();
    let tracks = read_tracks(&mut out).unwrap();
    let (audio, video) = (&tracks[0], &tracks[1]);
    assert_eq!(
        audio.meta.delay, 0,
        "the earliest presentation time is the origin"
    );
    assert_eq!(audio.meta.media_time, 0);
    // video: 0.5 s later plus its 6000-tick (66 ms) B-frame delay trimmed
    let ms = |ticks: i64, ts: i64| ticks * 1000 / ts;
    assert!(
        (ms(video.meta.delay, 90000) - 566).abs() <= 1,
        "empty edit until the first frame shows"
    );
    assert_eq!(
        ms(video.meta.media_time, 90000),
        66,
        "the B-frame delay is skipped in the media"
    );
}

/// Writers refuse what they cannot represent and report misuse as errors.
#[test]
fn test_writer_errors() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    assert!(w
        .write_sample(
            0,
            SampleMeta {
                dts: 0,
                cto: 0,
                dur: 1,
                sync: true
            },
            &[1]
        )
        .is_err());
    let unknown = TrackMeta::new(TrackKind::Video, Codec::Vp9, 1000);
    assert!(matches!(
        w.add_track(unknown),
        Err(MuxError::Unsupported(_))
    ));
    assert!(matches!(
        Mp4Writer::new(Cursor::new(Vec::new())).unwrap().finish(),
        Err(MuxError::Malformed(_))
    ));
}

/// A video track needs an `avcC`; an AAC track needs a short config.
#[test]
fn test_writer_synthesised_entries_need_configs() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    assert!(w
        .add_track(TrackMeta::new(TrackKind::Video, Codec::H264, 90000))
        .is_err());
    let mut aac = aac_meta();
    aac.config = vec![0; 200];
    assert!(w.add_track(aac).is_err());
}

/// Very large offsets switch the chunk table to `co64` and long tracks use a
/// 64-bit `mdhd`: exercised by a writer that never really wrote 4 GiB, by
/// reading a hand-built `co64` instead (see `test_co64_constant_size_and_signed_ctts`);
/// here the 64-bit `mdhd` path: a track whose duration exceeds 32 bits.
#[test]
fn test_writer_wide_media_duration() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    let a = w.add_track(aac_meta()).unwrap();
    w.write_sample(
        a,
        SampleMeta {
            dts: 0,
            cto: 0,
            dur: u32::MAX,
            sync: true,
        },
        &[1],
    )
    .unwrap();
    w.write_sample(
        a,
        SampleMeta {
            dts: i64::from(u32::MAX),
            cto: 0,
            dur: u32::MAX,
            sync: true,
        },
        &[1],
    )
    .unwrap();
    let mut out = w.finish().unwrap();
    let t = &read_tracks(&mut out).unwrap()[0];
    assert_eq!(t.samples.len(), 2);
}

/// Merging an mp4 whose track has no sample entry of its own (made by the
/// MPEG-TS path) is covered in test_container_ts.rs; here the generic
/// reader sees `mp4_entry` on everything it reads.
#[test]
fn test_every_track_read_keeps_its_sample_entry() {
    for name in ["v_h264.mp4", "a_aac.m4a", "v_av1.mp4", "a_opus.mp4"] {
        assert!(fixture_tracks(name)[0].meta.mp4_entry.is_some(), "{name}");
    }
}

/// Regression (found by the `mp4_read` fuzz target): a non-sync sample of an
/// audio track lost its flag on the way through the writer, because `stss`
/// was only written for video. Any track with a non-sync sample gets one.
#[test]
fn test_non_sync_audio_samples_keep_their_flag_through_the_writer() {
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
    let a = w.add_track(aac_meta()).unwrap();
    for (i, sync) in [true, false, true].into_iter().enumerate() {
        let m = SampleMeta {
            dts: i as i64 * 1024,
            cto: 0,
            dur: 1024,
            sync,
        };
        w.write_sample(a, m, &[1, 2]).unwrap();
    }
    let mut out = w.finish().unwrap();
    let t = &read_tracks(&mut out).unwrap()[0];
    assert_eq!(
        t.samples.iter().map(|s| s.sync).collect::<Vec<_>>(),
        [true, false, true]
    );
}
