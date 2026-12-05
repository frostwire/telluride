//! The MPEG-TS demuxer and the H.264 helpers behind the HLS remux: a real
//! ffmpeg-made stream, hand-built transport streams for every branch, and
//! hostile input.

mod common;
use common::container::*;
use common::fixture_bytes;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use telluride::container::avc::{avcc_record, nal_type, parse_sps, split_annexb, Sps};
use telluride::container::ts::{looks_like_mpegts, remux, unwrap_ts};
use telluride::container::{demux, Codec, MuxError, Track, TrackKind};

fn run(ts: &[u8]) -> Result<Vec<u8>, MuxError> {
    remux(ts, Cursor::new(Vec::new())).map(Cursor::into_inner)
}

fn tracks(mp4: &[u8]) -> Vec<Track> {
    demux(&mut Cursor::new(mp4.to_vec())).unwrap().1
}

/// SPS and PPS NAL units of the AVC fixture (what a TS stream carries
/// in-band).
fn parameter_sets() -> (Vec<u8>, Vec<u8>) {
    let t = &tracks(&fixture_bytes("container/v_h264.mp4"))[0];
    let c = &t.meta.config;
    let sps_len = u16::from_be_bytes([c[6], c[7]]) as usize;
    let sps = c[8..8 + sps_len].to_vec();
    let at = 8 + sps_len;
    let pps_len = u16::from_be_bytes([c[at + 1], c[at + 2]]) as usize;
    (sps, c[at + 3..at + 3 + pps_len].to_vec())
}

const V_PID: u16 = 0x100;
const A_PID: u16 = 0x101;

/// A video access unit: IDR (with parameter sets) or a delta frame.
fn au(idr: bool, tag: u8) -> Vec<u8> {
    let (sps, pps) = parameter_sets();
    let delimiter = [0x09u8, 0xF0];
    let slice: Vec<u8> = std::iter::once(if idr { 0x65 } else { 0x41 })
        .chain([0x88, tag, tag, tag, tag])
        .collect();
    if idr {
        annexb(&[&delimiter, &sps, &pps, &slice])
    } else {
        annexb(&[&delimiter, &slice])
    }
}

struct Stream {
    out: Vec<u8>,
    cc: [u8; 2],
}

impl Stream {
    fn new(streams: &[(u8, u16, Vec<u8>)]) -> Stream {
        let mut out = pat(0x1000);
        out.extend(pmt(0x1000, streams));
        Stream { out, cc: [0; 2] }
    }
    fn video(&mut self, pts: i64, dts: i64, data: &[u8]) {
        let p = pes(0xE0, pts, Some(dts), data);
        self.out.extend(ts_packets(V_PID, &p, &mut self.cc[0]));
    }
    fn audio(&mut self, pts: i64, frames: &[Vec<u8>]) {
        let p = pes(0xC0, pts, None, &frames.concat());
        self.out.extend(ts_packets(A_PID, &p, &mut self.cc[1]));
    }
}

fn av_stream() -> Stream {
    Stream::new(&[(0x1B, V_PID, vec![]), (0x0F, A_PID, vec![])])
}

/// The ffmpeg-made stream: H.264 20 frames with B-frames, AAC 45 frames; the
/// result decodes (ffprobe/ffmpeg oracle when installed) and has the same
/// frame counts as ffmpeg's own remux.
#[test]
fn test_fixture_stream_is_remuxed() {
    let out = run(&fixture_bytes("container/av_h264_aac.ts")).unwrap();
    let t = tracks(&out);
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].meta.codec, Codec::H264);
    assert_eq!((t[0].meta.width, t[0].meta.height), (64, 64));
    assert_eq!(t[0].samples.len(), 20);
    assert!(t[0].samples[0].sync);
    assert_eq!(t[0].meta.timescale, 90_000);
    assert!(
        t[0].samples.iter().any(|s| s.cto > 0),
        "B-frame reordering is kept"
    );
    assert_eq!(t[1].meta.codec, Codec::Aac);
    assert_eq!((t[1].meta.channels, t[1].meta.sample_rate), (1, 22050));
    assert_eq!(t[1].samples.len(), 45);
    assert!(t[1].samples.iter().all(|s| s.dur == 1024));
    assert_eq!(t[1].meta.config.len(), 2);
}

