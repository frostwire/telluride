//! A minimal MPEG-TS demuxer that rewraps H.264 and AAC into an MP4, the
//! pure-Rust replacement of `ffmpeg -c copy -f mp4 -bsf:a aac_adtstoasc`
//! for HLS downloads.
//!
//! What it does, in one streaming pass over 188-byte packets:
//!
//! 1. Finds the program (PAT, then PMT) and picks the first H.264 video
//!    stream and the first ADTS AAC audio stream.
//! 2. Reassembles PES packets per PID and reads their 33-bit PTS/DTS
//!    (unwrapped across the 26-hour rollover).
//! 3. Video: splits each access unit's Annex B bytes into NAL units, keeps
//!    them length-prefixed (AVCC), drops parameter sets and delimiters from the
//!    samples, builds the `avcC` record from the first SPS/PPS, marks IDR
//!    frames as sync samples and drops frames before the first IDR.
//! 4. Audio: splits ADTS frames, strips the headers (that is `aac_adtstoasc`:
//!    MP4 wants raw AAC plus an `AudioSpecificConfig`), and numbers the frames
//!    1024 samples apart.
//! 5. Hands every sample to an [`Mp4Writer`], which also derives the edit
//!    lists that put both tracks on one timeline starting at zero.
//!
//! # Limits
//!
//! Anything else in the stream makes [`remux`] return
//! [`MuxError::Unsupported`] (HEVC, MPEG-2 video, MP3, AC-3, E-AC-3, LATM
//! AAC, an AAC stream with an in-band channel layout), and the downloader then
//! keeps the file as downloaded, with a warning. A PES packet is taken to hold one video
//! access unit, which is how every HLS packager writes them; audio gaps
//! (an ad splice) are not stretched, the frames simply follow each other.
//!
//! ```
//! use telluride::container::ts::looks_like_mpegts;
//! let mut packets = Vec::new();
//! for _ in 0..3 {
//!     let mut p = vec![0xFFu8; 188];
//!     p[0] = 0x47;
//!     packets.extend_from_slice(&p);
//! }
//! assert!(looks_like_mpegts(&packets));
//! assert!(!looks_like_mpegts(b"#EXTM3U"));
//! ```

use super::avc::{avcc_record, nal_type, parse_sps, split_annexb};
use super::mp4_write::{Mp4Writer, SampleMeta};
use super::{bad, unsupported, Codec, MuxError, MuxResult, TrackKind, TrackMeta};
use std::io::{Read, Seek, Write};

const PACKET: usize = 188;
/// Largest PES packet assembled in memory.
const MAX_PES: usize = 64 * 1024 * 1024;
/// Bytes skipped while looking for the next sync byte before giving up.
const MAX_RESYNC: usize = 1 << 20;

/// True when `head` starts with three MPEG-TS packets (sync byte 0x47 every
/// 188 bytes), which is what HLS segments usually are.
pub fn looks_like_mpegts(head: &[u8]) -> bool {
    head.len() > 2 * PACKET && head[0] == 0x47 && head[PACKET] == 0x47 && head[2 * PACKET] == 0x47
}

/// Reads 188-byte packets from a stream, resynchronising after garbage.
struct Packets<R: Read> {
    r: R,
    buf: Vec<u8>,
    start: usize,
    eof: bool,
}

impl<R: Read> Packets<R> {
    fn new(r: R) -> Self {
        Packets {
            r,
            buf: Vec::new(),
            start: 0,
            eof: false,
        }
    }

    fn fill(&mut self, want: usize) -> MuxResult<()> {
        while !self.eof && self.buf.len() - self.start < want {
            if self.start > 0 && self.start >= self.buf.len() / 2 {
                self.buf.drain(..self.start);
                self.start = 0;
            }
            let at = self.buf.len();
            self.buf.resize(at + 64 * 1024, 0);
            let n = loop {
                match self.r.read(&mut self.buf[at..]) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            };
            self.buf.truncate(at + n);
            self.eof = n == 0;
        }
        Ok(())
    }

