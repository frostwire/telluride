//! Builders for tiny hand-made MP4, Matroska and MPEG-TS files, so the
//! container tests can reach every branch without large fixtures.
#![allow(dead_code)]

/// A box: size, type, payload.
pub fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = (payload.len() as u32 + 8).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(payload);
    v
}

/// A full box (version and 24-bit flags first).
pub fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![version];
    p.extend_from_slice(&flags.to_be_bytes()[1..]);
    p.extend_from_slice(payload);
    bx(kind, &p)
}

/// Big-endian `u32`.
pub fn b32(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}

/// Concatenates byte slices.
pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// A visual sample entry `avc1` with a dummy `avcC`.
pub fn video_entry(kind: &[u8; 4], child: &[u8; 4], w: u16, h: u16) -> Vec<u8> {
    let mut p = vec![0u8; 6];
    p.extend_from_slice(&1u16.to_be_bytes());
    p.extend_from_slice(&[0; 16]);
    p.extend_from_slice(&w.to_be_bytes());
    p.extend_from_slice(&h.to_be_bytes());
    p.extend_from_slice(&[0; 50]);
    p.extend_from_slice(&bx(child, &[1, 66, 0xC0, 10, 0xFF, 0xE0, 0]));
    bx(kind, &p)
}

/// An audio sample entry; `child` is appended after the fixed fields.
pub fn audio_entry(
    kind: &[u8; 4],
    version: u16,
    channels: u16,
    rate: u32,
    child: &[u8],
) -> Vec<u8> {
    let mut p = vec![0u8; 6];
    p.extend_from_slice(&1u16.to_be_bytes());
    p.extend_from_slice(&version.to_be_bytes());
    p.extend_from_slice(&[0; 6]);
    p.extend_from_slice(&channels.to_be_bytes());
    p.extend_from_slice(&16u16.to_be_bytes());
    p.extend_from_slice(&[0; 4]);
    p.extend_from_slice(&(rate << 16).to_be_bytes());
    p.extend_from_slice(&vec![
        0u8;
        match version {
            1 => 16,
            2 => 36,
            _ => 0,
        }
    ]);
    p.extend_from_slice(child);
    bx(kind, &p)
}

/// An `esds` box carrying an AAC `AudioSpecificConfig`.
pub fn esds(object_type: u8, asc: &[u8]) -> Vec<u8> {
    let dec_specific = cat(&[&[5, asc.len() as u8], asc]);
    let mut dec_config = vec![object_type, 0x15, 0, 0, 0];
    dec_config.extend_from_slice(&[0; 8]);
    dec_config.extend_from_slice(&dec_specific);
    let dec_config = cat(&[&[4, dec_config.len() as u8], &dec_config]);
    let mut es = vec![0, 0, 0];
    es.extend_from_slice(&dec_config);
    es.extend_from_slice(&[6, 1, 2]);
    full(b"esds", 0, 0, &cat(&[&[3, es.len() as u8], &es]))
}

/// One sample of a hand-built track.
#[derive(Clone, Copy)]
pub struct S {
    pub size: u32,
    pub dur: u32,
    pub cto: i32,
    pub sync: bool,
}

/// A hand-built progressive track.
pub struct Prog {
    pub handler: [u8; 4],
    pub timescale: u32,
    pub entry: Vec<u8>,
    pub samples: Vec<S>,
    /// Samples per chunk.
    pub per_chunk: usize,
    pub co64: bool,
    /// `(segment duration in movie ticks, media_time)` edits.
    pub edits: Vec<(u32, i32)>,
    /// `ctts` version (1 allows negative offsets).
    pub ctts_version: u8,
    /// Write `stss` (otherwise every sample is sync).
    pub stss: bool,
    /// Use one `stsz` constant size instead of a table.
    pub constant_size: bool,
}

impl Prog {
    /// A video track of `n` samples of `size` bytes, 100 ticks apart.
    pub fn video(n: usize, size: u32) -> Prog {
        Prog {
            handler: *b"vide",
            timescale: 1000,
            entry: video_entry(b"avc1", b"avcC", 64, 48),
            samples: (0..n)
                .map(|i| S {
                    size,
                    dur: 100,
                    cto: 0,
                    sync: i % 4 == 0,
                })
                .collect(),
            per_chunk: 3,
            co64: false,
            edits: vec![],
            ctts_version: 0,
            stss: true,
            constant_size: false,
        }
    }