fn which(tool: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|d| Path::new(d).join(tool))
        .find(|p| p.is_file())
}

/// ffmpeg reads our MP4: both codecs, the frame counts of its own remux, a
/// clean decode, and the A/V offset of the source.
#[test]
fn test_remux_agrees_with_ffmpeg() {
    let (Some(ffmpeg), Some(ffprobe)) = (which("ffmpeg"), which("ffprobe")) else {
        eprintln!("skipped: ffmpeg/ffprobe are not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("telluride-ts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.ts");
    std::fs::write(&src, fixture_bytes("container/av_h264_aac.ts")).unwrap();
    let ours = dir.join("ours.mp4");
    telluride::container::remux_ts_file(&src, &ours).unwrap();
    let theirs = dir.join("theirs.mp4");
    assert!(Command::new(&ffmpeg)
        .args(["-y", "-v", "error", "-i"])
        .arg(&src)
        .args(["-c", "copy", "-bsf:a", "aac_adtstoasc", "-f", "mp4"])
        .arg(&theirs)
        .stdin(Stdio::null())
        .status()
        .unwrap()
        .success());
    let probe = |f: &Path| {
        let o = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                "stream=codec_name,nb_read_frames,start_time",
                "-of",
                "csv=p=0",
            ])
            .arg(f)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let (o, t) = (probe(&ours), probe(&theirs));
    assert_eq!(o.len(), 2);
    for (a, b) in o.iter().zip(&t) {
        let (a, b): (Vec<&str>, Vec<&str>) = (a.split(',').collect(), b.split(',').collect());
        assert_eq!(a[0], b[0], "codec");
        assert_eq!(a[2], b[2], "frame count");
        let (sa, sb): (f64, f64) = (a[1].parse().unwrap(), b[1].parse().unwrap());
        assert!((sa - sb).abs() < 0.002, "start time {sa} vs {sb}");
    }
    let decode = Command::new(&ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&ours)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        decode.status.success() && decode.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&decode.stderr)
    );
}

