//! List the entries of a playlist or channel page.
//!
//! **This example uses the live network.**
//!
//! A playlist answer is *flat*: every [`telluride::model::Entry`] has an id, a title and the
//! `url` to hand back to Telluride to resolve that one video (see `extract_info`). At most
//! [`telluride::model::MAX_PLAYLIST_ENTRIES`] entries come back, which is what FrostWire's
//! `-p` mode shows.
//!
//! What it shows:
//!
//! 1. [`telluride::app::extract_playlist`], the function behind `telluride -p URL`;
//! 2. that a bare channel URL of a video website is pointed at its Videos tab for you
//!    ([`telluride::normalize::normalize_youtube_channel_url`]);
//! 3. the *wire form* of the answer: `--json` prints the same JSON `telluride -p` prints.
//!
//! # Running
//!
//! ```text
//! cargo run --example list_playlist -- https://www.youtube.com/@RickAstleyYT
//! cargo run --example list_playlist -- https://www.youtube.com/@RickAstleyYT --json
//! ```

use std::process::ExitCode;
use telluride::app::extract_playlist;
use telluride::extractor::Context;
use telluride::http::UreqFetcher;
use telluride::model::MAX_PLAYLIST_ENTRIES;

/// A channel with a long, stable upload history, used when no URL is given.
const DEFAULT_URL: &str = "https://www.youtube.com/@RickAstleyYT";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let as_json = args.iter().any(|a| a == "--json");
    let url = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map_or(DEFAULT_URL, String::as_str);

    let fetcher = UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &fetcher,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };

    let playlist = match extract_playlist(&ctx, url) {
        Ok(playlist) => playlist,
        Err(error) => {
            eprintln!("ERROR: {error}");
            return ExitCode::FAILURE;
        }
    };

    if as_json {
        // Pretty-printed like the CLI; `Playlist` serializes `kind` as `type`.
        match serde_json::to_string_pretty(&playlist) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("ERROR: {error}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    println!(
        "{} [{}]: {} entries",
        playlist.title,
        playlist.extractor,
        playlist.entries.len()
    );
    for (number, entry) in playlist.entries.iter().enumerate() {
        let length = entry
            .duration
            .map_or_else(String::new, |s| format!(" ({}:{:02})", s / 60, s % 60));
        println!(
            "{:>3}. {}{}\n     {}",
            number + 1,
            entry.title,
            length,
            entry.url
        );
    }
    ExitCode::SUCCESS
}
