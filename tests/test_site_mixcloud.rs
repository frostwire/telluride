//! Mixcloud extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::mixcloud::{decrypt, query, user_and_slug, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::scrape::{base64_decode, xor_cipher};
use telluride::url::{percent_encode, Url};

const PAGE: &str = "http://www.mixcloud.com/dholbach/cryptkeeper/";

fn api(user: &str, slug: &str) -> String {
    format!(
        "https://app.mixcloud.com/graphql?query={}",
        percent_encode(&query(user, slug))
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

fn encrypt(plain: &str) -> String {
    let x = xor_cipher(
        b"IFYOUWANTTHEARTISTSTOGETPAIDDONOTDOWNLOADFROMMIXCLOUD",
        plain.as_bytes(),
    );
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in x.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |a, (i, b)| a | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(alphabet[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
        out.extend(std::iter::repeat_n('=', 3 - chunk.len()));
    }
    out
}

#[test]
fn test_mixcloud_suitable_matrix() {
    for ok in [
        PAGE,
        "https://www.mixcloud.com/dublab/cooper-wright-fm-w-nordic-gold-14th-sept-2022/",
        "https://m.mixcloud.com/user/some-show",
        "https://beta.mixcloud.com/user/some-show/",
        "https://mixcloud.com/u%C3%A9r/s%C3%A9t",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.mixcloud.com/",
        "https://www.mixcloud.com/dholbach/",
        "https://www.mixcloud.com/dholbach/stream/",
        "https://www.mixcloud.com/dholbach/uploads/",
        "https://www.mixcloud.com/dholbach/favorites/",
        "https://www.mixcloud.com/dholbach/listens/",
        "https://www.mixcloud.com/dholbach/playlists/",
        "https://notmixcloud.com/a/b",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        user_and_slug(&Url::parse("https://mixcloud.com/u%C3%A9r/s%C3%A9t").unwrap()),
        Some(("uér".into(), "sét".into()))
    );
}

#[test]
fn test_mixcloud_cloudcast_from_fixture() {
    let f = MockFetcher::new().page(
        &api("dholbach", "cryptkeeper"),
        &fixture("sites/mixcloud/cryptkeeper.json"),
    );
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "dholbach_cryptkeeper");
    assert_eq!(i.title, "Cryptkeeper");
    assert_eq!(i.duration, Some(3723));
    assert_eq!(i.upload_date.as_deref(), Some("20111115"));
    assert_eq!(i.uploader.as_deref(), Some("dholbach"));
    assert_eq!(i.view_count, Some(534));
    let mut ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        ["dash", "hls", "http"],
        "manifests that cannot be fetched stay single formats"
    );
    let http = i.formats.iter().find(|f| f.format_id == "http").unwrap();
    assert!(http.url.starts_with("https://dl.mixcloud.com/secure/c/m4a/64/6/f/c/d/d610-b93d-40e5-9086-d731038019d9.m4a?sig="), "{}", http.url);
    assert_eq!((http.ext.as_str(), http.vcodec.as_str()), ("m4a", "none"));
    let hls = i.formats.iter().find(|f| f.format_id == "hls").unwrap();
    assert_eq!(hls.protocol.as_deref(), Some("m3u8_native"));
    let dash = i.formats.iter().find(|f| f.format_id == "dash").unwrap();
    assert!(dash.url.ends_with("/manifest.mpd"));
    assert_eq!(dash.protocol.as_deref(), Some("http_dash_segments"));
}

#[test]
fn test_mixcloud_decrypt_round_trips() {
    let enc = encrypt("https://example.com/a.m4a?x=1");
    assert_eq!(base64_decode(&enc).unwrap().len(), 29);
    assert_eq!(
        decrypt(&enc).as_deref(),
        Some("https://example.com/a.m4a?x=1")
    );
    assert_eq!(decrypt("***"), None);
}

#[test]
fn test_mixcloud_query_escapes_quotes() {
    let q = query("a\"b", "c\\d");
    assert!(q.contains(r#"username: "a\"b", slug: "c\\d""#), "{q}");
}

#[test]
fn test_mixcloud_restrictions_and_missing_tracks() {
    let body = |extra: &str| {
        format!(r#"{{"data":{{"cloudcastLookup":{{"name":"N",{extra}"streamInfo":{{}}}}}}}}"#)
    };
    for (reason, text) in [
        ("tracklist", "licensing restrictions"),
        ("repeat_play", "play limit"),
        ("other", "Track is restricted"),
    ] {
        let f = MockFetcher::new().page(
            &api("u", "s"),
            &body(&format!(r#""restrictedReason":"{reason}","#)),
        );
        let e = video(&f, "https://www.mixcloud.com/u/s/").unwrap_err();
        assert!(e.to_string().contains(text), "{e}");
    }
    let f = MockFetcher::new().page(&api("u", "s"), r#"{"data":{"cloudcastLookup":null}}"#);
    assert_eq!(
        video(&f, "https://www.mixcloud.com/u/s/")
            .unwrap_err()
            .to_string(),
        "[Mixcloud] Track not found"
    );
    let f = MockFetcher::new().page(&api("u", "s"), &body(r#""isExclusive":true,"#));
    assert!(video(&f, "https://www.mixcloud.com/u/s/")
        .unwrap_err()
        .to_string()
        .contains("exclusive"));
    let f = MockFetcher::new().page(&api("u", "s"), &body(""));
    assert!(video(&f, "https://www.mixcloud.com/u/s/")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://www.mixcloud.com/u/s/"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(&api("u", "s"), "<html>blocked</html>");
    assert!(matches!(
        video(&f, "https://www.mixcloud.com/u/s/"),
        Err(Error::Parse(_))
    ));
}

#[test]
fn test_mixcloud_rejects_foreign_url() {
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
fn test_mixcloud_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "dholbach_cryptkeeper");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, &f.ext))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id == "http"));
}

#[test]
fn test_mixcloud_concurrent_manifests() {
    let hls = "https://aod.mixcloud.com/secure/hls/6/f/c/d/d610-b93d-40e5-9086-d731038019d9.m4a/index.m3u8";
    let f = MockFetcher::new()
        .page(
            &api("dholbach", "cryptkeeper"),
            &fixture("sites/mixcloud/cryptkeeper.json"),
        )
        .page(
            hls,
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=68000,CODECS=\"mp4a.40.2\"\naudio.m3u8\n",
        );
    let f = common::ManifestFetcher::new(f, 2);
    let i = video(&f, PAGE).unwrap();
    let ids: Vec<_> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["http", "hls-68", "dash"]);
    f.assert_overlap();
    let h = i
        .formats
        .iter()
        .find(|f| f.format_id.starts_with("hls"))
        .unwrap();
    assert!(h.url.ends_with("/audio.m3u8"), "{}", h.url);
    assert_eq!(h.acodec, "mp4a.40.2");
}
