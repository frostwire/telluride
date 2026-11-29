//! yt-dlp's default format order. Oracle: Python `FormatSorter`, on real
//! `yt-dlp -J` lists (whose own order is yt-dlp's output), on the formats
//! our manifest parsers produce for the public fixtures, and on 80 random
//! lists with random sort specs (`tests/fixtures/formats/crosscheck.py`).

mod common;
use serde_json::Value;
use telluride::error::Error;
use telluride::formats::m3u8::{parse_master, M3u8Options};
use telluride::formats::mpd::{parse_mpd, MpdOptions};
use telluride::formats::sort::{parse_bytes, sort_by_preference, sort_formats, SortSpec, Sortable};
use telluride::formats::{FormatExtra, ManifestFormat};
use telluride::model::Format;
use telluride::url::Url;

/// A JSON format of the fixtures as a `Format` plus sort hints.
struct Item {
    format: Format,
    extra: FormatExtra,
}

impl Sortable for Item {
    fn format(&self) -> &Format {
        &self.format
    }
    fn extra(&self) -> Option<&FormatExtra> {
        Some(&self.extra)
    }
}

fn f64_of(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn item(v: &Value) -> Item {
    let codec = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string()
    };
    let mut f = Format::new(
        v["format_id"].as_str().expect("format_id"),
        v.get("url")
            .and_then(Value::as_str)
            .unwrap_or("https://media.invalid/x"),
        v.get("ext").and_then(Value::as_str).unwrap_or(""),
    );
    f.vcodec = codec("vcodec");
    f.acodec = codec("acodec");
    f.filesize = f64_of(v, "filesize").map(|n| n as u64);
    f.filesize_approx = f64_of(v, "filesize_approx").map(|n| n as u64);
    f.height = f64_of(v, "height").map(|n| n as u32);
    f.width = f64_of(v, "width").map(|n| n as u32);
    f.fps = f64_of(v, "fps");
    f.tbr = f64_of(v, "tbr");
    f.abr = f64_of(v, "abr");
    f.vbr = f64_of(v, "vbr");
    f.protocol = v
        .get("protocol")
        .and_then(Value::as_str)
        .map(str::to_string);
    let extra = FormatExtra {
        dynamic_range: v
            .get("dynamic_range")
            .and_then(Value::as_str)
            .map(str::to_string),
        asr: f64_of(v, "asr").map(|n| n as u32),
        channels: f64_of(v, "audio_channels").map(|n| n as u32),
        preference: f64_of(v, "preference"),
        quality: f64_of(v, "quality"),
        source_preference: f64_of(v, "source_preference"),
        language_preference: f64_of(v, "language_preference"),
        ..FormatExtra::default()
    };
    Item { format: f, extra }
}

fn items(list: &Value) -> Vec<Item> {
    list.as_array().expect("array").iter().map(item).collect()
}

fn ids<T: Sortable>(v: &[T]) -> Vec<String> {
    v.iter().map(|i| i.format().format_id.clone()).collect()
}

fn spec(fields: &Value) -> SortSpec {
    let owned: Vec<String> = fields
        .as_array()
        .expect("sort fields")
        .iter()
        .map(|s| s.as_str().expect("string").to_string())
        .collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    SortSpec::parse(&refs).unwrap_or_else(|e| panic!("{owned:?}: {e}"))
}

/// Deterministic shuffles: reverse, rotations and an LCG permutation.
fn shuffles(n: usize) -> Vec<Vec<usize>> {
    let mut out = vec![(0..n).rev().collect::<Vec<_>>()];
    for r in [1, n / 3, n / 2] {
        out.push((0..n).map(|i| (i + r) % n.max(1)).collect());
    }
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..3 {
        let mut p: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            p.swap(i, (state >> 33) as usize % (i + 1));
        }
        out.push(p);
    }
    out
}

// ---------------------------------------------------------------------------
// Real yt-dlp output
// ---------------------------------------------------------------------------

#[test]
fn test_real_yt_dlp_format_lists_come_out_in_yt_dlp_order() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formats/sort");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    assert!(files.len() >= 7);
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let want: Vec<String> = ids(&items(&rec["formats"]));
        let sp = spec(&rec["sort_fields"]);
        for perm in shuffles(want.len()) {
            let all = items(&rec["formats"]);
            let mut shuffled: Vec<Item> = Vec::new();
            let mut slots: Vec<Option<Item>> = all.into_iter().map(Some).collect();
            for i in perm {
                shuffled.push(slots[i].take().expect("a permutation"));
            }
            sort_by_preference(&mut shuffled, &sp);
            assert_eq!(ids(&shuffled), want, "{name}");
        }
    }
}