    /// An AAC audio track of `n` samples of `size` bytes, 1024 ticks apart.
    pub fn audio(n: usize, size: u32) -> Prog {
        Prog {
            handler: *b"soun",
            timescale: 44100,
            entry: audio_entry(b"mp4a", 0, 2, 44100, &esds(0x40, &[0x12, 0x10])),
            samples: (0..n)
                .map(|_| S {
                    size,
                    dur: 1024,
                    cto: 0,
                    sync: true,
                })
                .collect(),
            per_chunk: 5,
            co64: false,
            edits: vec![],
            ctts_version: 0,
            stss: false,
            constant_size: false,
        }
    }
}

/// Byte that every sample of track `id` (1-based), number `i`, is filled with.
pub fn fill(id: u32, i: usize) -> u8 {
    (id as u8) << 4 | (i % 16) as u8
}

/// Builds a progressive MP4: `ftyp`, one `mdat` holding every chunk, then `moov`.
pub fn progressive(tracks: &[Prog]) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"isom\0\0\x02\0isomiso2");
    let mut mdat = Vec::new();
    let data_start = ftyp.len() as u64 + 8;
    let mut traks = Vec::new();
    for (ti, t) in tracks.iter().enumerate() {
        let id = ti as u32 + 1;
        let mut chunk_offsets = Vec::new();
        let mut counts = Vec::new();
        for (ci, chunk) in t.samples.chunks(t.per_chunk).enumerate() {
            chunk_offsets.push(data_start + mdat.len() as u64);
            counts.push(chunk.len() as u32);
            for (k, s) in chunk.iter().enumerate() {
                let i = ci * t.per_chunk + k;
                mdat.extend(std::iter::repeat_n(fill(id, i), s.size as usize));
            }
        }
        traks.push(prog_trak(t, id, &chunk_offsets, &counts));
    }
    let mvhd = full(
        b"mvhd",
        0,
        0,
        &cat(&[&[0; 8], &b32(1000), &b32(0), &[0; 80]]),
    );
    let moov = bx(b"moov", &cat(&[&mvhd, &traks.concat()]));
    cat(&[&ftyp, &bx(b"mdat", &mdat), &moov])
}

