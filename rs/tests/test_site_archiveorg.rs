//! Internet Archive extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::archiveorg::{playlist_data, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info, Playlist};
use telluride::url::Url;

const EMBED: &str = "https://archive.org/embed/Cops1922";
const META: &str = "https://archive.org/metadata/Cops1922";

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

fn cops() -> MockFetcher {
    MockFetcher::new()
        .page(EMBED, &fixture("sites/archiveorg/Cops1922.embed.html"))
        .page(META, &fixture("sites/archiveorg/Cops1922.metadata.json"))
}

#[test]
fn test_archiveorg_suitable_matrix() {
    for ok in [
        "https://archive.org/details/Cops1922",
        "https://www.archive.org/details/Cops1922?start=3",
        "https://archive.org/embed/Cops1922",
        "https://archive.org/details/some_item/track+01.mp3",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://archive.org/",
        "https://archive.org/search?query=x",
        "https://archive.org/details/",
        "https://web.archive.org/web/2020/https://example.com/",
        "https://notarchive.org/details/x",
        "https://example.com/archive.org/details/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_archiveorg_single_video_item_from_fixtures() {
    let f = cops();
    let i = video(&f, "https://archive.org/details/Cops1922").unwrap();
    assert_eq!(i.id, "Cops1922");
    assert_eq!(i.title, "Buster Keaton's \"Cops\" (1922)");
    assert_eq!(i.webpage_url, "https://archive.org/details/Cops1922");
    assert_eq!(i.duration, Some(1091));
    assert_eq!(i.upload_date.as_deref(), Some("20131222"));
    assert_eq!(i.uploader.as_deref(), Some("yorkmba99@hotmail.com"));
    assert!(i.description.is_some());
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://archive.org/download/Cops1922/Cops1922.thumbs/Cops-v2_000114.jpg")
    );
    #[allow(clippy::type_complexity)]
    let got: Vec<(&str, &str, Option<u32>, Option<u64>, Option<&str>)> = i
        .formats
        .iter()
        .map(|f| {
            (
                f.format_id.as_str(),
                f.ext.as_str(),
                f.height,
                f.filesize,
                f.format_note.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("0", "ogv", Some(300), Some(70_327_598), Some("derivative")),
            ("1", "mp4", Some(480), Some(164_088_517), Some("original")),
        ]
    );
    assert_eq!(
        i.formats[1].url,
        "https://archive.org/download/Cops1922/Cops-v2.mp4"
    );
    assert_eq!(i.ext, "mp4");
}

fn album_fixtures() -> MockFetcher {
    let playlist =
        r#"[{"title":"One","orig":"t1.mp3","tracks":[]},{"title":"Two","orig":"dir/t2.flac"}]"#;
    let embed = format!("<play-av playlist='{playlist}'></play-av>");
    let meta = r#"{"metadata":{"identifier":"album","title":"An Album","description":["<p>A</p>","<p>B</p>"],"uploader":"u","publicdate":"2001-02-03 04:05:06"},
      "files":[{"name":"t1.mp3","title":"First","length":"01:30","source":"original","size":"100"},
               {"name":"dir/t2.flac","source":"original","size":"200","length":"61.5"},
               {"name":"t2_private.mp3","original":"dir/t2.flac","source":"derivative","private":"true"},
               {"name":"t1.sqlite","original":"t1.mp3"},
               {"name":"cover.jpg","original":"t1.mp3","format":"Thumbnail"}]}"#;
    MockFetcher::new()
        .page("https://archive.org/embed/album", &embed)
        .page("https://archive.org/metadata/album", meta)
}

#[test]
fn test_archiveorg_multi_track_item_is_a_playlist() {
    let f = album_fixtures();
    let Extracted::Playlist(Playlist {
        title,
        entries,
        extractor,
        ..
    }) = run(&f, "https://archive.org/details/album").unwrap()
    else {
        panic!("expected a playlist")
    };
    assert_eq!(
        (title.as_str(), extractor.as_str()),
        ("An Album", "ArchiveOrg")
    );
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "album/t1.mp3");
    assert_eq!(entries[0].title, "First");
    assert_eq!(entries[0].duration, Some(90));
    assert_eq!(entries[0].url, "https://archive.org/details/album/t1.mp3");
    assert_eq!(
        entries[0].thumbnail.as_deref(),
        Some("https://archive.org/download/album/cover.jpg")
    );
    assert_eq!(
        entries[1].url,
        "https://archive.org/details/album/dir/t2.flac"
    );
    assert_eq!(entries[1].title, "dir/t2.flac");
}

#[test]
fn test_archiveorg_entry_url_selects_one_track_and_marks_audio_only() {
    let f = album_fixtures();
    let i = video(&f, "https://archive.org/details/album/dir/t2.flac").unwrap();
    assert_eq!(i.id, "album/dir/t2.flac");
    assert_eq!(i.duration, Some(61));
    assert_eq!(i.formats.len(), 1, "the private derivative is skipped");
    let fmt = &i.formats[0];
    assert_eq!((fmt.ext.as_str(), fmt.vcodec.as_str()), ("flac", "none"));
    assert_eq!(fmt.url, "https://archive.org/download/album/dir/t2.flac");
    assert_eq!(i.uploader.as_deref(), Some("u"));
    assert_eq!(i.upload_date.as_deref(), Some("20010203"));
}

#[test]
fn test_archiveorg_playlist_is_capped_by_max_entries() {
    let f = album_fixtures();
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    let Extracted::Playlist(p) = extract(&ctx, "https://archive.org/details/album").unwrap() else {
        panic!()
    };
    assert_eq!(p.entries.len(), 1);
}

#[test]
fn test_archiveorg_playlist_data_parsing() {
    assert_eq!(
        playlist_data("<play-av playlist='[{\"orig\":\"a.mp4\"}]'>")
            .unwrap()
            .len(),
        1
    );
    assert!(playlist_data("<play-av>").is_none());
    assert!(playlist_data("<play-av playlist='{bad'>").is_none());
    assert!(playlist_data("<html></html>").is_none());
}

#[test]
fn test_archiveorg_failure_paths() {
    // Unknown identifier: the embed page is an error page without a player.
    let f = MockFetcher::new().page(
        "https://archive.org/embed/nope",
        "<title>Internet Archive: Error</title>",
    );
    let e = video(&f, "https://archive.org/details/nope").unwrap_err();
    assert!(
        e.to_string().contains("Unable to extract playlist data"),
        "{e}"
    );
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://archive.org/details/nope"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new()
        .page(EMBED, &fixture("sites/archiveorg/Cops1922.embed.html"))
        .page(META, "not json");
    assert!(matches!(
        video(&f, "https://archive.org/details/Cops1922"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new()
        .page(EMBED, "<play-av playlist='[]'>")
        .page(META, "{}");
    assert!(video(&f, "https://archive.org/details/Cops1922")
        .unwrap_err()
        .to_string()
        .contains("No playable media"));
    let f = MockFetcher::new()
        .page(EMBED, "<play-av playlist='[{\"orig\":\"x.txt\"}]'>")
        .page(
            META,
            r#"{"metadata":{"identifier":"Cops1922"},"files":[{"name":"x.txt"}]}"#,
        );
    assert!(video(&f, "https://archive.org/details/Cops1922")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
}

#[test]
fn test_archiveorg_rejects_foreign_url() {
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
fn test_archiveorg_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://archive.org/details/Cops1922").unwrap();
    assert_eq!(i.id, "Cops1922");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, &f.ext, f.height, f.filesize))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.ext == "mp4"));
}
