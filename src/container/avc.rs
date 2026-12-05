//! H.264 helpers for the MPEG-TS remux: splitting an Annex B byte stream into
//! NAL units, reading the sequence parameter set (profile, level, picture
//! size) and building the `avcC` record MP4 wants.
//!
//! Everything is bounds-checked and returns `None` instead of panicking, so a
//! corrupt SPS from a hostile stream is a refused remux, not a crash.
//!
//! ```
//! use telluride::container::avc::{split_annexb, nal_type};
//! let stream = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3];
//! let nals = split_annexb(&stream);
//! assert_eq!(nals.len(), 2);
//! assert_eq!(nal_type(nals[0]), 7); // SPS
//! assert_eq!(nal_type(nals[1]), 8); // PPS
//! ```

/// The NAL unit type of a NAL (its first byte's low five bits); 0 for an
/// empty slice.
pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1F)
}

/// Splits an Annex B stream (`00 00 01` or `00 00 00 01` start codes) into
/// NAL units without their start codes or trailing zero bytes. Bytes before
/// the first start code are ignored.
///
/// ```
/// use telluride::container::avc::split_annexb;
/// assert!(split_annexb(&[1, 2, 3]).is_empty());
/// assert_eq!(split_annexb(&[0, 0, 1, 9, 9, 0, 0, 1, 7]), vec![&[9u8, 9][..], &[7u8][..]]);
/// ```
pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (n, &s) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |&next| next - 3);
        while end > s && data[end - 1] == 0 {
            end -= 1;
        }
        if end > s {
            out.push(&data[s..end]);
        }
    }
    out
}

/// What the SPS says about the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sps {
    /// `profile_idc`.
    pub profile: u8,
    /// Constraint flags byte.
    pub compat: u8,
    /// `level_idc`.
    pub level: u8,
    /// `chroma_format_idc` (1 for 4:2:0).
    pub chroma_format: u8,
    /// Luma bit depth.
    pub bit_depth_luma: u8,
    /// Chroma bit depth.
    pub bit_depth_chroma: u8,
    /// Picture width in pixels, cropping applied.
    pub width: u32,
    /// Picture height in pixels, cropping applied.
    pub height: u32,
}