/// Hand-built stream: delimiters and parameter sets are removed from the
/// samples, NALs are length-prefixed, IDR frames are sync, and B-frame
/// timestamps give composition offsets.
#[test]
fn test_video_samples_are_avcc_with_sync_flags_and_offsets() {
    let mut s = av_stream();
    s.video(90_000 + 6000, 90_000, &au(true, 1));
    s.video(90_000 + 12_000, 90_000 + 3000, &au(false, 2));
    s.video(90_000 + 9000, 90_000 + 6000, &au(false, 3));
    let out = run(&s.out).unwrap();
    let t = &tracks(&out)[0];
    assert_eq!(t.samples.len(), 3);
    assert_eq!(
        t.samples.iter().map(|x| x.sync).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert_eq!(
        t.samples.iter().map(|x| x.cto).collect::<Vec<_>>(),
        [6000, 9000, 3000]
    );
    assert_eq!(
        t.samples.iter().map(|x| x.dur).collect::<Vec<_>>(),
        [3000, 3000, 3000],
        "the last repeats"
    );
    let data = &out[t.samples[1].offset as usize..][..t.samples[1].size as usize];
    assert_eq!(
        data,
        [0, 0, 0, 6, 0x41, 0x88, 2, 2, 2, 2],
        "length prefix, no delimiter"
    );
    let idr = &out[t.samples[0].offset as usize..][..t.samples[0].size as usize];
    assert_eq!(
        idr[4], 0x65,
        "the parameter sets live in the avcC, not in the sample"
    );
    assert_eq!(t.meta.config[0], 1);
}

/// Frames before the first IDR cannot be decoded and are dropped.
#[test]
fn test_leading_non_idr_frames_are_dropped() {
    let mut s = av_stream();
    s.video(1000, 1000, &au(false, 9));
    s.video(4000, 4000, &au(true, 1));
    s.video(7000, 7000, &au(false, 2));
    let t = &tracks(&run(&s.out).unwrap())[0];
    assert_eq!(t.samples.len(), 2);
    assert!(t.samples[0].sync);
}

/// A PES without DTS uses its PTS; a PES larger than a packet is reassembled;
/// timestamps that wrap at 2^33 stay increasing.
#[test]
fn test_large_pes_missing_dts_and_wraparound() {
    let mut s = av_stream();
    let wrap = 1i64 << 33;
    let big = {
        let (sps, pps) = parameter_sets();
        let mut slice = vec![0x65u8, 0x88];
        slice.extend((0..3000u32).map(|i| (i % 250) as u8 + 3));
        annexb(&[&sps, &pps, &slice])
    };
    let first = pes(0xE0, wrap - 3000, None, &big);
    s.out.extend(ts_packets(V_PID, &first, &mut s.cc[0]));
    s.video(3000, 3000, &au(false, 2));
    let t = &tracks(&run(&s.out).unwrap())[0];
    assert_eq!(t.samples.len(), 2);
    assert_eq!(t.samples[0].size, 4 + 2 + 3000);
    assert_eq!(
        t.samples[0].dur, 6000,
        "the wrap does not make the gap negative"
    );
}

/// ADTS frames: headers stripped, `AudioSpecificConfig` built, 1024 ticks
/// apart from the first PTS; a frame split across two PES packets is joined.
#[test]
fn test_audio_frames_and_split_frames() {
    let mut s = Stream::new(&[(0x0F, A_PID, vec![])]);
    let f = |n: u8| adts(&[n; 20]);
    let whole = f(1);
    let third = f(3);
    let (head, tail) = third.split_at(12);
    s.audio(90_000, &[whole.clone(), f(2), head.to_vec()]);
    s.audio(90_000 + 200, &[tail.to_vec(), f(4)]);
    let out = run(&s.out).unwrap();
    let t = &tracks(&out)[0];
    assert_eq!(t.meta.codec, Codec::Aac);
    assert_eq!(t.meta.config, [0x13, 0x88], "AAC-LC, 22.05 kHz, mono");
    assert_eq!(t.samples.len(), 4);
    assert_eq!(t.samples[0].dts, 0, "a lone track starts at zero");
    assert_eq!(t.samples[3].dts, 3 * 1024);
    let first = &out[t.samples[0].offset as usize..][..t.samples[0].size as usize];
    assert_eq!(first, [1u8; 20]);
    let joined = &out[t.samples[2].offset as usize..][..t.samples[2].size as usize];
    assert_eq!(joined, [3u8; 20]);
}

/// CRC-protected ADTS headers are nine bytes long.
#[test]
fn test_adts_with_crc() {
    let mut frame = adts(&[5; 10]);
    frame[1] = 0xF0; // protection_absent = 0
    let len = frame.len() + 2;
    frame[3] = (frame[3] & 0xFC) | ((len >> 11) as u8 & 3);
    frame[4] = (len >> 3) as u8;
    frame[5] = ((len & 7) as u8) << 5 | 0x1F;
    frame.splice(7..7, [0xAA, 0xBB]);
    let mut s = Stream::new(&[(0x0F, A_PID, vec![])]);
    s.audio(0, &[frame]);
    let out = run(&s.out).unwrap();
    let t = &tracks(&out)[0];
    assert_eq!(t.samples[0].size, 10);
}

/// Junk between packets is skipped by resynchronising on the sync byte.
#[test]
fn test_resync_after_garbage() {
    let mut s = av_stream();
    s.video(9000, 9000, &au(true, 1));
    let mut with_junk = vec![0xDE, 0xAD, 0xBE];
    with_junk.extend(&s.out[..188 * 3]);
    with_junk.extend([1, 2, 3, 4, 5]);
    with_junk.extend(&s.out[188 * 3..]);
    let t = &tracks(&run(&with_junk).unwrap())[0];
    assert_eq!(t.samples.len(), 1);
}

/// Transport-error packets are ignored, scrambled ones refuse the stream.
#[test]
fn test_transport_errors_and_scrambling() {
    let mut s = av_stream();
    s.video(9000, 9000, &au(true, 1));
    let mut bad = s.out.clone();
    let mut extra = vec![0u8; 188];
    extra[0] = 0x47;
    extra[1] = 0x80 | (V_PID >> 8) as u8;
    extra[2] = V_PID as u8;
    extra[3] = 0x10;
    bad.extend(extra);
    assert!(run(&bad).is_ok());
    let mut scrambled = s.out.clone();
    scrambled[188 * 2 + 3] |= 0x80;
    assert!(matches!(run(&scrambled), Err(MuxError::Unsupported(_))));
}

/// Streams with codecs outside the subset are refused by name, so the user
/// (and the log) can tell why ffmpeg was needed.
#[test]
fn test_unsupported_streams_are_named() {
    for (kind, desc, want) in [
        (0x24u8, vec![], "HEVC"),
        (0x02, vec![], "MPEG-1/2"),
        (0x10, vec![], "MPEG-4 Part 2"),
        (0x03, vec![], "MP3"),
        (0x11, vec![], "LATM"),
        (0x81, vec![], "AC-3"),
        (0x87, vec![], "E-AC-3"),
        (0x06, vec![0x6A, 0x00], "AC-3"),
        (0x06, vec![0x7A, 0x00], "E-AC-3"),
        (0x06, vec![0x7F, 0x01, 0x80], "Opus"),
    ] {
        let is_video = matches!(kind, 0x24 | 0x02 | 0x10);
        let streams = if is_video {
            vec![(kind, V_PID, desc.clone())]
        } else {
            vec![(0x1B, V_PID, vec![]), (kind, A_PID, desc.clone())]
        };
        let mut s = Stream::new(&streams);
        s.video(9000, 9000, &au(true, 1));
        match run(&s.out) {
            Err(MuxError::Unsupported(m)) => assert!(m.contains(want), "{m} should name {want}"),
            other => panic!("{want}: {other:?}"),
        }
    }
}

/// Extra streams are fine when a supported one exists: a second language in
/// AC-3 next to AAC, timed metadata, subtitles.
#[test]
fn test_unsupported_extras_next_to_supported_streams_are_ignored() {
    let mut s = Stream::new(&[
        (0x1B, V_PID, vec![]),
        (0x0F, A_PID, vec![]),
        (0x81, 0x102, vec![]),
        (0x15, 0x103, vec![]),
        (0x06, 0x104, vec![0x59, 0x01, 0x00]),
    ]);
    s.video(9000, 9000, &au(true, 1));
    s.audio(9000, &[adts(&[1; 8])]);
    assert_eq!(tracks(&run(&s.out).unwrap()).len(), 2);
}

/// Audio-only and video-only programs work; a program with neither is an error.
#[test]
fn test_single_stream_programs() {
    let mut s = Stream::new(&[(0x0F, A_PID, vec![])]);
    s.audio(0, &[adts(&[1; 8]), adts(&[2; 8])]);
    let t = tracks(&run(&s.out).unwrap());
    assert_eq!((t.len(), t[0].meta.kind), (1, TrackKind::Audio));
    let mut s = Stream::new(&[(0x1B, V_PID, vec![])]);
    s.video(0, 0, &au(true, 1));
    let t = tracks(&run(&s.out).unwrap());
    assert_eq!((t.len(), t[0].meta.kind), (1, TrackKind::Video));
    let s = Stream::new(&[(0x15, 0x103, vec![])]);
    assert!(matches!(run(&s.out), Err(MuxError::Malformed(_))));
}

/// AAC that cannot be described by an `AudioSpecificConfig` is refused.
#[test]
fn test_aac_with_unusable_headers() {
    let mut frame = adts(&[1; 8]);
    frame[2] = (frame[2] & 0xC3) | (13 << 2); // frequency index 13: reserved
    let mut s = Stream::new(&[(0x0F, A_PID, vec![])]);
    s.audio(0, &[frame]);
    assert!(matches!(run(&s.out), Err(MuxError::Unsupported(_))));
    let mut frame = adts(&[1; 8]);
    frame[2] &= !1;
    frame[3] &= 0x3F; // channel configuration 0: the layout is in-band
    let mut s = Stream::new(&[(0x0F, A_PID, vec![])]);
    s.audio(0, &[frame]);
    assert!(matches!(run(&s.out), Err(MuxError::Unsupported(_))));
}

/// Malformed programs: no packets, no PMT, a PMT without parameter sets, an
/// unreadable SPS.
#[test]
fn test_malformed_transport_streams() {
    assert!(run(b"").is_err());
    assert!(run(&[0u8; 5000]).is_err(), "no sync byte anywhere");
    assert!(run(&pat(0x1000)).is_err(), "no PMT");
    assert!(run(&{
        let mut s = Stream::new(&[]);
        s.video(0, 0, &au(true, 1));
        s.out
    })
    .is_err());
    let (_, pps) = parameter_sets();
    let idr = [0x65u8, 0x88, 1];
    let mut s = Stream::new(&[(0x1B, V_PID, vec![])]);
    s.video(0, 0, &annexb(&[&idr]));
    assert!(
        matches!(run(&s.out), Err(MuxError::Malformed(m)) if m.contains("sequence parameter set"))
    );
    let mut s = Stream::new(&[(0x1B, V_PID, vec![])]);
    s.video(0, 0, &annexb(&[&[0x67, 0x42, 0xC0, 0x0A][..], &pps, &idr]));
    assert!(matches!(run(&s.out), Err(MuxError::Malformed(_))));
    let (sps, _) = parameter_sets();
    let mut s = Stream::new(&[(0x1B, V_PID, vec![])]);
    s.video(0, 0, &annexb(&[&sps, &idr]));
    assert!(
        matches!(run(&s.out), Err(MuxError::Malformed(m)) if m.contains("picture parameter set"))
    );
}

/// A stream cut at every length, and with every packet-aligned byte flipped
/// in the headers, never panics.
#[test]
fn test_damaged_transport_streams_never_panic() {
    let bytes = fixture_bytes("container/av_h264_aac.ts");
    for n in (0..bytes.len()).step_by(97) {
        let _ = run(&bytes[..n]);
    }
    for i in (0..bytes.len()).step_by(13) {
        let mut b = bytes.clone();
        b[i] ^= 0xFF;
        let _ = run(&b);
    }
}

#[test]
fn test_looks_like_mpegts_and_unwrap() {
    let ts = fixture_bytes("container/av_h264_aac.ts");
    assert!(looks_like_mpegts(&ts));
    assert!(!looks_like_mpegts(&ts[..300]));
    assert!(!looks_like_mpegts(b"#EXTM3U"));
    assert_eq!(unwrap_ts(None, 5), 5);
    let wrap = 1i64 << 33;
    assert_eq!(unwrap_ts(Some(wrap - 1), 2), wrap + 2);
    assert_eq!(
        unwrap_ts(Some(wrap + 2), wrap - 1),
        wrap - 1,
        "a small step back stays back"
    );
    assert_eq!(unwrap_ts(Some(3 * wrap + 10), 20), 3 * wrap + 20);
}

// ---- H.264 helpers -------------------------------------------------------------

/// Writes bits for hand-made SPS NAL units.
struct Bits {
    bytes: Vec<u8>,
    n: usize,
}

impl Bits {
    fn new() -> Bits {
        Bits {
            bytes: vec![],
            n: 0,
        }
    }
    fn bit(&mut self, b: u32) {
        if self.n % 8 == 0 {
            self.bytes.push(0);
        }
        let last = self.bytes.len() - 1;
        self.bytes[last] |= (b as u8 & 1) << (7 - self.n % 8);
        self.n += 1;
    }
    fn u(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit((v >> i) & 1);
        }
    }
    fn ue(&mut self, v: u32) {
        let x = v + 1;
        let len = 32 - x.leading_zeros();
        self.u(0, len - 1);
        self.u(x, len);
    }
    fn se(&mut self, v: i32) {
        self.ue(if v > 0 {
            (2 * v - 1) as u32
        } else {
            (-2 * v) as u32
        });
    }
}

