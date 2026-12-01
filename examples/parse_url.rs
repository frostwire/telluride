//! Take URLs apart, resolve links and see which extractor claims a URL, offline.
//!
//! Telluride has its own small URL type, [`telluride::url::Url`] (no `url` crate: it would add
//! an IDNA/ICU stack to every binary). Extractors receive one in
//! [`Extractor::suitable`](telluride::extractor::Extractor::suitable) and decide, offline and
//! cheaply, whether the URL is theirs. This example shows both halves:
//!
//! 1. the pieces of a parsed URL and the helpers extractors use to match it
//!    (`host_is`, `bare_host`, `query_param`, `last_segment`);
//! 2. resolving a relative link against a page, as is done for every link in a page or manifest;
//! 3. asking the **registry** which extractors are suitable for a URL, in the order they are
//!    tried. The first one wins; `Generic` accepts everything and always comes last. Apart from
//!    `Generic`, at most one extractor should ever claim a URL (`tests/test_registry.rs` checks
//!    it).
//!
//! No network access is made.
//!
//! # Running
//!
//! ```text
//! cargo run --example parse_url
//! cargo run --example parse_url -- "https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=30"
//! ```

use telluride::extractor::{find, REGISTRY};
use telluride::url::{percent_decode, percent_encode, Url};

/// URLs used when none are given.
const SAMPLES: &[&str] = &[
    "https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=30",
    "https://vimeo.com/76979871",
    "https://soundcloud.com/forss/flickermood",
    "https://example.com/video.mp4",
    "https://some-unknown-site.example/page",
];

/// Prints the parts of one URL and which extractors claim it.
fn show(raw: &str) {
    println!("{raw}");
    let url = match Url::parse(raw) {
        Ok(url) => url,
        Err(error) => {
            println!("  not a URL: {error}\n");
            return;
        }
    };
    println!(
        "  scheme={} host={} bare_host={}",
        url.scheme,
        url.host,
        url.bare_host()
    );
    println!("  path={} query={:?}", url.path, url.query);
    println!("  last segment = {:?}", url.last_segment());
    for (key, value) in url.query_pairs() {
        println!("  param {key} = {value}");
    }

    // The registry: every extractor whose cheap offline test accepts the URL.
    let claimed: Vec<&str> = REGISTRY
        .iter()
        .filter(|extractor| extractor.suitable(&url))
        .map(|extractor| extractor.key())
        .collect();
    println!("  suitable extractors, in order: {claimed:?}");
    println!(
        "  chosen: {}\n",
        find(&url).map_or("none", |extractor| extractor.key())
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        SAMPLES.iter().for_each(|raw| show(raw));
    } else {
        args.iter().for_each(|raw| show(raw));
    }

    // Resolving a link found in a page, RFC 3986 style.
    let page = Url::parse("https://cdn.example.com/a/b/index.html?x=1").expect("a valid URL");
    println!("resolving links against {page}:");
    for reference in [
        "c.mp4",
        "../d.mp4",
        "/root.mp4",
        "//other.org/e.mp4",
        "?y=2",
    ] {
        match page.join(reference) {
            Ok(resolved) => println!("  {reference:<20} -> {resolved}"),
            Err(error) => println!("  {reference:<20} -> {error}"),
        }
    }

    // Percent-encoding round trip.
    let encoded = percent_encode("a title & more/ü");
    println!(
        "\nencoded: {encoded}\ndecoded: {}",
        percent_decode(&encoded)
    );

    // Checked so a regression makes `cargo run --example parse_url` fail.
    assert_eq!(
        page.join("../d.mp4").map(|u| u.to_string()).as_deref(),
        Ok("https://cdn.example.com/a/d.mp4")
    );
    assert_eq!(percent_decode(&encoded), "a title & more/ü");
}
