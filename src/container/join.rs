//! The operations the downloader needs: joining a video file and an audio
//! file into one ([`merge`]), rewrapping an HLS download ([`remux_ts_file`]) and copying the
//! audio track out of a muxed file ([`extract_audio`]).
//!
//! `merge` copies samples, never re-encodes: it takes the first video track of the first file and the
//! first audio track of the second, and writes them interleaved by decode time
//! into the container chosen by the output extension:
//!
//! | Output | Inputs accepted |
//! |---|---|
//! | MP4 (`mp4`, `m4a`, `m4v`, `mov`) | MP4-family files, progressive or fragmented, any codec (sample entries are copied verbatim) |
//! | WebM, Matroska (`webm`, `mkv`, `mka`) | MP4-family files holding H.264, H.265, AV1, VP9, AAC, Opus or MP3, and WebM/Matroska files |
//!
//! Matroska/WebM inputs cannot become an MP4: MP4 needs decode times and
//! Matroska stores only presentation times, so for a stream with B-frames
//! they would have to be invented. No video website offers such a pair (a
//! pair that ends up in MP4 holds AAC or another MP4 audio codec, which
//! comes in an MP4 container), so this is reported as
//! [`MuxError::Unsupported`] and the downloader saves the best single file instead.
//!
//! # Example
//!
//! ```
//! use std::io::Cursor;
//! use telluride::container::{merge, Target};
//! // Garbage in, typed error out.
//! let r = merge(&mut Cursor::new(vec![1u8; 20]), &mut Cursor::new(vec![2u8; 20]),
//!               Cursor::new(Vec::new()), Target::Mp4);
//! assert!(r.is_err());
//! assert_eq!(Target::from_ext("webm"), Some(Target::WebM));
//! assert_eq!(Target::from_ext("avi"), None);
//! ```

use super::mkv_write::{codec_id, MkvWriter};
use super::mp4_write::{Mp4Writer, SampleMeta};
use super::{
    bad, demux, origin_seconds, rescale, unsupported, Codec, Family, MuxError, MuxResult, Sample,
    Track, TrackKind, MAX_SAMPLE_SIZE,
};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The container a merge writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// ISO MP4 (`mp4`, `m4a`, `m4v`, `mov`).
    Mp4,
    /// WebM: Matroska restricted to VP8/VP9/AV1 and Vorbis/Opus.
    WebM,
    /// General Matroska (`mkv`, `mka`).
    Matroska,
}

impl Target {
    /// The container for an output extension, `None` for anything this crate
    /// does not write.
    ///
    /// ```
    /// use telluride::container::Target;
    /// assert_eq!(Target::from_ext("mp4"), Some(Target::Mp4));
    /// assert_eq!(Target::from_ext("MKV"), Some(Target::Matroska));
    /// assert_eq!(Target::from_ext("flv"), None);
    /// ```
    pub fn from_ext(ext: &str) -> Option<Target> {
        match ext.to_ascii_lowercase().as_str() {
            "mp4" | "m4a" | "m4v" | "mov" => Some(Target::Mp4),
            "webm" => Some(Target::WebM),
            "mkv" | "mka" => Some(Target::Matroska),
            _ => None,
        }
    }
}

/// A source file with its tracks and a position-tracking reader, so that
/// consecutive samples are read without seeking.
struct Source<R: Read + Seek> {
    r: R,
    pos: u64,
    family: Family,
    track: Track,
}

impl<R: Read + Seek> Source<R> {
    fn open(mut r: R, kind: TrackKind) -> MuxResult<Self> {
        let (family, tracks) = demux(&mut r)?;
        let Some(track) = tracks.into_iter().find(|t| t.meta.kind == kind) else {
            return bad(match kind {
                TrackKind::Video => "the video file has no video stream",
                TrackKind::Audio => "the audio file has no audio stream",
            });
        };
        Ok(Source {
            r,
            pos: 0,
            family,
            track,
        })
    }

    fn read(&mut self, s: &Sample, buf: &mut Vec<u8>) -> MuxResult<()> {
        if s.size > MAX_SAMPLE_SIZE {
            return bad("sample too large");
        }
        if self.pos != s.offset {
            self.r.seek(SeekFrom::Start(s.offset))?;
        }
        buf.resize(s.size as usize, 0);
        self.r.read_exact(buf)?;
        self.pos = s.offset + u64::from(s.size);
        Ok(())
    }
}