fn prog_trak(t: &Prog, id: u32, offsets: &[u64], counts: &[u32]) -> Vec<u8> {
    let tkhd = full(b"tkhd", 0, 3, &cat(&[&[0; 8], &b32(id), &[0; 68]]));
    let mdhd = full(
        b"mdhd",
        0,
        0,
        &cat(&[&[0; 8], &b32(t.timescale), &b32(0), &[0; 4]]),
    );
    let hdlr = full(
        b"hdlr",
        0,
        0,
        &cat(&[&[0; 4], &t.handler, &[0; 12], b"x\0"]),
    );
    let stsd = full(b"stsd", 0, 0, &cat(&[&b32(1), &t.entry]));
    let mut stts = Vec::new();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for s in &t.samples {
        match runs.last_mut() {
            Some((n, d)) if *d == s.dur => *n += 1,
            _ => runs.push((1, s.dur)),
        }
    }
    stts.extend(b32(runs.len() as u32));
    for (n, d) in &runs {
        stts.extend(b32(*n));
        stts.extend(b32(*d));
    }
    let mut stbl = cat(&[&stsd, &full(b"stts", 0, 0, &stts)]);
    if t.samples.iter().any(|s| s.cto != 0) {
        let mut c = b32(t.samples.len() as u32);
        for s in &t.samples {
            c.extend(b32(1));
            c.extend(s.cto.to_be_bytes());
        }
        stbl.extend(full(b"ctts", t.ctts_version, 0, &c));
    }
    if t.stss {
        let sync: Vec<u32> = t
            .samples
            .iter()
            .enumerate()
            .filter(|(_, s)| s.sync)
            .map(|(i, _)| i as u32 + 1)
            .collect();
        let mut c = b32(sync.len() as u32);
        for s in sync {
            c.extend(b32(s));
        }
        stbl.extend(full(b"stss", 0, 0, &c));
    }
    let mut stsc = b32(1);
    stsc.extend(b32(1));
    stsc.extend(b32(t.per_chunk as u32));
    stsc.extend(b32(1));
    if counts.last() != counts.first() {
        // a short last chunk gets its own run
        stsc = b32(2);
        for e in [
            (1u32, t.per_chunk as u32),
            (counts.len() as u32, *counts.last().unwrap()),
        ] {
            stsc.extend(b32(e.0));
            stsc.extend(b32(e.1));
            stsc.extend(b32(1));
        }
    }
    stbl.extend(full(b"stsc", 0, 0, &stsc));
    let mut stsz = if t.constant_size {
        cat(&[&b32(t.samples[0].size), &b32(t.samples.len() as u32)])
    } else {
        let mut z = cat(&[&b32(0), &b32(t.samples.len() as u32)]);
        for s in &t.samples {
            z.extend(b32(s.size));
        }
        z
    };
    stbl.extend(full(b"stsz", 0, 0, &std::mem::take(&mut stsz)));
    let mut co = b32(offsets.len() as u32);
    for o in offsets {
        if t.co64 {
            co.extend(o.to_be_bytes());
        } else {
            co.extend(b32(*o as u32));
        }
    }
    stbl.extend(full(if t.co64 { b"co64" } else { b"stco" }, 0, 0, &co));
    let minf = bx(b"minf", &bx(b"stbl", &stbl));
    let mdia = bx(b"mdia", &cat(&[&mdhd, &hdlr, &minf]));
    let mut trak = cat(&[&tkhd]);
    if !t.edits.is_empty() {
        let mut e = b32(t.edits.len() as u32);
        for (d, m) in &t.edits {
            e.extend(b32(*d));
            e.extend(m.to_be_bytes());
            e.extend(b32(0x0001_0000));
        }
        trak.extend(bx(b"edts", &full(b"elst", 0, 0, &e)));
    }
    trak.extend(mdia);
    bx(b"trak", &trak)
}

// ---- Matroska ----------------------------------------------------------------

use telluride::container::mkv_write::{id_bytes, vint};

/// An EBML element.
pub fn el(id: u32, payload: &[u8]) -> Vec<u8> {
    cat(&[&id_bytes(id), &vint(payload.len() as u64), payload])
}

/// An unsigned integer element.
pub fn el_u(id: u32, v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = b.iter().take_while(|x| **x == 0).count().min(7);
    el(id, &b[skip..])
}

/// A `TrackEntry` for the tests.
pub fn track_entry(number: u64, kind: u64, codec: &str, private: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut e = cat(&[
        &el_u(0xD7, number),
        &el_u(0x83, kind),
        &el(0x86, codec.as_bytes()),
    ]);
    if !private.is_empty() {
        e.extend(el(0x63A2, private));
    }
    e.extend_from_slice(extra);
    el(0xAE, &e)
}

/// A `SimpleBlock` payload element.
pub fn simple_block(track: u8, rel: i16, flags: u8, data: &[u8]) -> Vec<u8> {
    let mut p = vec![0x80 | track];
    p.extend(rel.to_be_bytes());
    p.push(flags);
    p.extend_from_slice(data);
    el(0xA3, &p)
}

/// The EBML header of a Matroska or WebM file.
pub fn ebml_header(doc: &str) -> Vec<u8> {
    el(
        0x1A45_DFA3,
        &cat(&[&el_u(0x4286, 1), &el(0x4282, doc.as_bytes())]),
    )
}

/// A Matroska file around `segment_children`, with sizes known.
pub fn matroska(doc: &str, segment_children: &[Vec<u8>]) -> Vec<u8> {
    cat(&[
        &ebml_header(doc),
        &el(0x1853_8067, &segment_children.concat()),
    ])
}

// ---- MPEG-TS -----------------------------------------------------------------