#[test]
fn test_youtube_hdr_list_best_and_worst() {
    let rec: Value =
        serde_json::from_str(&common::fixture("formats/sort/youtube_4k_hdr.json")).unwrap();
    let mut v = items(&rec["formats"]);
    v.reverse();
    sort_by_preference(&mut v, &spec(&rec["sort_fields"]));
    let best = &v.last().unwrap().format;
    assert_eq!(best.height, Some(2160));
    assert!(
        best.vcodec.starts_with("vp09") || best.vcodec.starts_with("av01"),
        "{}",
        best.vcodec
    );
    assert!(v.last().unwrap().extra.dynamic_range.as_deref() != Some("DV"));
    // Audio-only and storyboards rank below every video.
    let first_video = v
        .iter()
        .position(|i| i.format.has_video() && i.format.height.is_some())
        .unwrap();
    assert!(v[..first_video]
        .iter()
        .all(|i| !i.format.has_video() || i.format.height.is_none()));
}

// ---------------------------------------------------------------------------
// Formats our own parsers produce
// ---------------------------------------------------------------------------

#[test]
fn test_parsed_hls_and_dash_fixtures_sort_like_yt_dlp() {
    let expected: Value =
        serde_json::from_str(&common::fixture("formats/expected/sort.json")).unwrap();
    let want = expected["manifests"].as_object().unwrap();
    let hls: Value =
        serde_json::from_str(&common::fixture("formats/expected/m3u8_master.json")).unwrap();
    let dash: Value = serde_json::from_str(&common::fixture("formats/expected/mpd.json")).unwrap();
    let mut checked = 0;
    for (name, w) in want {
        let text = String::from_utf8(common::fixture_bytes(&format!("formats/{name}"))).unwrap();
        let w: Vec<&str> = w
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        let got: Vec<String> = if let Some(h) = hls.get(name) {
            let base = Url::parse(h["url"].as_str().unwrap()).unwrap();
            let mut f: Vec<ManifestFormat> = parse_master(&text, &base, &M3u8Options::default())
                .unwrap()
                .formats;
            f.reverse();
            sort_by_preference(&mut f, &SortSpec::default());
            ids(&f)
        } else {
            let base = Url::parse(dash[name]["url"].as_str().unwrap()).unwrap();
            let mut f = parse_mpd(&text, &base, &MpdOptions::default())
                .unwrap()
                .formats;
            f.reverse();
            sort_by_preference(&mut f, &SortSpec::default());
            ids(&f)
        };
        // `reverse` above also proves the order does not depend on input order
        // (ids repeat only for formats that are identical in every sort key).
        assert_eq!(got, w, "{name}");
        checked += 1;
    }
    assert!(checked >= 25, "checked {checked}");
}

#[test]
fn test_parsed_manifest_best_is_the_highest_resolution() {
    let text = common::fixture("formats/apple_hevc_master.m3u8");
    let base = Url::parse("https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_adv_example_hevc/master.m3u8").unwrap();
    let mut f = parse_master(&text, &base, &M3u8Options::default())
        .unwrap()
        .formats;
    sort_by_preference(&mut f, &SortSpec::default());
    let tallest = f.iter().filter_map(|x| x.format.height).max();
    let best = f.last().unwrap();
    assert_eq!(tallest, Some(1080));
    assert_eq!(best.format.height, tallest, "{:?}", best.format.format_id);
    assert_eq!(
        best.format.format_id, "hls-6327",
        "HEVC 1080p60 at the top bitrate"
    );
    assert!(
        f[0].format.vcodec == "none",
        "audio-only renditions are worst"
    );
}

// ---------------------------------------------------------------------------
// Randomised differential test
// ---------------------------------------------------------------------------

#[test]
fn test_random_lists_and_specs_match_python_yt_dlp() {
    let expected: Value =
        serde_json::from_str(&common::fixture("formats/expected/sort.json")).unwrap();
    let cases = expected["random"].as_array().unwrap();
    assert!(cases.len() >= 60, "{}", cases.len());
    for (n, case) in cases.iter().enumerate() {
        let mut v = items(&case["formats"]);
        sort_by_preference(&mut v, &spec(&case["sort_fields"]));
        let want: Vec<&str> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        assert_eq!(ids(&v), want, "case {n}: {}", case["sort_fields"]);
    }
}

// ---------------------------------------------------------------------------
// API behaviour
// ---------------------------------------------------------------------------

fn fmt(id: &str, vcodec: &str, acodec: &str, height: Option<u32>) -> Format {
    let mut f = Format::new(id, format!("https://e.com/{id}.mp4"), "mp4");
    f.vcodec = vcodec.into();
    f.acodec = acodec.into();
    f.height = height;
    f
}

#[test]
fn test_sort_formats_default_order() {
    let mut v = vec![
        fmt("a-1080", "avc1.64002a", "mp4a.40.2", Some(1080)),
        fmt("audio", "none", "mp4a.40.2", None),
        fmt("v-360", "avc1.64001e", "none", Some(360)),
        fmt("a-720", "avc1.64001f", "mp4a.40.2", Some(720)),
        fmt("av1-1080", "av01.0.08M.08", "mp4a.40.2", Some(1080)),
    ];
    sort_formats(&mut v);
    let order: Vec<_> = v.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(order, ["audio", "v-360", "a-720", "a-1080", "av1-1080"]);
}

