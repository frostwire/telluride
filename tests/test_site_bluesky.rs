//! Bluesky extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::bluesky::{handle_and_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::{percent_encode, Url};

const POST: &str = "https://bsky.app/profile/bsky.app/post/3l3vgf77uco2g";
const DID_DOC: &str = "https://plc.directory/did:plc:z72i7hdynmk6r22z27h6tvur";

fn thread_url(handle: &str, id: &str) -> String {
    format!(
        "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri={}&depth=0&parentHeight=0",
        percent_encode(&format!("at://{handle}/app.bsky.feed.post/{id}"))
    )
}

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
fn test_bluesky_suitable_matrix() {
    for ok in [
        POST,
        "https://www.bsky.app/profile/blu3blue.bsky.social/post/3l4omssdl632g",
        "https://main.bsky.dev/profile/did:plc:abc/post/3l4qhp7bcs52c",
        "at://bsky.app/app.bsky.feed.post/3l3vgf77uco2g",
        "at://did:plc:abc123/app.bsky.feed.post/3l3vgf77uco2g",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://bsky.app/profile/bsky.app",
        "https://bsky.app/profile/bsky.app/feed/whats-hot",
        "https://bsky.app/",
        "https://notbsky.app/profile/a/post/b",
        "at://bsky.app/app.bsky.actor.profile/self",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        handle_and_id(&Url::parse(POST).unwrap()),
        Some(("bsky.app".into(), "3l3vgf77uco2g".into()))
    );
}

#[test]
fn test_bluesky_video_post_from_fixture() {
    let f = MockFetcher::new()
        .page(
            &thread_url("bsky.app", "3l3vgf77uco2g"),
            &fixture("sites/bluesky/3l3vgf77uco2g.thread.json"),
        )
        .page(DID_DOC, &fixture("sites/bluesky/did.json"));
    let i = video(&f, POST).unwrap();
    assert_eq!(i.id, "3l3vgf77uco2g");
    assert!(i
        .title
        .starts_with("Bluesky now has video! Update your app to version 1.91 or refresh on"));
    assert_eq!(i.title.chars().count(), 72);
    assert!(i.title.ends_with("refresh on ..."), "{}", i.title);
    assert_eq!(i.uploader.as_deref(), Some("Bluesky"));
    assert_eq!(i.upload_date.as_deref(), Some("20240911"));
    assert_eq!(i.webpage_url, POST);
    assert!(i.thumbnail.as_deref().unwrap().ends_with("/thumbnail.jpg"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["hls", "blob"]);
    let blob = &i.formats[1];
    assert_eq!(
        (blob.ext.as_str(), blob.width, blob.height, blob.filesize),
        ("mp4", Some(1920), Some(1080), Some(6_688_967))
    );
    assert!(blob.url.starts_with("https://puffball.us-east.host.bsky.network/xrpc/com.atproto.sync.getBlob?did=did%3Aplc%3Az72i7hdynmk6r22z27h6tvur&cid=bafkreih7qpo7"), "{}", blob.url);
    assert_eq!(i.formats[0].protocol.as_deref(), Some("m3u8_native"));
}

#[test]
fn test_bluesky_unknown_pds_falls_back_to_bsky_social() {
    let f = MockFetcher::new().page(
        &thread_url("bsky.app", "3l3vgf77uco2g"),
        &fixture("sites/bluesky/3l3vgf77uco2g.thread.json"),
    );
    let i = video(&f, POST).unwrap();
    assert!(i.formats[1]
        .url
        .starts_with("https://bsky.social/xrpc/com.atproto.sync.getBlob"));
    let f = MockFetcher::new()
        .page(
            &thread_url("bsky.app", "3l3vgf77uco2g"),
            &fixture("sites/bluesky/3l3vgf77uco2g.thread.json"),
        )
        .page(
            DID_DOC,
            r#"{"service":[{"type":"Other","serviceEndpoint":"https://x.example"}]}"#,
        );
    let i = video(&f, POST).unwrap();
    assert!(i.formats[1].url.starts_with("https://bsky.social/"));
}

#[test]
fn test_bluesky_did_web_documents_come_from_the_well_known_path() {
    let body = r#"{"thread":{"post":{"uri":"at://did:web:h.example/app.bsky.feed.post/3abc","author":{"did":"did:web:h.example","handle":"h.example"},
        "embed":{"cid":"bafyx","playlist":"https://video.bsky.app/p.m3u8","aspectRatio":{"width":10,"height":20}},
        "record":{"text":"line one\nline two","embed":{"video":{"ref":{"$link":"bafyx"},"mimeType":"video/webm","size":5}}}}}}"#;
    let f = MockFetcher::new()
        .page(&thread_url("h.example", "3abc"), body)
        .page(
            "https://h.example/.well-known/did.json",
            r#"{"service":[{"type":"AtprotoPersonalDataServer","serviceEndpoint":"https://pds.example"}]}"#,
        );
    let i = video(&f, "https://bsky.app/profile/h.example/post/3abc").unwrap();
    assert_eq!(i.title, "line one line two");
    assert!(i.formats[1].url.starts_with(
        "https://pds.example/xrpc/com.atproto.sync.getBlob?did=did%3Aweb%3Ah.example"
    ));
    assert_eq!(i.formats[1].ext, "webm");
}

