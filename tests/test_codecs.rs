//! `parse_codecs` against yt-dlp's `parse_codecs` (expected values were
//! produced by running the Python function, see
//! `tests/fixtures/formats/crosscheck.py`).

mod common;
use telluride::formats::codecs::parse_codecs;

fn pair(s: &str) -> (String, String) {
    let c = parse_codecs(s).unwrap_or_else(|| panic!("{s:?} recognised"));
    (c.vcodec, c.acodec)
}

#[test]
fn test_video_and_audio_split() {
    assert_eq!(
        pair("avc1.64001f,mp4a.40.2"),
        ("avc1.64001f".into(), "mp4a.40.2".into())
    );
    assert_eq!(
        pair(" mp4a.40.2 , avc1.4d401e "),
        ("avc1.4d401e".into(), "mp4a.40.2".into())
    );
}

#[test]
fn test_missing_side_is_none() {
    assert_eq!(pair("avc1.640028"), ("avc1.640028".into(), "none".into()));
    assert_eq!(pair("opus"), ("none".into(), "opus".into()));
    assert_eq!(pair("ec-3"), ("none".into(), "ec-3".into()));
}

#[test]
fn test_head_is_lowercased_but_rest_is_kept() {
    assert_eq!(pair("AVC1.4D401E,MP4A.40.2").0, "avc1.4D401E");
    assert_eq!(pair("Opus").1, "opus");
}

#[test]
fn test_first_video_and_first_audio_win() {
    assert_eq!(
        pair("avc1.64001f,hvc1.2.4.L123.B0,mp4a.40.2,ac-3"),
        ("avc1.64001f".into(), "mp4a.40.2".into())
    );
}

#[test]
fn test_dynamic_range() {
    let hdr = |s: &str| parse_codecs(s).and_then(|c| c.dynamic_range);
    assert_eq!(hdr("dvh1.05.06").as_deref(), Some("DV"));
    assert_eq!(hdr("dvhe.08.07,ec-3").as_deref(), Some("DV"));
    assert_eq!(hdr("av1.0.08M.10").as_deref(), Some("HDR10"));
    // "av01" is normalised to "av1" (zero run before a digit), as in yt-dlp.
    assert_eq!(
        hdr("av01.0.08M.10.0.110.09.16.09.0").as_deref(),
        Some("HDR10")
    );
    assert_eq!(hdr("av01.0.04M.08").as_deref(), None);
    assert_eq!(hdr("vp09.02.10.10").as_deref(), Some("HDR10"));
    assert_eq!(hdr("vp9.2").as_deref(), Some("HDR10"));
    assert_eq!(hdr("vp9").as_deref(), None);
    assert_eq!(hdr("avc1.64001f").as_deref(), None);
}

#[test]
fn test_zero_runs_in_the_head_are_normalised_for_matching_only() {
    // "vp09" matches the vp9 family; the reported codec keeps its spelling.
    assert_eq!(pair("vp09.00.10.08").0, "vp09.00.10.08");
    assert_eq!(
        pair("vp09.02.10.10,opus"),
        ("vp09.02.10.10".into(), "opus".into())
    );
}

#[test]
fn test_subtitle_codecs() {
    let c = parse_codecs("stpp.ttml.im1t").unwrap();
    assert_eq!(c.scodec.as_deref(), Some("stpp.ttml.im1t"));
    assert_eq!((c.vcodec.as_str(), c.acodec.as_str()), ("none", "none"));
    let c = parse_codecs("wvtt,avc1.4d401e").unwrap();
    assert_eq!(c.scodec.as_deref(), Some("wvtt"));
}

#[test]
fn test_two_unknown_entries_are_assumed_video_then_audio() {
    assert_eq!(pair("foo,bar"), ("foo".into(), "bar".into()));
}

#[test]
fn test_unrecognised_input_is_none() {
    for s in ["", " ", ",", ",,", "foo", "foo,bar,baz", "\0\u{1}", "💥"] {
        assert!(parse_codecs(s).is_none(), "{s:?}");
    }
}

#[test]
fn test_absurd_input_does_not_panic() {
    let long = "0".repeat(100_000);
    assert!(parse_codecs(&long).is_none());
    let many = "avc1.0,".repeat(50_000);
    assert!(parse_codecs(&many).is_some());
    assert!(parse_codecs("avc1.00000000000000000000").is_some());
}

/// Every input in `expected/codecs.json`, answered by Python yt-dlp.
#[test]
fn test_matches_python_yt_dlp_on_the_oracle_inputs() {
    let rows: serde_json::Value =
        serde_json::from_str(&common::fixture("formats/expected/codecs.json")).unwrap();
    let rows = rows.as_array().unwrap();
    assert!(rows.len() > 30);
    for row in rows {
        let input = row["input"].as_str().unwrap();
        let got = parse_codecs(input);
        assert_eq!(
            got.is_some(),
            row["recognised"].as_bool().unwrap(),
            "{input:?}"
        );
        let Some(got) = got else { continue };
        assert_eq!(
            Some(got.vcodec.as_str()),
            row["vcodec"].as_str(),
            "{input:?}"
        );
        assert_eq!(
            Some(got.acodec.as_str()),
            row["acodec"].as_str(),
            "{input:?}"
        );
        assert_eq!(got.scodec.as_deref(), row["scodec"].as_str(), "{input:?}");
        assert_eq!(
            got.dynamic_range.as_deref(),
            row["dynamic_range"].as_str(),
            "{input:?}"
        );
    }
}