struct SpsSpec {
    profile: u8,
    chroma: u32,
    scaling: bool,
    poc_type: u32,
    frame_mbs_only: bool,
    crop: [u32; 4],
    mbs: (u32, u32),
    depth: u32,
}

fn sps(spec: &SpsSpec) -> Vec<u8> {
    let mut b = Bits::new();
    b.u(u32::from(spec.profile), 8);
    b.u(0xC0, 8);
    b.u(30, 8);
    b.ue(0);
    if matches!(spec.profile, 100 | 110 | 122 | 244) {
        b.ue(spec.chroma);
        if spec.chroma == 3 {
            b.bit(0);
        }
        b.ue(spec.depth);
        b.ue(spec.depth);
        b.bit(0);
        b.bit(u32::from(spec.scaling));
        if spec.scaling {
            for i in 0..if spec.chroma == 3 { 12 } else { 8 } {
                b.bit(u32::from(i % 2 == 0));
                if i % 2 == 0 {
                    for _ in 0..if i < 6 { 16 } else { 64 } {
                        b.se(1);
                    }
                }
            }
        }
    }
    b.ue(0);
    b.ue(spec.poc_type);
    match spec.poc_type {
        0 => b.ue(4),
        1 => {
            b.bit(0);
            b.se(-2);
            b.se(3);
            b.ue(2);
            b.se(1);
            b.se(-1);
        }
        _ => {}
    }
    b.ue(1);
    b.bit(0);
    b.ue(spec.mbs.0 - 1);
    b.ue(spec.mbs.1 - 1);
    b.bit(u32::from(spec.frame_mbs_only));
    if !spec.frame_mbs_only {
        b.bit(0);
    }
    b.bit(1);
    b.bit(u32::from(spec.crop != [0; 4]));
    if spec.crop != [0; 4] {
        for c in spec.crop {
            b.ue(c);
        }
    }
    b.bit(0);
    b.bit(1);
    let mut nal = vec![0x67];
    nal.extend(b.bytes);
    nal
}