/// Joins the first video track of `video` and the first audio track of
/// `audio` into one file of container `target`, copying every sample.
///
/// # Errors
/// [`MuxError::Unsupported`] for combinations outside the table in the module
/// documentation, [`MuxError::Malformed`] for corrupt inputs or a missing
/// stream, [`MuxError::Io`] for read or write failures.
pub fn merge<V, A, W>(video: &mut V, audio: &mut A, out: W, target: Target) -> MuxResult<W>
where
    V: Read + Seek,
    A: Read + Seek,
    W: Write + Seek,
{
    let mut v = Source::open(video, TrackKind::Video)?;
    let mut a = Source::open(audio, TrackKind::Audio)?;
    match target {
        Target::Mp4 => {
            if v.family != Family::Mp4 || a.family != Family::Mp4 {
                return unsupported("WebM/Matroska inputs cannot be rewrapped as MP4");
            }
            let mut w = Mp4Writer::new(out)?;
            let ids = [
                w.add_track(v.track.meta.clone())?,
                w.add_track(a.track.meta.clone())?,
            ];
            interleave(&mut v, &mut a, [0, 0], |which, s, data, _| {
                w.write_sample(
                    ids[which],
                    SampleMeta {
                        dts: s.dts,
                        cto: s.cto,
                        dur: s.dur,
                        sync: s.sync,
                    },
                    data,
                )
            })?;
            w.finish()
        }
        Target::WebM | Target::Matroska => {
            let metas = [v.track.meta.clone(), a.track.meta.clone()];
            for m in &metas {
                codec_id(m)?;
                if m.codec == Codec::Other && m.codec_id.is_empty() {
                    return unsupported("a codec Matroska has no mapping for");
                }
            }
            let pos = presentation_offsets(&v.track, &a.track);
            let mut w = MkvWriter::new(out, target == Target::WebM, &metas)?;
            interleave(&mut v, &mut a, pos, |which, s, data, po| {
                let ticks = s.dts + i64::from(s.cto) + po;
                let ts = rescale(ticks, metas[which].timescale, 1000);
                let dur = rescale(i64::from(s.dur), metas[which].timescale, 1000).max(0) as u64;
                if ts < 0 {
                    if metas[which].kind == TrackKind::Audio {
                        return Ok(()); // priming packet before time zero
                    }
                    return w.write_block(which, 0, dur, s.sync, data);
                }
                w.write_block(which, ts, dur, s.sync, data)
            })?;
            w.finish()
        }
    }
}

/// Per track, the tick offset that turns a decode time plus composition
/// offset into a presentation time on the output timeline (edit lists applied,
/// first sample at or after zero).
fn presentation_offsets(v: &Track, a: &Track) -> [i64; 2] {
    let base = |t: &Track| t.meta.delay - t.meta.media_time;
    let first = |t: &Track| {
        let min = t
            .samples
            .iter()
            .map(|s| s.dts + i64::from(s.cto))
            .min()
            .unwrap_or(0);
        (min + base(t), t.meta.timescale)
    };
    let origin = origin_seconds(&[first(v), first(a)]);
    let off = |t: &Track| base(t) - (origin * f64::from(t.meta.timescale)).round() as i64;
    [off(v), off(a)]
}

/// Feeds the samples of both sources to `sink` in decode-time order (video
/// first on ties). The sink gets the track number (0 video, 1 audio), the
/// sample, its bytes and the track's presentation offset.
fn interleave<V, A, F>(
    v: &mut Source<V>,
    a: &mut Source<A>,
    pos: [i64; 2],
    mut sink: F,
) -> MuxResult<()>
where
    V: Read + Seek,
    A: Read + Seek,
    F: FnMut(usize, &Sample, &[u8], i64) -> MuxResult<()>,
{
    let (vs, as_) = (v.track.samples.clone(), a.track.samples.clone());
    let (vts, ats) = (v.track.meta.timescale, a.track.meta.timescale);
    let key = |s: &Sample, ts: u32, po: i64| (s.dts + po) as f64 / f64::from(ts);
    let (mut i, mut j) = (0usize, 0usize);
    let mut buf = Vec::new();
    while i < vs.len() || j < as_.len() {
        let take_video = match (vs.get(i), as_.get(j)) {
            (Some(x), Some(y)) => key(x, vts, pos[0]) <= key(y, ats, pos[1]),
            (Some(_), None) => true,
            _ => false,
        };
        if take_video {
            v.read(&vs[i], &mut buf)?;
            sink(0, &vs[i], &buf, pos[0])?;
            i += 1;
        } else {
            a.read(&as_[j], &mut buf)?;
            sink(1, &as_[j], &buf, pos[1])?;
            j += 1;
        }
    }
    Ok(())
}

