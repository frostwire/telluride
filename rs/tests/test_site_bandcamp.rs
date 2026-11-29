//! Bandcamp extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::bandcamp::{
    bandcamp_date, classify, data_attr, stat_url, Kind, EXTRACTOR,
};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const TRACK: &str = "https://youtube-dl.bandcamp.com/track/youtube-dl-test-song";

fn run(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_bandcamp_suitable_matrix() {
    for ok in [
        TRACK,
        "http://blazo.bandcamp.com/album/jazz-format-mixtape-vol-1",
        "https://bandcamp.com/album/x",
        "https://artist.bandcamp.com/track/a-b?from=embed",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://bandcamp.com/",
        "https://artist.bandcamp.com/",
        "https://artist.bandcamp.com/music",
        "https://bandcamp.com/?show=100",
        "https://artist.notbandcamp.com/track/x",
        "https://example.com/track/x.bandcamp.com/track/y",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse(TRACK).unwrap()),
        Some(Kind::Track(
            "youtube-dl".into(),
            "youtube-dl-test-song".into()
        ))
    );
}

#[test]
fn test_bandcamp_track_from_fixture() {
    let f = MockFetcher::new().page(TRACK, &fixture("sites/bandcamp/track.html"));
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.id, "1812978515");
    assert_eq!(
        i.title,
        "youtube-dl  \"'/\\ä↭ - youtube-dl  \"'/\\ä↭ - youtube-dl test song \"'/\\ä↭"
    );
    assert_eq!(i.uploader.as_deref(), Some("youtube-dl  \"'/\\ä↭"));
    assert_eq!(i.upload_date.as_deref(), Some("20121129"));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://f4.bcbits.com/img/a3216802731_5.jpg")
    );
    assert_eq!(i.duration, Some(9));
    assert_eq!(i.formats.len(), 1);
    let f = &i.formats[0];
    assert_eq!(
        (
            f.format_id.as_str(),
            f.ext.as_str(),
            f.vcodec.as_str(),
            f.acodec.as_str(),
            f.abr
        ),
        ("mp3-128", "mp3", "none", "mp3", Some(128.0))
    );
    assert!(f.url.starts_with("https://t4.bcbits.com/stream/"));
    assert_eq!(i.ext, "mp3");
}