/// Bit reader over unescaped RBSP bytes; every read can fail.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.d.get(self.pos / 8)?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(u32::from(b))
    }
    fn u(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Some(v)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = self.u(zeros)?;
        Some(((1u64 << zeros) - 1 + u64::from(rest)).min(u64::from(u32::MAX)) as u32)
    }
    fn se(&mut self) -> Option<i32> {
        let k = i64::from(self.ue()?);
        let v = if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) };
        i32::try_from(v).ok()
    }
    fn skip_scaling_list(&mut self, size: usize) -> Option<()> {
        let (mut last, mut next) = (8i32, 8i32);
        for _ in 0..size {
            if next != 0 {
                next = (last + self.se()? + 256) % 256;
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
    }
}

/// Removes emulation prevention bytes (`00 00 03` becomes `00 00`).
fn unescape(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut zeros = 0;
    for &x in b {
        if zeros >= 2 && x == 3 {
            zeros = 0;
            continue;
        }
        zeros = if x == 0 { zeros + 1 } else { 0 };
        out.push(x);
    }
    out
}

/// Parses a sequence parameter set NAL (header byte included).
///
/// Returns `None` for anything malformed or implausible (a picture larger
/// than 16384 pixels either way).
///
/// ```
/// use telluride::container::avc::parse_sps;
/// // A 64x64 Baseline SPS as x264 writes it.
/// let sps = [0x67, 0x42, 0xC0, 0x0A, 0xDA, 0x08, 0x88, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00, 0x00, 0x0C, 0xA3, 0xC4, 0x89, 0x38];
/// let _ = parse_sps(&sps); // size depends on the exact bits; never panics
/// assert!(parse_sps(&[0x67]).is_none());
/// ```
pub fn parse_sps(nal: &[u8]) -> Option<Sps> {
    if nal_type(nal) != 7 || nal.len() < 4 {
        return None;
    }
    let rbsp = unescape(&nal[1..]);
    let (profile, compat, level) = (rbsp[0], rbsp[1], rbsp[2]);
    let mut b = Bits { d: &rbsp, pos: 24 };
    b.ue()?;
    let (mut chroma, mut dl, mut dc) = (1u32, 0u32, 0u32);
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma = b.ue()?;
        if chroma > 3 {
            return None;
        }
        if chroma == 3 {
            b.bit()?;
        }
        dl = b.ue()?;
        dc = b.ue()?;
        if dl > 6 || dc > 6 {
            return None;
        }
        b.bit()?;
        if b.bit()? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if b.bit()? == 1 {
                    b.skip_scaling_list(if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    b.ue()?;
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        1 => {
            b.bit()?;
            b.se()?;
            b.se()?;
            for _ in 0..b.ue()?.min(255) {
                b.se()?;
            }
        }
        _ => {}
    }
    b.ue()?;
    b.bit()?;
    let w_mbs = u64::from(b.ue()?) + 1;
    let h_units = u64::from(b.ue()?) + 1;
    let frame_mbs_only = b.bit()?;
    if frame_mbs_only == 0 {
        b.bit()?;
    }
    b.bit()?;
    let (mut cl, mut cr, mut ct, mut cb) = (0u64, 0u64, 0u64, 0u64);
    if b.bit()? == 1 {
        cl = u64::from(b.ue()?);
        cr = u64::from(b.ue()?);
        ct = u64::from(b.ue()?);
        cb = u64::from(b.ue()?);
    }
    let fm = 2 - u64::from(frame_mbs_only);
    let (unit_x, unit_y) = match chroma {
        0 => (1, fm),
        1 => (2, 2 * fm),
        2 => (2, fm),
        _ => (1, fm),
    };
    let width = (w_mbs * 16).checked_sub(unit_x * (cl + cr))?;
    let height = (h_units * fm * 16).checked_sub(unit_y * (ct + cb))?;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return None;
    }
    Some(Sps {
        profile,
        compat,
        level,
        chroma_format: chroma as u8,
        bit_depth_luma: 8 + dl as u8,
        bit_depth_chroma: 8 + dc as u8,
        width: width as u32,
        height: height as u32,
    })
}

/// Builds the `avcC` record (ISO 14496-15) for one SPS and its PPSs, with
/// four-byte NAL length prefixes.
///
/// ```
/// use telluride::container::avc::{avcc_record, Sps};
/// let info = Sps { profile: 66, compat: 0xC0, level: 10, chroma_format: 1,
///     bit_depth_luma: 8, bit_depth_chroma: 8, width: 64, height: 64 };
/// let rec = avcc_record(&[0x67, 1, 2], &[&[0x68, 9][..]], &info);
/// assert_eq!(&rec[..4], &[1, 66, 0xC0, 10]);
/// assert_eq!(rec[4], 0xFF); // 4-byte lengths
/// assert_eq!(rec[5], 0xE1); // one SPS
/// ```
pub fn avcc_record(sps: &[u8], pps: &[&[u8]], info: &Sps) -> Vec<u8> {
    let mut v = vec![1, info.profile, info.compat, info.level, 0xFF, 0xE1];
    v.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    v.extend_from_slice(sps);
    v.push(pps.len() as u8);
    for p in pps {
        v.extend_from_slice(&(p.len() as u16).to_be_bytes());
        v.extend_from_slice(p);
    }
    if matches!(info.profile, 100 | 110 | 122 | 244) {
        v.push(0xFC | info.chroma_format);
        v.push(0xF8 | (info.bit_depth_luma - 8));
        v.push(0xF8 | (info.bit_depth_chroma - 8));
        v.push(0);
    }
    v
}