/// Copies the first audio track of `src` into a file that holds only audio,
/// without decoding or encoding anything (the pure-Rust way to take the sound
/// of a video file): an MP4-family source becomes an MP4 (`.m4a`), a
/// Matroska/WebM source becomes WebM when its audio is Opus or Vorbis and
/// Matroska (`.mka`) otherwise. The container written is returned so the
/// caller can name the file truthfully.
///
/// ```
/// use std::io::Cursor;
/// use telluride::container::extract_audio;
/// // Garbage in, typed error out.
/// let r = extract_audio(&mut Cursor::new(vec![1u8; 20]), Cursor::new(Vec::new()));
/// assert!(r.is_err());
/// ```
///
/// # Errors
/// [`MuxError::Malformed`] for corrupt input or a file without an audio
/// stream, [`MuxError::Unsupported`] for a codec a Matroska output has no
/// mapping for, [`MuxError::Io`] for read or write failures.
pub fn extract_audio<R, W>(src: &mut R, out: W) -> MuxResult<(W, Target)>
where
    R: Read + Seek,
    W: Write + Seek,
{
    let mut a = Source::open(src, TrackKind::Audio)?;
    let samples = a.track.samples.clone();
    let mut buf = Vec::new();
    match a.family {
        Family::Mp4 => {
            let mut w = Mp4Writer::new(out)?;
            let id = w.add_track(a.track.meta.clone())?;
            for s in &samples {
                a.read(s, &mut buf)?;
                w.write_sample(
                    id,
                    SampleMeta {
                        dts: s.dts,
                        cto: s.cto,
                        dur: s.dur,
                        sync: s.sync,
                    },
                    &buf,
                )?;
            }
            Ok((w.finish()?, Target::Mp4))
        }
        Family::Matroska => {
            let meta = a.track.meta.clone();
            codec_id(&meta)?;
            if meta.codec == Codec::Other && meta.codec_id.is_empty() {
                return unsupported("a codec Matroska has no mapping for");
            }
            let webm = matches!(meta.codec, Codec::Opus | Codec::Vorbis);
            let po = presentation_offsets(&a.track, &a.track)[0];
            let mut w = MkvWriter::new(out, webm, std::slice::from_ref(&meta))?;
            for s in &samples {
                a.read(s, &mut buf)?;
                let ticks = s.dts + i64::from(s.cto) + po;
                let ts = rescale(ticks, meta.timescale, 1000);
                let dur = rescale(i64::from(s.dur), meta.timescale, 1000).max(0) as u64;
                if ts < 0 {
                    continue; // priming packet before time zero
                }
                w.write_block(0, ts, dur, s.sync, &buf)?;
            }
            let target = if webm { Target::WebM } else { Target::Matroska };
            Ok((w.finish()?, target))
        }
    }
}

/// [`extract_audio`] on files: `src` in, `out` created (and truncated); the
/// caller removes `out` on failure.
///
/// # Errors
/// As [`extract_audio`], plus [`MuxError::Io`] when a file cannot be opened.
pub fn extract_audio_file(src: &Path, out: &Path) -> MuxResult<Target> {
    let mut sf = BufReader::with_capacity(256 * 1024, File::open(src)?);
    let of = BufWriter::with_capacity(1024 * 1024, File::create(out)?);
    let (mut of, target) = extract_audio(&mut sf, of)?;
    of.flush().map_err(MuxError::from)?;
    Ok(target)
}

/// [`merge`] on files: `video` and `audio` in, `out` created (and truncated).
/// The caller removes `out` on failure.
///
/// # Errors
/// As [`merge`], plus [`MuxError::Io`] when a file cannot be opened.
pub fn merge_files(video: &Path, audio: &Path, out: &Path, target: Target) -> MuxResult<()> {
    let mut vf = BufReader::with_capacity(256 * 1024, File::open(video)?);
    let mut af = BufReader::with_capacity(256 * 1024, File::open(audio)?);
    let of = BufWriter::with_capacity(1024 * 1024, File::create(out)?);
    let mut of = merge(&mut vf, &mut af, of, target)?;
    of.flush().map_err(MuxError::from)
}

/// Rewraps the MPEG-TS file `src` as an MP4 at `out` (created, truncated;
/// the caller removes it on failure). See [`super::ts`] for what is handled.
///
/// # Errors
/// As [`super::ts::remux`], plus [`MuxError::Io`] when a file cannot be
/// opened.
pub fn remux_ts_file(src: &Path, out: &Path) -> MuxResult<()> {
    let input = BufReader::with_capacity(256 * 1024, File::open(src)?);
    let output = BufWriter::with_capacity(1024 * 1024, File::create(out)?);
    let mut output = super::ts::remux(input, output)?;
    output.flush().map_err(MuxError::from)
}
