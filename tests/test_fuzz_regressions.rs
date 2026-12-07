//! Replays every crash input the fuzzers ever found, without libFuzzer, so
//! `cargo test` keeps them fixed. To add one: copy the artifact into
//! `tests/fixtures/fuzz/<target>/regression-<hash>` and (if the target is new)
//! add its replay function below.

mod common;
use std::path::PathBuf;
use telluride::url::{percent_decode, percent_encode, Url};

fn inputs(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fuzz")
        .join(target);
    let mut out: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// Same assertions as `fuzz/fuzz_targets/url_parse.rs`.
fn replay_url_parse(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let (a, b) = s.split_once('\n').unwrap_or((s, ""));
    if let Ok(u) = Url::parse(a) {
        let again = Url::parse(&u.to_string()).expect("a printed URL must parse");
        assert_eq!(again, u);
        let _ = u.join(b);
        let _ = u.query_pairs();
    }
    assert_eq!(percent_decode(&percent_encode(s)), s);
}

/// Hosts like `:` or with NUL bytes used to parse but print unparseable URLs.
#[test]
fn test_url_parse_regressions() {
    let all = inputs("url_parse");
    assert!(!all.is_empty());
    for (name, data) in all {
        replay_url_parse(&data);
        eprintln!("replayed {name}");
    }
}

/// The minimized cases, spelled out.
#[test]
fn test_hosts_with_delimiters_or_controls_are_rejected() {
    for bad in [
        "a://::/",
        "a://:/",
        "a://\0f/",
        "http://a b/",
        "http://a\tb/",
        "http://[zz]/",
        "http://[]/",
        "http://a<b/",
        "http://a|b/",
    ] {
        assert!(Url::parse(bad).is_err(), "{bad:?}");
    }
    for good in [
        "http://a-b.c_d/",
        "http://[2001:db8::1]/",
        "http://xn--nxasmq6b.example/",
        "http://日本語.jp/",
    ] {
        assert!(Url::parse(good).is_ok(), "{good:?}");
    }
}

/// Replays for the manifest and format layer (`src/formats`). Kept in a
/// module so the imports do not touch the shared header above.
mod formats_replay {
    use super::inputs;
    use telluride::formats::m3u8::{
        is_media_playlist, parse_attributes, parse_master, parse_media, M3u8Options,
    };
    use telluride::formats::mpd::{parse_mpd, MpdOptions};
    use telluride::formats::sort::{parse_bytes, sort_by_preference, sort_formats, SortSpec};
    use telluride::formats::MAX_SEGMENTS;
    use telluride::model::Format;
    use telluride::url::Url;

    fn text(data: &[u8]) -> Option<&str> {
        std::str::from_utf8(data).ok()
    }

    /// Same assertions as `fuzz/fuzz_targets/m3u8_master.rs`.
    fn replay_m3u8_master(data: &[u8]) {
        let Some(text) = text(data) else { return };
        let base = Url::parse("https://example.com/a/b/master.m3u8?q=1").unwrap();
        let _ = parse_attributes(text);
        let _ = is_media_playlist(text);
        for opts in [
            M3u8Options::default(),
            M3u8Options {
                m3u8_id: None,
                live: true,
            },
        ] {
            if let Ok(mut master) = parse_master(text, &base, &opts) {
                sort_by_preference(&mut master.formats, &SortSpec::default());
            }
        }
    }

    /// Same assertions as `fuzz/fuzz_targets/m3u8_media.rs`.
    fn replay_m3u8_media(data: &[u8]) {
        let Some(text) = text(data) else { return };
        let base = Url::parse("https://example.com/a/b/p.m3u8").unwrap();
        let Ok(p) = parse_media(text, &base) else {
            return;
        };
        assert!(p.total_duration.is_finite() && p.total_duration >= 0.0);
        for s in &p.segments {
            match s.key {
                Some(i) => {
                    assert!(i < p.keys.len());
                    assert!(p.iv_for(s).is_some());
                }
                None => assert!(p.iv_for(s).is_none()),
            }
            assert!(s.duration.is_finite() && s.duration >= 0.0);
        }
    }

    /// Same assertions as `fuzz/fuzz_targets/mpd_parse.rs`.
    fn replay_mpd_parse(data: &[u8]) {
        let Some(text) = text(data) else { return };
        let base = Url::parse("https://example.com/a/manifest.mpd").unwrap();
        for opts in [MpdOptions::default(), MpdOptions { mpd_id: None }] {
            if let Ok(mut mpd) = parse_mpd(text, &base, &opts) {
                let n: usize = mpd.formats.iter().map(|f| f.fragments.len()).sum();
                assert!(n <= MAX_SEGMENTS * 2, "segment cap exceeded: {n}");
                sort_by_preference(&mut mpd.formats, &SortSpec::default());
            }
        }
    }

    /// Same assertions as `fuzz/fuzz_targets/sort_formats.rs`, on the text
    /// side (the byte-built formats are covered by `test_format_sort.rs`).
    fn replay_sort_formats(data: &[u8]) {
        let Some(text) = text(data) else { return };
        let _ = parse_bytes(text);
        let fields: Vec<&str> = text.split(',').take(8).collect();
        let _ = SortSpec::parse(&fields);
        let mut formats: Vec<Format> = text
            .split('\n')
            .take(24)
            .enumerate()
            .map(|(i, line)| {
                let mut f = Format::new(format!("f{i}"), "https://e.com/x", "mp4");
                f.vcodec = line.chars().take(12).collect();
                f.height = line.len().try_into().ok();
                f
            })
            .collect();
        sort_formats(&mut formats);
        let once: Vec<String> = formats.iter().map(|f| f.format_id.clone()).collect();
        sort_formats(&mut formats);
        let twice: Vec<String> = formats.iter().map(|f| f.format_id.clone()).collect();
        assert_eq!(once, twice);
    }

    fn replay_all(target: &str, replay: fn(&[u8])) {
        let all = inputs(target);
        assert!(!all.is_empty(), "{target} has no inputs");
        for (name, data) in all {
            replay(&data);
            eprintln!("replayed {target}/{name}");
        }
    }

    #[test]
    fn test_m3u8_master_regressions() {
        replay_all("m3u8_master", replay_m3u8_master);
    }

    #[test]
    fn test_m3u8_media_regressions() {
        replay_all("m3u8_media", replay_m3u8_media);
    }

    #[test]
    fn test_mpd_parse_regressions() {
        replay_all("mpd_parse", replay_mpd_parse);
    }

    #[test]
    fn test_sort_formats_regressions() {
        replay_all("sort_formats", replay_sort_formats);
    }
}

/// Answers every request with the fuzz input, as `fuzz/fuzz_targets/site_pages.rs` does.
struct EverywhereStub(Vec<u8>);

impl telluride::http::Fetcher for EverywhereStub {
    fn fetch(
        &self,
        req: &telluride::http::Request,
    ) -> telluride::error::Result<telluride::http::Response> {
        Ok(telluride::http::Response {
            status: 200,
            final_url: req.url.clone(),
            headers: std::collections::BTreeMap::new(),
            body: self.0.clone(),
        })
    }

    fn open(
        &self,
        req: &telluride::http::Request,
    ) -> telluride::error::Result<telluride::http::Stream> {
        let r = self.fetch(req)?;
        Ok(telluride::http::Stream {
            status: r.status,
            headers: r.headers,
            reader: Box::new(std::io::Cursor::new(r.body)),
        })
    }
}

/// Same loop as the `site_pages` fuzz target: every sample URL against one body.
fn replay_site_pages(data: &[u8]) {
    let stub = EverywhereStub(data.to_vec());
    let ctx = telluride::extractor::Context {
        fetcher: &stub,
        max_entries: 50,
    };
    for sample in telluride::scrape::SAMPLE_URLS {
        let Ok(url) = Url::parse(sample) else {
            continue;
        };
        if let Some(extractor) = telluride::extractor::find(&url) {
            let _ = extractor.extract(&ctx, &url);
        }
    }
}

/// Pages that point at themselves (an external player or a quoted post that is
/// the page itself) used to recurse through `url_result`-style delegation
/// until the stack ran out; `scrape::delegate` now cuts chains after 3 hops.
#[test]
fn test_site_pages_regressions() {
    let all = inputs("site_pages");
    assert!(all.len() >= 3);
    for (name, data) in all {
        replay_site_pages(&data);
        eprintln!("replayed {name}");
    }
}

/// Same assertions as `fuzz/fuzz_targets/progress_format.rs`: the formatters never panic, and a
/// line whose numbers are in the range printed with K..P units parses with FrostWire's regex.
fn replay_progress_format(data: &[u8]) {
    use telluride::download::progress::*;
    let regex = regex::Regex::new(concat!(
        "(?is)",
        r"(?<percentage>\d{1,3}\.\d{1,3})",
        r"\% of .*?",
        r"(?<size>\d+\.\d{1,3})",
        r"(?<unitSize>[KMGTP]iB) at.*?",
        r"(?<rate>\d+\.\d{1,3})",
        r"(?<unitRate>[KMGTP]iB/s) ETA ",
        r"(?<eta>\d{1,3}\:\d{1,3})",
    ))
    .unwrap();
    let mut d = data;
    let mut take = || {
        let n = d.len().min(8);
        let mut b = [0u8; 8];
        b[..n].copy_from_slice(&d[..n]);
        d = &d[n..];
        u64::from_le_bytes(b)
    };
    let (downloaded, total) = (take(), take());
    let speed = f64::from_bits(take());
    let (eta, flags) = (take(), take());
    let snap = Snapshot {
        downloaded,
        total: (flags & 1 == 0).then_some(total),
        total_estimate: (flags & 2 == 0).then_some(total),
        speed: (flags & 4 == 0).then_some(speed),
        eta: (flags & 8 == 0).then_some(eta),
        elapsed: (flags & 16 == 0).then_some(eta),
        fragment: (flags & 32 == 0).then_some((downloaded, (flags & 64 == 0).then_some(total))),
    };
    let line = render_downloading(&snap);
    assert!(line.starts_with("[download] "));
    let _ = render_finished(total, speed);
    let pib6 = 1_152_921_504_606_846_976.0_f64;
    let known = snap
        .total
        .is_some_and(|t| (1024.0..pib6).contains(&(t as f64)))
        && snap
            .speed
            .is_some_and(|s| s.is_finite() && (1024.0..pib6).contains(&s))
        && snap.eta.is_some_and(|e| e < 100 * 3600);
    if known {
        assert!(regex.is_match(&line), "{line}");
    }
}

#[test]
fn test_progress_format_regressions() {
    let all = inputs("progress_format");
    assert!(!all.is_empty());
    for (name, data) in all {
        replay_progress_format(&data);
        eprintln!("ok {name}");
    }
}

/// The fuzz crash of 2026-11-30: a size just below 1 EiB was printed as `1.00EiB` because the
/// unit came from a logarithm that rounds up to exactly 6.0; FrostWire's regex has no E unit. The
/// unit is now chosen by comparison, so the value stays in PiB, and exact powers still roll over.
#[test]
fn test_a_size_just_below_a_unit_boundary_stays_in_the_smaller_unit() {
    use telluride::download::progress::format_bytes;
    assert_eq!(
        format_bytes(1_152_921_504_606_845_953u64 as f64),
        "1024.00PiB"
    );
    for k in 1..=6 {
        let boundary = 1024f64.powi(k);
        let below = format_bytes(boundary - boundary * 1e-15 - 1.0);
        let at = format_bytes(boundary);
        assert!(!below.starts_with("1.00"), "{k}: {below}");
        assert!(at.starts_with("1.00"), "{k}: {at}");
    }
}

/// Replays for the container layer (`src/container`): the same assertions as
/// `fuzz/fuzz_targets/{mp4_read,mkv_read,ts_demux}.rs`.
mod container_replay {
    use super::inputs;
    use std::io::Cursor;
    use telluride::container::mkv_read;
    use telluride::container::mkv_write::{codec_id, MkvWriter};
    use telluride::container::mp4_read::read_tracks;
    use telluride::container::mp4_write::{Mp4Writer, SampleMeta};
    use telluride::container::ts::remux;
    use telluride::container::{MAX_SAMPLE_SIZE, MAX_TIME};

    /// A 64-bit box size near `u64::MAX` made `pos + size` overflow (debug panic,
    /// wrong cut-off check in release). It must be an error, never a panic.
    #[test]
    fn test_mp4_read_huge_box_size_is_an_error() {
        for kind in [b"free", b"mdat", b"moov"] {
            // an 8-byte box first, so the huge one starts at pos 8
            let mut data = vec![0, 0, 0, 8, b'f', b'r', b'e', b'e', 0, 0, 0, 1];
            data.extend_from_slice(kind);
            data.extend_from_slice(&u64::MAX.to_be_bytes());
            data.extend_from_slice(&[0u8; 16]);
            let r = read_tracks(&mut Cursor::new(&data[..]));
            assert!(r.is_err() || r.unwrap().is_empty());
        }
    }

    /// Same assertions as `fuzz/fuzz_targets/mp4_read.rs`.
    fn replay_mp4_read(data: &[u8]) {
        let Ok(tracks) = read_tracks(&mut Cursor::new(data)) else {
            return;
        };
        let mut total = 0u64;
        for t in &tracks {
            assert!(t.meta.timescale > 0 && !t.samples.is_empty());
            for s in &t.samples {
                assert!(s.size <= MAX_SAMPLE_SIZE);
                assert!(s.offset + u64::from(s.size) <= data.len() as u64);
                total += u64::from(s.size);
            }
        }
        let count: usize = tracks.iter().map(|t| t.samples.len()).sum();
        if total > 1 << 20 || count > 20_000 || tracks.is_empty() {
            return;
        }
        let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
        for t in &tracks {
            let id = w.add_track(t.meta.clone()).unwrap();
            for s in &t.samples {
                let bytes = &data[s.offset as usize..s.offset as usize + s.size as usize];
                let m = SampleMeta {
                    dts: s.dts,
                    cto: s.cto,
                    dur: s.dur,
                    sync: s.sync,
                };
                w.write_sample(id, m, bytes).unwrap();
            }
        }
        let mut out = w.finish().unwrap();
        let back = read_tracks(&mut out).unwrap();
        assert_eq!(back.len(), tracks.len());
        for (a, b) in tracks.iter().zip(&back) {
            assert_eq!(a.samples.len(), b.samples.len());
            for (x, y) in a.samples.iter().zip(&b.samples) {
                assert_eq!((x.size, x.sync, x.dur), (y.size, y.sync, y.dur));
            }
        }
    }

    /// Same assertions as `fuzz/fuzz_targets/mkv_read.rs`.
    fn replay_mkv_read(data: &[u8]) {
        let Ok(tracks) = mkv_read::read_tracks(&mut Cursor::new(data)) else {
            return;
        };
        let mut total = 0u64;
        for t in &tracks {
            assert!(t.meta.timescale > 0);
            for s in &t.samples {
                assert!(s.size <= MAX_SAMPLE_SIZE);
                assert!(s.offset + u64::from(s.size) <= data.len() as u64);
                assert!(s.dts.abs() <= 2 * MAX_TIME);
                total += u64::from(s.size);
            }
        }
        let count: usize = tracks.iter().map(|t| t.samples.len()).sum();
        let metas: Vec<_> = tracks.iter().map(|t| t.meta.clone()).collect();
        if total > 1 << 20 || count > 20_000 || tracks.is_empty() {
            return;
        }
        if metas.iter().any(|m| codec_id(m).is_err()) {
            return;
        }
        let Ok(mut w) = MkvWriter::new(Cursor::new(Vec::new()), false, &metas) else {
            return;
        };
        for (i, t) in tracks.iter().enumerate() {
            for s in &t.samples {
                let ms = s.dts * 1000 / i64::from(t.meta.timescale);
                if ms >= 0 {
                    let bytes = &data[s.offset as usize..s.offset as usize + s.size as usize];
                    w.write_block(i, ms, 0, s.sync, bytes).unwrap();
                }
            }
        }
        let mut out = w.finish().unwrap();
        mkv_read::read_tracks(&mut out).unwrap();
    }

    /// Same assertions as `fuzz/fuzz_targets/ts_demux.rs`.
    fn replay_ts_demux(data: &[u8]) {
        let Ok(out) = remux(data, Cursor::new(Vec::new())) else {
            return;
        };
        let bytes = out.into_inner();
        let tracks = read_tracks(&mut Cursor::new(&bytes)).unwrap();
        assert!(!tracks.is_empty());
        for t in &tracks {
            for s in &t.samples {
                assert!(s.offset + u64::from(s.size) <= bytes.len() as u64);
            }
        }
    }

    fn replay_all(target: &str, replay: fn(&[u8])) {
        let all = inputs(target);
        assert!(!all.is_empty(), "{target} has no inputs");
        for (name, data) in all {
            replay(&data);
            eprintln!("replayed {target}/{name}");
        }
    }

    #[test]
    fn test_mp4_read_regressions() {
        replay_all("mp4_read", replay_mp4_read);
    }

    #[test]
    fn test_mkv_read_regressions() {
        replay_all("mkv_read", replay_mkv_read);
    }

    #[test]
    fn test_ts_demux_regressions() {
        replay_all("ts_demux", replay_ts_demux);
    }
}
