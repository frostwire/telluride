//! Twitch clips extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::twitch_clips::{clip_slug, with_access, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const GQL: &str = "https://gql.twitch.tv/gql";
const CLIP: &str = "https://clips.twitch.tv/FaintLightGullWholeWheat";

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_twitch_clips_suitable_matrix() {
    for ok in [
        CLIP,
        "https://clips.twitch.tv/embed?clip=FaintLightGullWholeWheat&parent=x",
        "https://clips.twitch.tv/ea/FaintLightGullWholeWheat",
        "https://www.twitch.tv/ea/clip/FaintLightGullWholeWheat?filter=clips",
        "https://m.twitch.tv/clip/FaintLightGullWholeWheat",
        "https://go.twitch.tv/ea/clip/Abc",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.twitch.tv/videos/123456",
        "https://www.twitch.tv/ea",
        "https://www.twitch.tv/ea/clips",
        "https://clips.twitch.tv/",
        "https://twitch.tv.evil.example/clip/x",
        "https://example.com/clips.twitch.tv/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        clip_slug(&Url::parse("https://clips.twitch.tv/embed?clip=Abc&x=1").unwrap()).as_deref(),
        Some("Abc")
    );
}

#[test]
fn test_twitch_clip_from_gql_fixture() {
    let f = MockFetcher::new().post_json(
        GQL,
        &fixture("sites/twitch_clips/FaintLightGullWholeWheat.gql.json"),
    );
    let i = video(&f, CLIP).unwrap();
    assert_eq!(i.id, "396245304");
    assert_eq!(i.title, "EA Play 2016 Live from the Novo Theatre");
    assert_eq!(i.duration, Some(32));
    assert_eq!(i.view_count, Some(30536));
    assert_eq!(i.upload_date.as_deref(), Some("20160612"));
    assert_eq!(i.uploader.as_deref(), Some("stereotype_"));
    assert_eq!(i.formats.len(), 1);
    let f = &i.formats[0];
    assert_eq!(
        (f.format_id.as_str(), f.height, f.width, f.ext.as_str()),
        ("1080", Some(1080), Some(1920), "mp4")
    );
    assert!(f.url.starts_with("https://d1ndex63qxojbr.cloudfront.net/nauth/fecef0d5-0773-41f2-a44d-5522061e0a1f/landscape/avc/1080/index.mp4?sig=01a5b4e9"), "{}", f.url);
    assert!(f.url.contains("&token=%7B%22authorization%22"), "{}", f.url);
    assert_eq!(f.fps, None, "frameRate 0 means unknown");
}

#[test]
fn test_twitch_clip_portrait_asset_ranks_below_landscape() {
    let body = r#"[{"data":{"clip":{"id":"1","title":"T","playbackAccessToken":{"signature":"s","value":"v"},
      "assets":[{"videoQualities":[{"quality":"720","sourceURL":"https://c.example/l.mp4","frameRate":30}]},
                {"videoQualities":[{"quality":"480","sourceURL":"https://c.example/p.mp4?x=1"},{"sourceURL":"nope"}]}]}}}]"#;
    let f = MockFetcher::new().post_json(GQL, body);
    let i = video(&f, CLIP).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["portrait-480", "720"]);
    assert_eq!(
        i.formats[0].url,
        "https://c.example/p.mp4?x=1&sig=s&token=v"
    );
    assert_eq!(i.formats[1].fps, Some(30.0));
}

#[test]
fn test_twitch_clip_access_helper_encodes_values() {
    assert_eq!(
        with_access("https://h/x.mp4", "a b", "{\"k\":1}"),
        "https://h/x.mp4?sig=a%20b&token=%7B%22k%22%3A1%7D"
    );
    assert_eq!(
        with_access("https://h/x.mp4?q=1", "s", "t"),
        "https://h/x.mp4?q=1&sig=s&token=t"
    );
}

#[test]
fn test_twitch_clip_failure_paths() {
    let f = MockFetcher::new().post_json(GQL, r#"[{"data":{"clip":null}}]"#);
    assert_eq!(
        video(&f, CLIP).unwrap_err().to_string(),
        "[TwitchClips] This clip is no longer available"
    );
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, CLIP),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().post_json(GQL, "<html>");
    assert!(matches!(video(&f, CLIP), Err(Error::Parse(_))));
    let f = MockFetcher::new().post_json(GQL, r#"[{"data":{"clip":{"id":"1","assets":[]}}}]"#);
    assert!(video(&f, CLIP)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().post_json(GQL, r#"{"not":"a list"}"#);
    assert!(video(&f, CLIP).is_err());
}

#[test]
fn test_twitch_clips_rejects_foreign_url() {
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
fn test_twitch_clip_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, CLIP).unwrap();
    assert_eq!(i.id, "396245304");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