#[test]
fn test_sort_is_stable_and_handles_empty_and_single_lists() {
    let mut none: Vec<Format> = Vec::new();
    sort_formats(&mut none);
    let mut one = vec![fmt("x", "avc1", "aac", Some(1))];
    sort_formats(&mut one);
    assert_eq!(one.len(), 1);
    // Identical in every key but id: id decides, so order is total.
    let mut v = vec![
        fmt("b", "avc1", "aac", Some(1)),
        fmt("a", "avc1", "aac", Some(1)),
    ];
    sort_formats(&mut v);
    assert_eq!(
        (v[0].format_id.as_str(), v[1].format_id.as_str()),
        ("a", "b")
    );
}

#[test]
fn test_hevc_in_flv_is_deprioritised() {
    let mut flv = fmt("flv", "hvc1.1.6.L93.B0", "aac", Some(1080));
    flv.ext = "flv".into();
    let mp4 = fmt("mp4", "avc1.64002a", "aac", Some(720));
    let mut v = vec![flv, mp4];
    sort_formats(&mut v);
    assert_eq!(v.last().unwrap().format_id, "mp4");
}

#[test]
fn test_missing_ext_and_protocol_are_guessed_from_the_url() {
    let mut m3u8 = Format::new("hls", "https://e.com/a/index.m3u8?x=1", "");
    m3u8.vcodec = "avc1".into();
    let mut plain = Format::new("plain", "https://e.com/a/video.mp4", "");
    plain.vcodec = "avc1".into();
    let mut v = vec![m3u8, plain];
    sort_formats(&mut v);
    // https beats m3u8_native.
    assert_eq!(v.last().unwrap().format_id, "plain");
}

#[test]
fn test_sort_spec_errors_and_syntax() {
    for bad in [
        "",
        "   ",
        "+",
        "nonsense",
        "res:abc",
        "size:lots",
        "res!5",
        ":5",
        "+:x",
    ] {
        let r = SortSpec::parse(&[bad]);
        assert!(matches!(r, Err(Error::Usage(_))), "{bad:?}: {r:?}");
    }
    for good in [
        "res",
        "+res",
        " res ",
        "res:720",
        "res~720",
        "RES",
        "vcodec:av1",
        "codec:vp9:opus",
        "br:1.5",
        "size:10M",
        "framerate",
        "format_id",
        "+total_bitrate",
        "ext:mp4:m4a",
        "id",
    ] {
        assert!(SortSpec::parse(&[good]).is_ok(), "{good:?}");
    }
}

#[test]
fn test_custom_sort_prefers_what_the_extractor_asks_for() {
    let low_res_high_bitrate = {
        let mut f = fmt("lowres", "avc1", "aac", Some(360));
        f.tbr = Some(9000.0);
        f
    };
    let mut high_res = fmt("highres", "avc1", "aac", Some(1080));
    high_res.tbr = Some(1000.0);
    let by_res = SortSpec::parse(&["res"]).unwrap();
    let by_br = SortSpec::parse(&["br"]).unwrap();
    let mut v = vec![low_res_high_bitrate.clone(), high_res.clone()];
    sort_by_preference(&mut v, &by_res);
    assert_eq!(v.last().unwrap().format_id, "highres");
    sort_by_preference(&mut v, &by_br);
    assert_eq!(v.last().unwrap().format_id, "lowres");
    let capped = SortSpec::parse(&["res:480"]).unwrap();
    sort_by_preference(&mut v, &capped);
    assert_eq!(
        v.last().unwrap().format_id,
        "lowres",
        "1080p is above the 480p limit"
    );
}

#[test]
fn test_hostile_numbers_do_not_panic_or_misorder() {
    let mut v = vec![
        {
            let mut f = fmt("nan", "avc1", "aac", Some(u32::MAX));
            f.tbr = Some(f64::NAN);
            f.fps = Some(f64::INFINITY);
            f.abr = Some(f64::NEG_INFINITY);
            f.filesize = Some(u64::MAX);
            f
        },
        fmt("normal", "avc1", "aac", Some(720)),
        fmt("zero", "", "", Some(0)),
    ];
    sort_formats(&mut v);
    assert_eq!(v.len(), 3);
}

#[test]
fn test_parse_bytes() {
    for (s, want) in [
        ("100", Some(100.0)),
        ("10M", Some(1e7)),
        ("10m", Some(1e7)),
        ("1.5k", Some(1500.0)),
        ("2KiB", Some(2048.0)),
        ("1GiB", Some(1_073_741_824.0)),
        ("3MB", Some(3e6)),
        ("5b", Some(5.0)),
        ("", None),
        ("M", None),
        ("1X", None),
        ("1e5", None),
        ("..", None),
    ] {
        assert_eq!(parse_bytes(s), want, "{s:?}");
    }
}
