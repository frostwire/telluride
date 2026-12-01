//! Sort and choose formats, entirely offline.
//!
//! An [`telluride::model::Info`] lists its formats **worst to best** in yt-dlp's default order
//! (resolution, then codec, bitrate, container, ...), so "the best" is simply the last one. This
//! example builds an `Info` by hand, shows the sorter putting a shuffled list in order, and then
//! makes the three choices a download UI typically needs:
//!
//! - the best format overall,
//! - the best audio-only format (for an "MP3" button), and
//! - the best format no taller than 480p (for a "small file" button).
//!
//! Nothing here touches the network. It is also a template for filtering the formats of an
//! `Info` you got from [`telluride::app::extract_video`].
//!
//! # Running
//!
//! ```text
//! cargo run --example pick_format
//! ```

use telluride::formats::sort::sort_formats;
use telluride::model::{Format, Info, NO_CODEC};

/// A video format of the given height with the given codec and bitrate.
fn video(id: &str, ext: &str, height: u32, vcodec: &str, tbr: f64) -> Format {
    let mut f = Format::new(id, format!("https://cdn.example.com/{id}.{ext}"), ext);
    f.height = Some(height);
    f.width = Some(height * 16 / 9);
    f.vcodec = vcodec.to_string();
    f.acodec = "mp4a.40.2".to_string();
    f.tbr = Some(tbr);
    f
}

/// An audio-only format.
fn audio(id: &str, ext: &str, abr: f64) -> Format {
    let mut f = Format::new(id, format!("https://cdn.example.com/{id}.{ext}"), ext);
    f.vcodec = NO_CODEC.to_string();
    f.acodec = if ext == "m4a" { "mp4a.40.2" } else { "opus" }.to_string();
    f.abr = Some(abr);
    f.tbr = Some(abr);
    f
}

/// One line describing a format.
fn describe(f: &Format) -> String {
    let size = f
        .height
        .map_or_else(|| "audio".to_string(), |h| format!("{h}p"));
    format!("{:<8} {:<5} {:>5}  {}", f.format_id, f.ext, size, f.vcodec)
}

fn main() {
    // Deliberately out of order: extractors do not have to sort, `scrape::finish` does it.
    let mut formats = vec![
        video("hd", "mp4", 1080, "avc1.640028", 4200.0),
        audio("opus", "webm", 130.0),
        video("sd", "mp4", 360, "avc1.4d401e", 700.0),
        video("hd-vp9", "webm", 1080, "vp09.00.40.08", 3600.0),
        audio("m4a", "m4a", 128.0),
        video("hq", "mp4", 720, "avc1.64001f", 2100.0),
    ];

    sort_formats(&mut formats);
    let info = Info {
        title: "A hand-built video".into(),
        formats,
        ..Info::default()
    };

    println!("worst to best:");
    for f in &info.formats {
        println!("  {}", describe(f));
    }

    // 1. The best overall is the last one.
    let best = info.formats.last().expect("the list has formats");

    // 2. The best audio-only format: the last one without a video track.
    let best_audio = info.formats.iter().rev().find(|f| !f.has_video());

    // 3. The best format with a video track no taller than 480p.
    let small = info
        .formats
        .iter()
        .rev()
        .find(|f| f.has_video() && f.height.is_some_and(|h| h <= 480));

    println!("\nbest overall:   {}", describe(best));
    println!(
        "best audio:     {}",
        best_audio.map_or("none".into(), describe)
    );
    println!("best <= 480p:   {}", small.map_or("none".into(), describe));

    // What this example promises, checked so `cargo run` fails loudly if it ever drifts.
    assert_eq!(best.height, Some(1080));
    assert!(best_audio.is_some_and(|f| !f.has_video()));
    assert_eq!(small.map(|f| f.format_id.as_str()), Some("sd"));
}
