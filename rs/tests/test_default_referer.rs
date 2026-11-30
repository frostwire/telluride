//! A format that names no Referer gets the page's URL, as a browser would send it.

use std::collections::BTreeMap;
use telluride::app::default_referer;
use telluride::model::{Format, Info};

const PAGE: &str = "https://site.example.com/watch/1";

fn info(key: &str, formats: Vec<Format>) -> Info {
    Info {
        id: "1".into(),
        title: "t".into(),
        extractor: key.into(),
        extractor_key: key.into(),
        webpage_url: PAGE.into(),
        formats,
        ..Info::default()
    }
}

fn format(id: &str, headers: &[(&str, &str)]) -> Format {
    let mut f = Format::new(
        id.to_string(),
        format!("https://cdn.example.com/{id}.m3u8"),
        "mp4",
    );
    f.http_headers = headers
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect::<BTreeMap<_, _>>();
    f
}

#[test]
fn test_a_format_without_a_referer_gets_the_page() {
    let mut i = info("RedTube", vec![format("a", &[])]);
    default_referer(&mut i);
    assert_eq!(
        i.formats[0].http_headers.get("Referer").map(String::as_str),
        Some(PAGE)
    );
}

#[test]
fn test_an_existing_referer_is_kept_whatever_its_case() {
    let mut i = info(
        "XHamster",
        vec![
            format("a", &[("referer", "https://other.example.com/")]),
            format("b", &[]),
        ],
    );
    default_referer(&mut i);
    assert_eq!(i.formats[0].http_headers.len(), 1);
    assert_eq!(
        i.formats[0].http_headers.get("referer").map(String::as_str),
        Some("https://other.example.com/")
    );
    assert_eq!(
        i.formats[1].http_headers.get("Referer").map(String::as_str),
        Some(PAGE)
    );
}

#[test]
fn test_the_pages_own_referer_header_is_respected() {
    let mut i = info("Site", vec![format("a", &[])]);
    i.http_headers
        .insert("Referer".into(), "https://page.example.com/".into());
    default_referer(&mut i);
    assert!(!i.formats[0].http_headers.contains_key("Referer"));
}

#[test]
fn test_youtube_and_pages_without_a_url_are_left_alone() {
    let mut yt = info("Youtube", vec![format("a", &[])]);
    default_referer(&mut yt);
    assert!(yt.formats[0].http_headers.is_empty());

    let mut none = info("Site", vec![format("a", &[])]);
    none.webpage_url = String::new();
    default_referer(&mut none);
    assert!(none.formats[0].http_headers.is_empty());
}