    /// The next packet, `None` at the end of the stream.
    fn next(&mut self) -> MuxResult<Option<[u8; PACKET]>> {
        let mut skipped = 0usize;
        loop {
            self.fill(2 * PACKET + 1)?;
            let avail = self.buf.len() - self.start;
            if avail < PACKET {
                return Ok(None);
            }
            let b = &self.buf[self.start..];
            let follows = avail < 2 * PACKET || b[PACKET] == 0x47;
            if b[0] == 0x47 && follows {
                let mut p = [0u8; PACKET];
                p.copy_from_slice(&b[..PACKET]);
                self.start += PACKET;
                return Ok(Some(p));
            }
            self.start += 1;
            skipped += 1;
            if skipped > MAX_RESYNC {
                return bad("no MPEG-TS packets found");
            }
        }
    }
}

/// What a PID carries once the PMT is known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Video,
    Audio,
}

/// A PES packet being assembled.
#[derive(Default)]
struct Pes {
    data: Vec<u8>,
    pts: Option<i64>,
    dts: Option<i64>,
    active: bool,
}

/// A video sample waiting for its successor, which fixes its duration.
struct PendingVideo {
    dts: i64,
    cto: i32,
    sync: bool,
    data: Vec<u8>,
}

/// Remuxing state of one elementary stream.
struct Stream {
    role: Role,
    pes: Pes,
    track: Option<usize>,
    last_dts: Option<i64>,
    // video
    sps: Option<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    pending: Option<PendingVideo>,
    last_dur: u32,
    // audio
    carry: Vec<u8>,
    next_audio_dts: Option<i64>,
    rate: u32,
}

impl Stream {
    fn new(role: Role) -> Self {
        Stream {
            role,
            pes: Pes::default(),
            track: None,
            last_dts: None,
            sps: None,
            pps: Vec::new(),
            pending: None,
            last_dur: 3000,
            carry: Vec::new(),
            next_audio_dts: None,
            rate: 0,
        }
    }
}

/// Rewraps the MPEG-TS stream `input` as an MP4 written to `out`.
///
/// # Errors
/// [`MuxError::Unsupported`] for streams outside the supported subset (see
/// the module documentation), [`MuxError::Malformed`] for a stream without
/// packets, program tables or decodable media, [`MuxError::Io`] for read or
/// write failures.
///
/// ```
/// use std::io::Cursor;
/// use telluride::container::ts::remux;
/// // Not a transport stream.
/// assert!(remux(&b"hello"[..], Cursor::new(Vec::new())).is_err());
/// ```
pub fn remux<R: Read, W: Write + Seek>(input: R, out: W) -> MuxResult<W> {
    let mut m = Remuxer {
        w: Mp4Writer::new(out)?,
        pmt_pid: None,
        sections: Vec::new(),
        streams: Vec::new(),
        have_pmt: false,
    };
    let mut packets = Packets::new(input);
    let mut any = false;
    while let Some(p) = packets.next()? {
        any = true;
        m.packet(&p)?;
    }
    if !any {
        return bad("no MPEG-TS packets");
    }
    m.finish()
}

struct Remuxer<W: Write + Seek> {
    w: Mp4Writer<W>,
    pmt_pid: Option<u16>,
    /// Section being assembled per table PID: `(pid, bytes)`.
    sections: Vec<(u16, Vec<u8>)>,
    streams: Vec<(u16, Stream)>,
    have_pmt: bool,
}

