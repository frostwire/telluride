//! The generated extractor registry.

mod common;
use common::MockFetcher;
use telluride::extractor::{extract, find, Context, REGISTRY};
use telluride::model::Extracted;
use telluride::url::Url;

/// `Generic` accepts everything, so it has to be the last entry.
#[test]
fn test_generic_is_last_and_keys_are_unique() {
    assert_eq!(REGISTRY.last().unwrap().key(), "Generic");
    let mut keys: Vec<&str> = REGISTRY.iter().map(|e| e.key()).collect();
    let n = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), n, "duplicate extractor keys");
}

/// Specific extractors win over Generic for their own hosts only.
#[test]
fn test_specific_extractor_claims_its_host() {
    let own = Url::parse("https://www.example.invalid/v/1").unwrap();
    assert_eq!(find(&own).unwrap().key(), "ExampleSite");
    let other = Url::parse("https://example.com/v/1").unwrap();
    assert_eq!(find(&other).unwrap().key(), "Generic");
}

/// No two non-generic extractors may claim the same URL (order would silently
/// decide). Extend `SAMPLES` whenever a new extractor lands.
#[test]
fn test_no_two_specific_extractors_claim_the_same_url() {
    const SAMPLES: &[&str] = &[
        "https://www.example.invalid/v/1",
        "https://example.com/",
        "https://www.youtube.com/watch?v=abc",
        "https://vimeo.com/1",
        "https://streamable.com/dnd1",
        "https://www.reddit.com/r/videos/comments/6rrwyj/that_small_heart_attack/",
        "https://v.redd.it/zv89llsvexdz",
        "https://redd.it/6rrwyj",
        "https://www.tiktok.com/@tiktok/video/7106594312292453675",
        "https://vm.tiktok.com/ZTR45GpSF/",
        "https://www.facebook.com/watch/?v=647537299265662",
        "https://www.facebook.com/reel/1195289147628387",
        "https://fb.watch/abc123_XYZ/",
        "https://www.facebook.com/share/v/1AS8x5E3Nw/",
        "https://coub.com/view/5u5n1",
        "https://www.bitchute.com/video/UGlrF9o9b-Q/",
        "https://imgur.com/A61SaA1",
        "https://rumble.com/embed/v2e7kjc/",
        "https://archive.org/details/Cops1922",
        "https://youtube-dl.bandcamp.com/track/youtube-dl-test-song",
        "https://www.ted.com/talks/sir_ken_robinson_do_schools_kill_creativity",
        "https://ok.ru/video/20079905452",
        "https://clips.twitch.tv/FaintLightGullWholeWheat",
        "https://www.mixcloud.com/dholbach/cryptkeeper/",
        "https://bsky.app/profile/bsky.app/post/3l3vgf77uco2g",
        "https://vimeo.com/76979871",
        "https://medal.tv/games/valorant/clips/jTBFnLKdLy15K",
        "https://www.vidlii.com/watch?v=tJluaH4BJ3v",
        "https://soundcloud.com/forss/flickermood",
        "https://framatube.org/videos/watch/9c9de5e8-0a1e-484a-b099-e80766180a6d",
        "https://www.flickr.com/photos/forestwander-nature-pictures/5645318632/",
        "https://www.pinterest.com/pin/664281013778109217/",
        "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
        "https://www.twitch.tv/videos/2928653119",
            "https://commons.wikimedia.org/wiki/File:Die_Temperaturkurve_der_Erde_(ZDF,_Terra_X)_720p_HD_50FPS.webm",
            "https://share.vidyard.com/watch/PaQzDAT1h8JqB8ivEu2j6Y",
            "https://www.jamendo.com/track/196219/stories-from-emona-i",
            "https://audius.co/ZEVY/sweater-weather-zevy-remix",
            "https://www.bandlab.com/track/04b37e88dba24967b9dac8eb8567ff39_07d7f906fc96ee11b75e000d3a428fff",
            "https://audioboom.com/posts/7398103",
            "https://api.spreaker.com/episode/12534508",
            "https://api.simplecast.com/episodes/b6dc49a2-9404-4853-9aa9-9cfc097be876",
            "https://vocaroo.com/1de8yA3LNe77",
            "https://api.spreaker.com/show/4652058",
            "https://framatube.org/c/framasoft_channel/videos",
            "https://www.twitch.tv/riotgames/videos",
            "https://audius.co/ZEVY/playlist/some-list-1",
            "https://soundcloud.com/the-concept-band/sets/the-royal-concept-ep",
            "https://blazo.bandcamp.com/album/jazz-format-mixtape-vol-1",
            "https://www.jamendo.com/album/29279/between-two-worlds",
            "https://www.bitchute.com/embed/UGlrF9o9b-Q/",
            "https://rumble.com/v2gszuq-augustine-college-faith-seeking-understanding-interview-with-todd-anderson.html",
    ];
    for s in SAMPLES {
        let u = Url::parse(s).unwrap();
        let claimants: Vec<&str> = REGISTRY
            .iter()
            .filter(|e| e.key() != "Generic" && e.suitable(&u))
            .map(|e| e.key())
            .collect();
        assert!(claimants.len() <= 1, "{s} claimed by {claimants:?}");
    }
}

/// The template extractor works end to end through the registry.
#[test]
fn test_example_site_extracts_video_tag() {
    let f = MockFetcher::new().page(
        "https://example.invalid/v/1",
        r#"<title>T</title><video src="/m/a.mp4"></video>"#,
    );
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let Extracted::Video(i) = extract(&ctx, "https://example.invalid/v/1").unwrap() else {
        panic!()
    };
    assert_eq!(i.extractor_key, "ExampleSite");
    assert_eq!(i.formats[0].url, "https://example.invalid/m/a.mp4");
}