fn spec() -> SpsSpec {
    SpsSpec {
        profile: 66,
        chroma: 1,
        scaling: false,
        poc_type: 2,
        frame_mbs_only: true,
        crop: [0; 4],
        mbs: (4, 3),
        depth: 0,
    }
}

/// SPS parsing across profiles, picture order count types, interlacing,
/// cropping and chroma formats.
#[test]
fn test_parse_sps_variants() {
    let size = |s: &SpsSpec| parse_sps(&sps(s)).map(|i| (i.width, i.height));
    assert_eq!(size(&spec()), Some((64, 48)));
    assert_eq!(
        size(&SpsSpec {
            crop: [0, 2, 0, 4],
            ..spec()
        }),
        Some((64 - 4, 48 - 8))
    );
    assert_eq!(
        size(&SpsSpec {
            frame_mbs_only: false,
            ..spec()
        }),
        Some((64, 96))
    );
    assert_eq!(
        size(&SpsSpec {
            frame_mbs_only: false,
            crop: [0, 0, 1, 1],
            ..spec()
        }),
        Some((64, 96 - 8))
    );
    assert_eq!(
        size(&SpsSpec {
            poc_type: 0,
            ..spec()
        }),
        Some((64, 48))
    );
    assert_eq!(
        size(&SpsSpec {
            poc_type: 1,
            ..spec()
        }),
        Some((64, 48))
    );
    for chroma in 0..=3 {
        let s = SpsSpec {
            profile: 100,
            chroma,
            crop: [1, 1, 1, 1],
            ..spec()
        };
        let want = match chroma {
            0 | 3 => (64 - 2, 48 - 2),
            1 => (64 - 4, 48 - 4),
            _ => (64 - 4, 48 - 2),
        };
        assert_eq!(size(&s), Some(want), "chroma {chroma}");
    }
    let hi = parse_sps(&sps(&SpsSpec {
        profile: 110,
        depth: 2,
        scaling: true,
        ..spec()
    }))
    .unwrap();
    assert_eq!((hi.bit_depth_luma, hi.bit_depth_chroma), (10, 10));
    let hi444 = SpsSpec {
        profile: 244,
        chroma: 3,
        scaling: true,
        ..spec()
    };
    assert_eq!(size(&hi444), Some((64, 48)));
    let info = parse_sps(&sps(&spec())).unwrap();
    assert_eq!((info.profile, info.level, info.compat), (66, 30, 0xC0));
}