/// Packs `payload` into 188-byte TS packets of `pid` (the first with PUSI),
/// padding the last with an adaptation field.
pub fn ts_packets(pid: u16, payload: &[u8], cc: &mut u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = payload;
    let mut first = true;
    while !rest.is_empty() || first {
        let take = rest.len().min(184);
        let mut p = vec![0x47, (pid >> 8) as u8 & 0x1F, pid as u8, 0];
        if first {
            p[1] |= 0x40;
        }
        if take < 184 {
            let pad = 184 - take;
            p[3] = 0x30 | (*cc & 0xF);
            if pad == 1 {
                p.push(0);
            } else {
                p.push(pad as u8 - 1);
                p.push(0);
                p.extend(std::iter::repeat_n(0xFF, pad - 2));
            }
        } else {
            p[3] = 0x10 | (*cc & 0xF);
        }
        p.extend_from_slice(&rest[..take]);
        *cc = cc.wrapping_add(1);
        rest = &rest[take..];
        first = false;
        out.extend(p);
    }
    out
}

/// A PSI section (pointer field, table, CRC placeholder) for PID `pid`.
pub fn psi(pid: u16, table_id: u8, body: &[u8]) -> Vec<u8> {
    let len = body.len() + 4;
    let mut s = vec![table_id, 0xB0 | (len >> 8) as u8, len as u8];
    s.extend_from_slice(body);
    s.extend_from_slice(&[0; 4]);
    let mut payload = vec![0u8];
    payload.extend(s);
    ts_packets(pid, &payload, &mut 0)
}

/// A PAT announcing one program whose PMT is on `pmt_pid`.
pub fn pat(pmt_pid: u16) -> Vec<u8> {
    psi(
        0,
        0,
        &cat(&[
            &[0, 1, 0xC1, 0, 0],
            &[0, 1, 0xE0 | (pmt_pid >> 8) as u8, pmt_pid as u8],
        ]),
    )
}

/// A PMT with `(stream_type, pid, descriptors)` streams.
pub fn pmt(pmt_pid: u16, streams: &[(u8, u16, Vec<u8>)]) -> Vec<u8> {
    let mut body = vec![0, 1, 0xC1, 0, 0, 0xE1, 0x00, 0xF0, 0x00];
    for (t, pid, d) in streams {
        body.extend([
            *t,
            0xE0 | (*pid >> 8) as u8,
            *pid as u8,
            0xF0 | (d.len() >> 8) as u8,
            d.len() as u8,
        ]);
        body.extend_from_slice(d);
    }
    psi(pmt_pid, 2, &body)
}

/// A PES packet with PTS (and DTS when different).
pub fn pes(stream_id: u8, pts: i64, dts: Option<i64>, payload: &[u8]) -> Vec<u8> {
    let ts = |marker: u8, v: i64| -> Vec<u8> {
        vec![
            marker << 4 | ((v >> 30) as u8 & 7) << 1 | 1,
            (v >> 22) as u8,
            ((v >> 15) as u8 & 0x7F) << 1 | 1,
            (v >> 7) as u8,
            ((v as u8) & 0x7F) << 1 | 1,
        ]
    };
    let mut h = vec![0, 0, 1, stream_id, 0, 0, 0x80];
    match dts {
        Some(d) => {
            h.extend([0xC0, 10]);
            h.extend(ts(3, pts));
            h.extend(ts(1, d));
        }
        None => {
            h.extend([0x80, 5]);
            h.extend(ts(2, pts));
        }
    }
    h.extend_from_slice(payload);
    h
}

/// An ADTS frame (AAC-LC, 22.05 kHz, mono) around `payload`.
pub fn adts(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 7;
    let mut f = vec![
        0xFF,
        0xF1,
        0x40 | (7 << 2),
        0x40 | ((len >> 11) as u8 & 3),
        (len >> 3) as u8,
        ((len & 7) as u8) << 5 | 0x1F,
        0xFC,
    ];
    f.extend_from_slice(payload);
    f
}

/// Annex B stream of NAL units with 4-byte start codes.
pub fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    nals.iter()
        .flat_map(|n| [&[0u8, 0, 0, 1][..], n].concat())
        .collect()
}
