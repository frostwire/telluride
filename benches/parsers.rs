#![allow(missing_docs)] // criterion_group! expands to undocumented public items

//! Parser benchmarks. Run: `cargo bench 2>&1 | tee bench.txt`

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use telluride::formats::codecs::parse_codecs;
use telluride::formats::m3u8::{parse_master, parse_media, M3u8Options};
use telluride::formats::mpd::{parse_mpd, MpdOptions};
use telluride::formats::sort::{sort_formats, SortSpec};
use telluride::model::Format;
use telluride::url::Url;

fn bench_url(c: &mut Criterion) {
    c.bench_function("url_parse_join", |b| {
        b.iter(|| {
            let base =
                Url::parse(std::hint::black_box("https://example.com/a/b/c.html?x=1#f")).unwrap();
            std::hint::black_box(base.join("../d/e.mp4?y=2").unwrap())
        })
    });
}

/// 200 variants plus 12 audio renditions and 4 subtitle tracks.
fn big_master() -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:6\n");
    for g in 0..4 {
        for l in 0..3 {
            s += &format!("#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud{g}\",NAME=\"Lang{l}\",LANGUAGE=\"l{l}\",DEFAULT=YES,AUTOSELECT=YES,URI=\"audio/{g}/{l}/prog.m3u8\"\n");
        }
        s += &format!("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"sub\",NAME=\"S{g}\",LANGUAGE=\"s{g}\",URI=\"subs/{g}.m3u8\"\n");
    }
    for i in 0..200 {
        let (w, h) = (320 + i * 16, 180 + i * 9);
        s += &format!("#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH={},BANDWIDTH={},CODECS=\"avc1.64002a,mp4a.40.2\",RESOLUTION={w}x{h},FRAME-RATE=29.970,AUDIO=\"aud{}\",SUBTITLES=\"sub\"\nv{i}/prog_index.m3u8\n", 200_000 + i * 31_000, 210_000 + i * 31_000, i % 4);
    }
    s
}

fn big_media(n: usize) -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"719@0\"\n");
    for i in 0..n {
        s += &format!(
            "#EXTINF:6.00000,\n#EXT-X-BYTERANGE:1508000@{}\nseg/main-{i}.mp4\n",
            719 + i * 1_508_000
        );
    }
    s + "#EXT-X-ENDLIST\n"
}

/// One period, 4 video and 2 audio representations of `n` timeline segments.
fn big_mpd(n: usize) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT6000S"><Period>"#,
    );
    for (kind, mime, codecs, ids) in [
        (
            "video",
            "video/mp4",
            "avc1.64001f",
            &["v1", "v2", "v3", "v4"][..],
        ),
        ("audio", "audio/mp4", "mp4a.40.2", &["a1", "a2"][..]),
    ] {
        s += &format!(
            r#"<AdaptationSet contentType="{kind}" mimeType="{mime}" codecs="{codecs}"><SegmentTemplate timescale="1000" media="$RepresentationID$/seg-$Time$.m4s" initialization="$RepresentationID$/init.mp4" startNumber="1"><SegmentTimeline>"#
        );
        for i in 0..n / 10 {
            s += &format!(r#"<S t="{}" d="6000" r="9"/>"#, i * 60_000);
        }
        s += "</SegmentTimeline></SegmentTemplate>";
        for (k, id) in ids.iter().enumerate() {
            s += &format!(
                r#"<Representation id="{id}" bandwidth="{}" width="{}" height="{}" frameRate="30000/1001"/>"#,
                300_000 * (k + 1),
                640 * (k + 1),
                360 * (k + 1)
            );
        }
        s += "</AdaptationSet>";
    }
    s + "</Period></MPD>"
}

fn many_formats(n: usize) -> Vec<Format> {
    (0..n)
        .map(|i| {
            let mut f = Format::new(
                format!("f{i}"),
                "https://e.com/x.mp4",
                ["mp4", "webm", "m4a"][i % 3],
            );
            f.vcodec = ["avc1.64001f", "vp09.02.10.10", "av01.0.08M.10", "none"][i % 4].into();
            f.acodec = ["mp4a.40.2", "opus", "none"][i % 3].into();
            f.height = Some(144 + (i as u32 * 37) % 2000);
            f.tbr = Some(100.0 + (i * 53 % 9000) as f64);
            f.fps = Some([24.0, 30.0, 60.0][i % 3]);
            f
        })
        .collect()
}

fn bench_m3u8(c: &mut Criterion) {
    let base = Url::parse("https://cdn.example.com/hls/master.m3u8").unwrap();
    let master = big_master();
    let mut g = c.benchmark_group("m3u8");
    g.throughput(Throughput::Bytes(master.len() as u64));
    g.bench_function("master_200_variants", |b| {
        b.iter(|| {
            parse_master(
                std::hint::black_box(&master),
                &base,
                &M3u8Options::default(),
            )
            .unwrap()
        })
    });
    let media = big_media(10_000);
    g.throughput(Throughput::Bytes(media.len() as u64));
    g.bench_function("media_10k_segments", |b| {
        b.iter(|| parse_media(std::hint::black_box(&media), &base).unwrap())
    });
    g.finish();
}

fn bench_mpd(c: &mut Criterion) {
    let base = Url::parse("https://cdn.example.com/dash/manifest.mpd").unwrap();
    let mpd = big_mpd(1000);
    let mut g = c.benchmark_group("mpd");
    g.throughput(Throughput::Bytes(mpd.len() as u64));
    g.bench_function("1000_segments_6_representations", |b| {
        b.iter(|| parse_mpd(std::hint::black_box(&mpd), &base, &MpdOptions::default()).unwrap())
    });
    g.finish();
}

fn bench_formats(c: &mut Criterion) {
    let mut g = c.benchmark_group("formats");
    g.bench_function("parse_codecs", |b| {
        b.iter(|| {
            parse_codecs(std::hint::black_box(
                "avc1.640028, mp4a.40.2, hvc1.2.4.L123.B0",
            ))
        })
    });
    let formats = many_formats(200);
    g.bench_function("sort_200_formats", |b| {
        b.iter(|| {
            let mut v = std::hint::black_box(formats.clone());
            sort_formats(&mut v);
            v
        })
    });
    let spec = SortSpec::parse(&[
        "quality", "res", "fps", "hdr:12", "source", "vcodec", "channels", "acodec", "lang",
        "proto",
    ])
    .unwrap();
    g.bench_function("sort_200_formats_youtube_spec", |b| {
        b.iter(|| {
            let mut v = std::hint::black_box(formats.clone());
            telluride::formats::sort::sort_by_preference(&mut v, &spec);
            v
        })
    });
    g.finish();
}

criterion_group!(benches, bench_url, bench_m3u8, bench_mpd, bench_formats);
criterion_main!(benches);