/// Implausible or corrupt SPS data is `None`.
#[test]
fn test_parse_sps_rejects_garbage() {
    assert!(parse_sps(&[]).is_none());
    assert!(parse_sps(&[0x68, 1, 2, 3]).is_none(), "not an SPS");
    assert!(parse_sps(&[0x67, 66, 0, 10]).is_none(), "cut off");
    assert!(
        parse_sps(&sps(&SpsSpec {
            mbs: (2000, 3),
            ..spec()
        }))
        .is_none(),
        "too wide"
    );
    assert!(
        parse_sps(&sps(&SpsSpec {
            crop: [100, 100, 0, 0],
            ..spec()
        }))
        .is_none(),
        "crop larger than the picture"
    );
    assert!(parse_sps(&sps(&SpsSpec {
        profile: 100,
        chroma: 9,
        ..spec()
    }))
    .is_none());
    assert!(parse_sps(&sps(&SpsSpec {
        profile: 100,
        depth: 9,
        ..spec()
    }))
    .is_none());
    assert!(
        parse_sps(&[0x67, 66, 0, 10, 0, 0, 0, 0, 0, 0, 0]).is_none(),
        "an over-long exp-Golomb code"
    );
    let mut escaped = sps(&spec());
    escaped.splice(3..3, [0, 0, 3]);
    let _ = parse_sps(&escaped);
}