impl<W: Write + Seek> Remuxer<W> {
    fn packet(&mut self, p: &[u8; PACKET]) -> MuxResult<()> {
        let pusi = p[1] & 0x40 != 0;
        let pid = (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]);
        if p[1] & 0x80 != 0 || p[3] & 0xC0 != 0 {
            // transport error or scrambled: nothing usable in it
            if p[3] & 0xC0 != 0 {
                return unsupported("scrambled MPEG-TS packets");
            }
            return Ok(());
        }
        let afc = (p[3] >> 4) & 3;
        let mut at = 4usize;
        if afc & 2 != 0 {
            at += 1 + usize::from(p[4]);
        }
        if afc & 1 == 0 || at >= PACKET {
            return Ok(());
        }
        let payload = &p[at..];
        if pid == 0 || Some(pid) == self.pmt_pid {
            return self.section(pid, pusi, payload);
        }
        if let Some(i) = self.streams.iter().position(|(sp, _)| *sp == pid) {
            return self.pes_data(i, pusi, payload);
        }
        Ok(())
    }

    /// Collects PAT/PMT sections, which may span packets.
    fn section(&mut self, pid: u16, pusi: bool, payload: &[u8]) -> MuxResult<()> {
        let idx = match self.sections.iter().position(|(p, _)| *p == pid) {
            Some(i) => i,
            None => {
                self.sections.push((pid, Vec::new()));
                self.sections.len() - 1
            }
        };
        if pusi {
            let skip = 1 + usize::from(payload[0]);
            self.sections[idx].1.clear();
            if skip <= payload.len() {
                self.sections[idx].1.extend_from_slice(&payload[skip..]);
            }
        } else if !self.sections[idx].1.is_empty() {
            self.sections[idx].1.extend_from_slice(payload);
        }
        let sec = &self.sections[idx].1;
        if sec.len() < 3 {
            return Ok(());
        }
        let total = 3 + ((usize::from(sec[1] & 0x0F) << 8) | usize::from(sec[2]));
        if sec.len() < total {
            return Ok(());
        }
        let section = sec[..total].to_vec();
        self.sections[idx].1.clear();
        match (pid, section[0]) {
            (0, 0) => self.pat(&section),
            (_, 2) if !self.have_pmt => self.pmt(&section),
            _ => Ok(()),
        }
    }

    fn pat(&mut self, s: &[u8]) -> MuxResult<()> {
        if self.pmt_pid.is_some() || s.len() < 12 {
            return Ok(());
        }
        for e in s[8..s.len() - 4].as_chunks::<4>().0 {
            let program = (u16::from(e[0]) << 8) | u16::from(e[1]);
            if program != 0 {
                self.pmt_pid = Some((u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]));
                break;
            }
        }
        Ok(())
    }

    fn pmt(&mut self, s: &[u8]) -> MuxResult<()> {
        if s.len() < 16 {
            return Ok(());
        }
        let info_len = (usize::from(s[10] & 0x0F) << 8) | usize::from(s[11]);
        let mut i = 12 + info_len;
        let end = s.len() - 4;
        let (mut video, mut audio) = (None, None);
        let (mut other_video, mut other_audio) = (None, None);
        while i + 5 <= end {
            let stream_type = s[i];
            let pid = (u16::from(s[i + 1] & 0x1F) << 8) | u16::from(s[i + 2]);
            let es_len = (usize::from(s[i + 3] & 0x0F) << 8) | usize::from(s[i + 4]);
            let descriptors = s.get(i + 5..(i + 5 + es_len).min(end)).unwrap_or(&[]);
            match classify(stream_type, descriptors) {
                Class::H264 => video = video.or(Some(pid)),
                Class::Aac => audio = audio.or(Some(pid)),
                Class::OtherVideo(name) => other_video = other_video.or(Some(name)),
                Class::OtherAudio(name) => other_audio = other_audio.or(Some(name)),
                Class::Ignore => {}
            }
            i += 5 + es_len;
        }
        if video.is_none() {
            if let Some(n) = other_video {
                return unsupported(format!("{n} video in MPEG-TS"));
            }
        }
        if audio.is_none() {
            if let Some(n) = other_audio {
                return unsupported(format!("{n} audio in MPEG-TS"));
            }
        }
        if video.is_none() && audio.is_none() {
            return bad("the MPEG-TS program has no audio or video");
        }
        self.have_pmt = true;
        if let Some(pid) = video {
            self.streams.push((pid, Stream::new(Role::Video)));
        }
        if let Some(pid) = audio {
            self.streams.push((pid, Stream::new(Role::Audio)));
        }
        Ok(())
    }

    fn pes_data(&mut self, i: usize, pusi: bool, payload: &[u8]) -> MuxResult<()> {
        if pusi {
            self.finish_pes(i)?;
            let st = &mut self.streams[i].1;
            let Some((pts, dts, body)) = parse_pes_header(payload) else {
                return Ok(());
            };
            st.pes.active = true;
            st.pes.pts = pts;
            st.pes.dts = dts;
            st.pes.data.extend_from_slice(body);
        } else if self.streams[i].1.pes.active {
            let st = &mut self.streams[i].1;
            if st.pes.data.len() + payload.len() > MAX_PES {
                return bad("PES packet too large");
            }
            st.pes.data.extend_from_slice(payload);
        }
        Ok(())
    }

    fn finish_pes(&mut self, i: usize) -> MuxResult<()> {
        let st = &mut self.streams[i].1;
        if !st.pes.active {
            return Ok(());
        }
        st.pes.active = false;
        let data = std::mem::take(&mut st.pes.data);
        let (pts, dts) = (st.pes.pts.take(), st.pes.dts.take());
        match st.role {
            Role::Video => self.video_au(i, &data, pts, dts),
            Role::Audio => self.audio_frames(i, &data, pts),
        }
    }

    fn video_au(
        &mut self,
        i: usize,
        data: &[u8],
        pts: Option<i64>,
        dts: Option<i64>,
    ) -> MuxResult<()> {
        let Some(pts_raw) = pts else {
            return Ok(());
        };
        let st = &mut self.streams[i].1;
        let pts = unwrap_ts(st.last_dts, pts_raw);
        let dts = dts.map_or(pts, |d| unwrap_ts(st.last_dts, d));
        let (mut sample, mut sync) = (Vec::with_capacity(data.len() + 16), false);
        for nal in split_annexb(data) {
            match nal_type(nal) {
                7 if st.sps.is_none() => st.sps = Some(nal.to_vec()),
                8 if st.pps.len() < 4 && !st.pps.iter().any(|p| p == nal) => {
                    st.pps.push(nal.to_vec());
                }
                7..=12 => {}
                t => {
                    sync |= t == 5;
                    sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    sample.extend_from_slice(nal);
                }
            }
        }
        if sample.is_empty() {
            return Ok(());
        }
        if st.track.is_none() {
            if !sync {
                return Ok(()); // frames before the first IDR cannot be decoded
            }
            let meta = self.video_meta(i)?;
            let track = self.w.add_track(meta)?;
            self.streams[i].1.track = Some(track);
        }
        let st = &mut self.streams[i].1;
        st.last_dts = Some(dts);
        let cto =
            i32::try_from(pts - dts).map_err(|_| MuxError::Malformed("PTS far from DTS".into()))?;
        let prev = st.pending.replace(PendingVideo {
            dts,
            cto,
            sync,
            data: sample,
        });
        if let Some(prev) = prev {
            let dur = u32::try_from((dts - prev.dts).max(0)).unwrap_or(u32::MAX);
            self.emit_video(i, prev, dur)?;
        }
        Ok(())
    }

    fn video_meta(&self, i: usize) -> MuxResult<TrackMeta> {
        let st = &self.streams[i].1;
        let Some(sps) = &st.sps else {
            return bad("H.264 stream without a sequence parameter set");
        };
        let Some(info) = parse_sps(sps) else {
            return bad("unreadable H.264 sequence parameter set");
        };
        let pps: Vec<&[u8]> = st.pps.iter().map(Vec::as_slice).collect();
        if pps.is_empty() {
            return bad("H.264 stream without a picture parameter set");
        }
        let mut meta = TrackMeta::new(TrackKind::Video, Codec::H264, 90_000);
        meta.config = avcc_record(sps, &pps, &info);
        meta.width = info.width;
        meta.height = info.height;
        Ok(meta)
    }

    fn emit_video(&mut self, i: usize, s: PendingVideo, dur: u32) -> MuxResult<()> {
        let st = &mut self.streams[i].1;
        if dur > 0 {
            st.last_dur = dur;
        }
        let dur = if dur == 0 { st.last_dur } else { dur };
        let Some(track) = st.track else {
            return Ok(());
        };
        self.w.write_sample(
            track,
            SampleMeta {
                dts: s.dts,
                cto: s.cto,
                dur,
                sync: s.sync,
            },
            &s.data,
        )
    }

    fn audio_frames(&mut self, i: usize, data: &[u8], pts: Option<i64>) -> MuxResult<()> {
        let st = &mut self.streams[i].1;
        let mut buf = std::mem::take(&mut st.carry);
        buf.extend_from_slice(data);
        let mut at = 0usize;
        while at + 7 <= buf.len() {
            let h = &buf[at..];
            if h[0] != 0xFF || h[1] & 0xF6 != 0xF0 {
                at += 1;
                continue;
            }
            let hdr = if h[1] & 1 == 0 { 9 } else { 7 };
            let len =
                (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
            if len < hdr {
                at += 1;
                continue;
            }
            if at + len > buf.len() {
                break;
            }
            let frame = buf[at..at + len].to_vec();
            self.audio_frame(i, &frame, hdr, pts)?;
            at += len;
        }
        let rest = &buf[at.min(buf.len())..];
        if rest.len() < 8192 {
            self.streams[i].1.carry = rest.to_vec();
        }
        Ok(())
    }

    fn audio_frame(&mut self, i: usize, f: &[u8], hdr: usize, pts: Option<i64>) -> MuxResult<()> {
        let st = &mut self.streams[i].1;
        if st.track.is_none() {
            let (profile, sf, ch) = (
                (f[2] >> 6) & 3,
                (f[2] >> 2) & 0xF,
                ((f[2] & 1) << 2) | (f[3] >> 6),
            );
            let Some(&rate) = RATES.get(usize::from(sf)) else {
                return unsupported("AAC with an explicit sampling rate");
            };
            if ch == 0 {
                return unsupported("AAC with an in-band channel layout");
            }
            let asc =
                ((u16::from(profile) + 1) << 11) | (u16::from(sf) << 7) | (u16::from(ch) << 3);
            let mut meta = TrackMeta::new(TrackKind::Audio, Codec::Aac, rate);
            meta.config = asc.to_be_bytes().to_vec();
            meta.channels = if ch == 7 { 8 } else { u16::from(ch) };
            meta.sample_rate = rate;
            st.rate = rate;
            let track = self.w.add_track(meta)?;
            self.streams[i].1.track = Some(track);
        }
        let st = &mut self.streams[i].1;
        let Some(track) = st.track else {
            return Ok(());
        };
        let dts = match (st.next_audio_dts, pts) {
            (Some(d), _) => d,
            (None, Some(p)) => {
                let p = unwrap_ts(None, p);
                super::rescale(p, 90_000, st.rate)
            }
            (None, None) => return Ok(()),
        };
        st.next_audio_dts = Some(dts + 1024);
        self.w.write_sample(
            track,
            SampleMeta {
                dts,
                cto: 0,
                dur: 1024,
                sync: true,
            },
            &f[hdr..],
        )
    }

    fn finish(mut self) -> MuxResult<W> {
        if !self.have_pmt {
            return bad("no program map table in the MPEG-TS stream");
        }
        for i in 0..self.streams.len() {
            self.finish_pes(i)?;
            if let Some(p) = self.streams[i].1.pending.take() {
                let dur = self.streams[i].1.last_dur;
                self.emit_video(i, p, dur)?;
            }
        }
        self.w.finish()
    }
}

