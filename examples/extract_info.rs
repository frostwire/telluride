//! Extract one video or audio page and print its title and formats.
//!
//! **This example uses the live network.** It asks the real site, so it needs an internet
//! connection and the answer changes as the site does. (For an offline walk-through of the same
//! pipeline see `custom_fetcher`.)
//!
//! What it shows:
//!
//! 1. building the real network fetcher, [`telluride::http::UreqFetcher`];
//! 2. wrapping it in an [`telluride::extractor::Context`];
//! 3. calling [`telluride::app::extract_video`], the same function the CLI's `-m` mode and the
//!    Android library use (so the dead-link check has already run on what you get);
//! 4. reading the typed [`telluride::model::Info`]: formats come **worst to best**, so the last
//!    one is what the downloader would choose.
//!
//! # Running
//!
//! ```text
//! cargo run --example extract_info -- https://video.example.com/watch?v=ID
//! ```
//!
//! With no argument it uses a small public video. The exit status is 1 and the reason is
//! printed to stderr when extraction fails.

use std::process::ExitCode;
use telluride::app::extract_video;
use telluride::extractor::Context;
use telluride::http::UreqFetcher;
use telluride::model::MAX_PLAYLIST_ENTRIES;

/// A short public video, used when no URL is given.
const DEFAULT_URL: &str = "https://video.example.com/watch?v=ID";

fn main() -> ExitCode {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_URL.to_string());

    // `false`: verify TLS certificates (the CLI's `--no-check-certificate` passes `true`).
    let fetcher = UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };

    let info = match extract_video(&ctx, &url) {
        Ok(info) => info,
        Err(error) => {
            // `Display` is exactly the text FrostWire sees after `ERROR: `.
            eprintln!("ERROR: {error}");
            return ExitCode::FAILURE;
        }
    };

    println!("title:     {}", info.title);
    println!("extractor: {} ({})", info.extractor, info.extractor_key);
    println!("page:      {}", info.webpage_url);
    if let Some(seconds) = info.duration {
        println!("duration:  {}:{:02}", seconds / 60, seconds % 60);
    }
    println!("formats (worst to best):");
    for format in &info.formats {
        println!(
            "  {:<14} {:<5} {:>5}  {}",
            format.format_id,
            format.ext,
            format
                .height
                .map_or_else(|| "-".to_string(), |h| format!("{h}p")),
            format.protocol.as_deref().unwrap_or("-"),
        );
    }
    match info.formats.last() {
        Some(best) => println!("the downloader would pick: {}", best.format_id),
        None => println!("no formats"),
    }
    ExitCode::SUCCESS
}