/// Real encoder output (the fixture's SPS) parses to the encoded size.
#[test]
fn test_parse_sps_of_real_encoder_output() {
    let (sps_nal, _) = parameter_sets();
    let info = parse_sps(&sps_nal).unwrap();
    assert_eq!((info.width, info.height), (64, 64));
    assert_eq!(info.chroma_format, 1);
}

#[test]
fn test_split_annexb_and_nal_type() {
    assert!(split_annexb(&[]).is_empty());
    assert!(
        split_annexb(&[0, 0, 1]).is_empty(),
        "an empty NAL is dropped"
    );
    assert_eq!(
        split_annexb(&[0, 0, 0, 1, 0x65, 1, 0, 0, 0, 0, 1, 0x41, 2, 0, 0]),
        vec![&[0x65u8, 1][..], &[0x41u8, 2][..]]
    );
    assert_eq!(nal_type(&[0x65]), 5);
    assert_eq!(nal_type(&[]), 0);
}

#[test]
fn test_avcc_record_layout() {
    let base = Sps {
        profile: 66,
        compat: 0xC0,
        level: 30,
        chroma_format: 1,
        bit_depth_luma: 8,
        bit_depth_chroma: 8,
        width: 64,
        height: 48,
    };
    let r = avcc_record(&[0x67, 1], &[&[0x68, 2][..], &[0x68, 3][..]], &base);
    assert_eq!(
        r,
        [1, 66, 0xC0, 30, 0xFF, 0xE1, 0, 2, 0x67, 1, 2, 0, 2, 0x68, 2, 0, 2, 0x68, 3]
    );
    let high = avcc_record(
        &[0x67, 1],
        &[&[0x68, 2][..]],
        &Sps {
            profile: 100,
            ..base
        },
    );
    assert_eq!(
        &high[high.len() - 4..],
        [0xFD, 0xF8, 0xF8, 0],
        "chroma, depths and no extended SPS"
    );
}