/// Sampling rates of the ADTS frequency index.
const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

/// How a PMT entry is treated.
enum Class {
    H264,
    Aac,
    OtherVideo(&'static str),
    OtherAudio(&'static str),
    Ignore,
}

fn classify(stream_type: u8, descriptors: &[u8]) -> Class {
    match stream_type {
        0x1B => Class::H264,
        0x0F => Class::Aac,
        0x24 => Class::OtherVideo("HEVC"),
        0x01 | 0x02 => Class::OtherVideo("MPEG-1/2"),
        0x10 => Class::OtherVideo("MPEG-4 Part 2"),
        0x03 | 0x04 => Class::OtherAudio("MP3"),
        0x11 => Class::OtherAudio("LATM AAC"),
        0x81 => Class::OtherAudio("AC-3"),
        0x87 => Class::OtherAudio("E-AC-3"),
        0x06 => private_stream(descriptors),
        _ => Class::Ignore,
    }
}

/// Private PES streams: AC-3, E-AC-3 and Opus are audio worth refusing; the
/// rest (subtitles, teletext, data) is ignored.
fn private_stream(descriptors: &[u8]) -> Class {
    let mut i = 0;
    while i + 2 <= descriptors.len() {
        let (tag, len) = (descriptors[i], usize::from(descriptors[i + 1]));
        match tag {
            0x6A => return Class::OtherAudio("AC-3"),
            0x7A => return Class::OtherAudio("E-AC-3"),
            0x7F => return Class::OtherAudio("Opus"),
            _ => {}
        }
        i += 2 + len;
    }
    Class::Ignore
}

/// Splits a PES packet's first-packet payload into `(pts, dts, body)`.
fn parse_pes_header(p: &[u8]) -> Option<(Option<i64>, Option<i64>, &[u8])> {
    if p.len() < 9 || p[0] != 0 || p[1] != 0 || p[2] != 1 {
        return None;
    }
    let flags = p[7] >> 6;
    let hlen = usize::from(p[8]);
    let body = p.get(9 + hlen..)?;
    let ts = |at: usize| -> Option<i64> {
        let b = p.get(at..at + 5)?;
        Some(
            (i64::from(b[0] >> 1 & 7) << 30)
                | (i64::from(b[1]) << 22)
                | (i64::from(b[2] >> 1) << 15)
                | (i64::from(b[3]) << 7)
                | i64::from(b[4] >> 1),
        )
    };
    let (pts, dts) = match flags {
        0b10 => (ts(9), None),
        0b11 => (ts(9), ts(14)),
        _ => (None, None),
    };
    Some((pts, dts, body))
}

/// Extends a 33-bit timestamp so it keeps increasing across the rollover:
/// picks the value congruent to `raw` modulo 2^33 closest to `previous`.
///
/// ```
/// use telluride::container::ts::unwrap_ts;
/// assert_eq!(unwrap_ts(None, 100), 100);
/// let wrap = 1i64 << 33;
/// assert_eq!(unwrap_ts(Some(wrap - 10), 5), wrap + 5);
/// assert_eq!(unwrap_ts(Some(wrap + 3), wrap - 1), wrap - 1);
/// ```
pub fn unwrap_ts(previous: Option<i64>, raw: i64) -> i64 {
    let wrap = 1i64 << 33;
    let Some(prev) = previous else {
        return raw;
    };
    let base = prev - prev.rem_euclid(wrap);
    [base - wrap + raw, base + raw, base + wrap + raw]
        .into_iter()
        .min_by_key(|c| (c - prev).abs())
        .unwrap_or(raw)
}