#[test]
fn test_bandcamp_data_attr_handles_both_quote_styles_and_garbage() {
    let v = data_attr(r#"<div data-tralbum='{"id": 3}'>"#, "tralbum").unwrap();
    assert_eq!(v["id"], 3);
    let v = data_attr(
        r#"<div data-tralbum="{&quot;t&quot;:&quot;a&amp;b&quot;}">"#,
        "tralbum",
    )
    .unwrap();
    assert_eq!(v["t"], "a&b");
    assert!(data_attr("<div data-tralbum='{nope}'>", "tralbum").is_none());
    assert!(data_attr("<div>", "tralbum").is_none());
}

#[test]
fn test_bandcamp_date_and_stat_url_helpers() {
    assert_eq!(
        bandcamp_date("29 Nov 2012 21:22:07 GMT").as_deref(),
        Some("20121129")
    );
    assert_eq!(bandcamp_date("5 Feb 2020").as_deref(), Some("20200205"));
    assert_eq!(bandcamp_date("32 Foo 2020"), None);
    assert_eq!(bandcamp_date("nothing"), None);
    let u = stat_url("https://popplers5.bandcamp.com/download/track?enc=flac&id=1");
    assert!(
        u.starts_with("https://popplers5.bandcamp.com/statdownload/track?enc=flac&id=1&.rand="),
        "{u}"
    );
    assert!(stat_url("https://x/download/a").contains("/statdownload/a?.rand="));
}

fn free_page() -> String {
    r#"<og><meta property="og:image" content="https://i/c.jpg"><div data-tralbum='{"id": 77, "freeDownloadPage": "https://b.example/download?id=77", "trackinfo":[{"track_id":5,"title":"Song","duration":12.5,"file":{"mp3-128":"https://t.example/s.mp3"}}], "current":{"artist":"Art","publish_date":"05 Jan 2020 00:00:00 GMT"}}'>"#
        .to_string()
}

const BLOB: &str = r#"<div data-blob='{"digital_items":[{"downloads":{"flac":{"url":"https://p.example/download/track?enc=flac","encoding_name":"flac","description":"FLAC"},"bad":{"url":"https://p.example/download/track?enc=bad"},"nourl":{}}}],"download_formats":[{"name":"flac","file_extension":".flac"}]}'>"#;

#[test]
fn test_bandcamp_free_download_adds_lossless_format() {
    let flac = "https://p.example/download/track?enc=flac";
    let stat = "window.cb({\"retry_url\":\"//p.example/real/flac.zip\"});";
    let f = MockFetcher::new()
        .page("https://x.bandcamp.com/track/s", &free_page())
        .page("https://b.example/download?id=77", BLOB)
        .page(&stat_url(flac), stat);
    let i = video(&f, "https://x.bandcamp.com/track/s").unwrap();
    assert_eq!(i.id, "77");
    assert_eq!(i.title, "Art - Song");
    assert_eq!(i.upload_date.as_deref(), Some("20200105"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(
        ids,
        ["mp3-128", "flac"],
        "the bad and url-less downloads are skipped"
    );
    let fl = &i.formats[1];
    assert_eq!(
        (
            fl.ext.as_str(),
            fl.acodec.as_str(),
            fl.format_note.as_deref()
        ),
        ("flac", "flac", Some("FLAC"))
    );
    assert_eq!(fl.url, "https://p.example/real/flac.zip");
    assert!(
        f.requested().iter().any(|u| u.contains("enc=bad")),
        "every download is probed"
    );
}

#[test]
fn test_bandcamp_album_is_a_playlist_of_timed_tracks() {
    let page = r#"<div data-tralbum='{"current":{"title":"The Album"},"trackinfo":[{"track_id":1,"title":"A","duration":10.2,"title_link":"/track/a"},{"id":2,"title":"B","duration":0,"title_link":"/track/b"},{"track_id":3,"title":"C","duration":3,"title_link":"/track/c"}]}'>"#;
    let f = MockFetcher::new().page("https://x.bandcamp.com/album/al", page);
    let Extracted::Playlist(p) = run(&f, "https://x.bandcamp.com/album/al").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "The Album");
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["1", "3"]);
    assert_eq!(p.entries[0].url, "https://x.bandcamp.com/track/a");
    assert_eq!(p.entries[0].duration, Some(10));
}

#[test]
fn test_bandcamp_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, TRACK),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(TRACK, "<html>client challenge</html>");
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("tralbum"));
    let f = MockFetcher::new().page(TRACK, r#"<div data-tralbum='{"trackinfo":[]}'>"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("track title"));
    let f = MockFetcher::new().page(
        TRACK,
        r#"<div data-tralbum='{"trackinfo":[{"title":"T"}]}'>"#,
    );
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("track id"));
    let f = MockFetcher::new().page(TRACK, r#"<div data-tralbum='{"trackinfo":[{"id":1,"title":"T","file":{"mp3-128":"nope","bad":"https://x/y.mp3"}}]}'>"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(
        "https://x.bandcamp.com/album/al",
        r#"<div data-tralbum='{"trackinfo":[]}'>"#,
    );
    assert!(run(&f, "https://x.bandcamp.com/album/al")
        .unwrap_err()
        .to_string()
        .contains("any tracks"));
    let f = MockFetcher::new().page("https://x.bandcamp.com/album/al", "<html>");
    assert!(run(&f, "https://x.bandcamp.com/album/al").is_err());
}

#[test]
fn test_bandcamp_rejects_foreign_url() {
    let f = MockFetcher::new();
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    assert!(EXTRACTOR
        .extract(&ctx, &Url::parse("https://example.com/").unwrap())
        .is_err());
}

#[test]
#[ignore = "live network"]
fn test_bandcamp_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.id, "1812978515");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.abr))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id == "mp3-128"));
}