#[test]
fn test_bluesky_long_text_is_truncated_in_the_title() {
    let text = "word ".repeat(40);
    let body = format!(
        r#"{{"thread":{{"post":{{"uri":"at://h/app.bsky.feed.post/x","embed":{{"playlist":"https://v.example/p.m3u8"}},"record":{{"text":"{text}"}}}}}}}}"#
    );
    let f = MockFetcher::new().page(&thread_url("h", "x"), &body);
    let i = video(&f, "https://bsky.app/profile/h/post/x").unwrap();
    assert!(i.title.ends_with("..."));
    assert_eq!(i.title.chars().count(), 72, "{}", i.title);
    assert_eq!(i.formats.len(), 1, "no author did, so no blob format");
}

#[test]
fn test_bluesky_quoted_and_media_embeds() {
    let nested = r#"{"thread":{"post":{"embed":{"record":{"record":{"uri":"at://h/app.bsky.feed.post/q","author":{"did":"did:plc:q"},
        "embeds":[{"playlist":"https://v.example/q.m3u8","thumbnail":"https://v.example/q.jpg"}],"value":{"text":"quoted"}}}}}}}"#;
    let f = MockFetcher::new().page(&thread_url("h", "x"), nested);
    let i = video(&f, "https://bsky.app/profile/h/post/x").unwrap();
    assert_eq!((i.id.as_str(), i.title.as_str()), ("q", "quoted"));
    let media = r#"{"thread":{"post":{"embed":{"media":{"playlist":"https://v.example/m.m3u8"}},"record":{"embed":{"media":{}}}}}}"#;
    let f = MockFetcher::new().page(&thread_url("h", "x"), media);
    let i = video(&f, "https://bsky.app/profile/h/post/x").unwrap();
    assert_eq!(i.formats[0].url, "https://v.example/m.m3u8");
}

#[test]
fn test_bluesky_link_card_is_delegated_and_text_posts_fail() {
    let card =
        r#"{"thread":{"post":{"embed":{"external":{"uri":"https://example.com/clip.mp4"}}}}}"#;
    let f = MockFetcher::new().page(&thread_url("h", "x"), card);
    let i = video(&f, "https://bsky.app/profile/h/post/x").unwrap();
    assert_eq!(i.formats[0].url, "https://example.com/clip.mp4");
    let f = MockFetcher::new().page(
        &thread_url("h", "x"),
        r#"{"thread":{"post":{"record":{"text":"just text"}}}}"#,
    );
    assert!(video(&f, "https://bsky.app/profile/h/post/x")
        .unwrap_err()
        .to_string()
        .contains("No video could be found"));
    let f = MockFetcher::new().page(&thread_url("h", "x"), r#"{"thread":{}}"#);
    assert!(video(&f, "https://bsky.app/profile/h/post/x")
        .unwrap_err()
        .to_string()
        .contains("find the post"));
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://bsky.app/profile/h/post/x"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(&thread_url("h", "x"), "nope");
    assert!(matches!(
        video(&f, "https://bsky.app/profile/h/post/x"),
        Err(Error::Parse(_))
    ));
}

#[test]
fn test_bluesky_rejects_foreign_url() {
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
fn test_bluesky_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, POST).unwrap();
    assert_eq!(i.id, "3l3vgf77uco2g");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height, f.filesize))
            .collect::<Vec<_>>()
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.format_id == "blob" && f.filesize == Some(6_688_967)));
}

#[test]
fn test_bluesky_playlist_is_expanded_into_renditions() {
    let body = r#"{"thread":{"post":{"uri":"at://h/app.bsky.feed.post/x","embed":{"playlist":"https://v.example/p.m3u8"}}}}"#;
    let f = MockFetcher::new().page(&thread_url("h", "x"), body).page(
        "https://v.example/p.m3u8",
        &fixture("formats/mux_bbb_master.m3u8"),
    );
    let i = video(&f, "https://bsky.app/profile/h/post/x").unwrap();
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("hls"))
            .count()
            > 1
    );
}

#[test]
fn test_bluesky_at_uri_with_a_did_gives_the_did_and_the_post_id() {
    let url = Url::parse("at://did:plc:abc123/app.bsky.feed.post/3l3vgf77uco2g").unwrap();
    assert_eq!(
        handle_and_id(&url),
        Some(("did:plc:abc123".to_string(), "3l3vgf77uco2g".to_string()))
    );
}
