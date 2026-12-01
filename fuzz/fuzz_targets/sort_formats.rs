#![no_main]
//! Sorting arbitrary formats and parsing arbitrary sort specs: no panic, the
//! result is a permutation, and sorting twice changes nothing.
use libfuzzer_sys::fuzz_target;
use telluride::formats::sort::{parse_bytes, sort_by_preference, sort_formats, SortSpec};
use telluride::model::Format;

/// Little-endian reader over the fuzz input; runs dry into zeros.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&mut self) -> u8 {
        match self.0.split_first() {
            Some((b, rest)) => {
                self.0 = rest;
                *b
            }
            None => 0,
        }
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }
    fn f64(&mut self) -> f64 {
        match self.u8() % 6 {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => -0.0,
            _ => f64::from(self.u32()) / 16.0 - 1.0e6,
        }
    }
    fn opt<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> Option<T> {
        (self.u8() % 3 != 0).then(|| f(self))
    }
}

const CODECS: [&str; 10] = [
    "", "none", "unknown", "avc1.64001f", "vp09.02.10.10", "av01.0.08M.10", "hvc1.2.4.L123.B0", "opus",
    "mp4a.40.2", "ec-3",
];
const EXTS: [&str; 7] = ["", "mp4", "webm", "m4a", "flv", "mhtml", "none"];
const PROTOS: [&str; 6] = ["https", "http", "m3u8_native", "http_dash_segments", "rtmp", ""];

fn format(b: &mut Bytes<'_>, i: usize) -> Format {
    let mut f = Format::new(format!("f{}", b.u8() as usize + i), "https://e.com/x", EXTS[b.u8() as usize % 7]);
    f.vcodec = CODECS[b.u8() as usize % 10].into();
    f.acodec = CODECS[b.u8() as usize % 10].into();
    f.height = b.opt(|b| b.u32());
    f.width = b.opt(|b| b.u32());
    f.fps = b.opt(|b| b.f64());
    f.tbr = b.opt(|b| b.f64());
    f.vbr = b.opt(|b| b.f64());
    f.abr = b.opt(|b| b.f64());
    f.filesize = b.opt(|b| u64::from(b.u32()) << 16);
    f.filesize_approx = b.opt(|b| u64::from(b.u32()));
    f.protocol = b.opt(|b| PROTOS[b.u8() as usize % 6].to_string());
    f
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse_bytes(text);
        let fields: Vec<&str> = text.split(',').take(8).collect();
        let _ = SortSpec::parse(&fields);
    }
    let mut b = Bytes(data);
    let n = b.u8() as usize % 24;
    let mut formats: Vec<Format> = (0..n).map(|i| format(&mut b, i)).collect();
    let mut before: Vec<String> = formats.iter().map(|f| f.format_id.clone()).collect();
    sort_formats(&mut formats);
    let once: Vec<String> = formats.iter().map(|f| f.format_id.clone()).collect();
    let mut sorted_before = before.clone();
    sorted_before.sort();
    let mut sorted_once = once.clone();
    sorted_once.sort();
    assert_eq!(sorted_before, sorted_once, "sorting must be a permutation");
    sort_by_preference(&mut formats, &SortSpec::default());
    let twice: Vec<String> = formats.iter().map(|f| f.format_id.clone()).collect();
    assert_eq!(once, twice, "sorting must be idempotent");
    before.clear();
});
