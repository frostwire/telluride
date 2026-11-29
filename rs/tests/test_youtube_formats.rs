//! Turning `streamingData` into formats: challenges, cipher/`n` application,
//! codec and mime parsing, and ordering. Offline, on recorded responses.

mod common;
use common::fixture;
use serde_json::{json, Value};
use telluride::extractor::youtube::formats::{
    apply_signature, build_formats, collect_challenges, final_url, mime_to_ext, parse_codecs,
    query_value, set_query_param, split_mime, stream_url, ClientResponse, Solved, StreamUrl,
};

fn recorded(client: &'static str, file: &str) -> ClientResponse {
    ClientResponse {
        client,
        body: serde_json::from_str(&fixture(file)).unwrap(),
    }
}

fn both() -> Vec<ClientResponse> {
    vec![
        recorded("tv_samsung", "youtube/player_tv_samsung_jNQXAC9IVRw.json"),
        recorded("visionos", "youtube/player_visionos_jNQXAC9IVRw.json"),
    ]
}

fn solved_for_recording() -> Solved {
    let mut s = Solved::default();
    s.n.insert("6Qzc4YbjAkbUXXrn4".into(), "SOLVED_A".into());
    s.n.insert("pklMd_Z-bGzaDxUEX".into(), "SOLVED_B".into());
    s
}

#[test]
fn test_challenges_are_collected_from_the_tv_client_only() {
    let all = collect_challenges(&both());
    assert_eq!(
        all.n.iter().map(String::as_str).collect::<Vec<_>>(),
        ["6Qzc4YbjAkbUXXrn4", "pklMd_Z-bGzaDxUEX"]
    );
    assert!(all.sig_lens.is_empty());
    assert!(!all.is_empty());
    let visionos_only = collect_challenges(&both()[1..]);
    assert!(visionos_only.is_empty(), "visionos URLs carry no n");
}

#[test]
fn test_formats_with_unsolved_challenges_are_dropped_not_guessed() {
    let none = build_formats(&both(), &Solved::default(), Some(19.0));
    assert!(none
        .iter()
        .all(|f| !f.url.contains("n=6Qzc") && !f.url.contains("n=pklMd")));
    assert!(
        none.iter().all(|f| f.format_id != "18"),
        "18 is tv_samsung only"
    );
    assert!(none.len() >= 15, "visionos formats survive: {}", none.len());
}

#[test]
fn test_solved_n_is_substituted_in_every_url() {
    let fmts = build_formats(&both(), &solved_for_recording(), Some(19.0));
    let f18 = fmts.iter().find(|f| f.format_id == "18").unwrap();
    let n = query_value(&f18.url, "n").unwrap();
    assert!(n == "SOLVED_A" || n == "SOLVED_B", "{n}");
    assert!(fmts
        .iter()
        .all(|f| query_value(&f.url, "n").is_none_or(|n| n.starts_with("SOLVED"))));
}

#[test]
fn test_first_client_wins_duplicate_streams_and_drc_is_kept_apart() {
    let fmts = build_formats(&both(), &solved_for_recording(), Some(19.0));
    let ids: Vec<&str> = fmts.iter().map(|f| f.format_id.as_str()).collect();
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!(ids.len(), unique.len(), "{ids:?}");
    assert!(ids.contains(&"251") && ids.contains(&"251-drc"));
    let f133 = fmts.iter().find(|f| f.format_id == "133").unwrap();
    assert!(
        f133.url.contains("c=TVHTML5") || f133.url.contains("c=TV"),
        "{}",
        f133.url
    );
}

#[test]
fn test_format_fields_match_what_yt_dlp_reports() {
    let fmts = build_formats(&both(), &solved_for_recording(), Some(19.0));
    let get = |id: &str| fmts.iter().find(|f| f.format_id == id).unwrap();
    let a251 = get("251");
    assert_eq!(
        (
            a251.ext.as_str(),
            a251.acodec.as_str(),
            a251.vcodec.as_str()
        ),
        ("webm", "opus", "none")
    );
    assert_eq!(a251.format_note.as_deref(), Some("medium"));
    assert_eq!(a251.protocol.as_deref(), Some("https"));
    assert!(a251.abr.unwrap() > 100.0 && a251.vbr == Some(0.0));
    assert_eq!(a251.filesize, Some(252_182));
    assert!(a251.filesize_approx.unwrap().abs_diff(252_182) < 100);
    assert!(a251.height.is_none() && a251.fps.is_none());
    let a140 = get("140");
    assert_eq!(
        (a140.ext.as_str(), a140.acodec.as_str()),
        ("m4a", "mp4a.40.2")
    );
    let v133 = get("133");
    assert_eq!(
        (v133.height, v133.width, v133.fps),
        (Some(240), Some(320), Some(15.0))
    );
    assert!(v133.vcodec.starts_with("avc1") && v133.acodec == "none" && v133.abr == Some(0.0));
    assert_eq!(v133.format_note.as_deref(), Some("240p"));
    let v278 = get("278");
    assert_eq!((v278.ext.as_str(), v278.vcodec.as_str()), ("webm", "vp9"));
    assert!(get("395").vcodec.starts_with("av01"));
    let m18 = get("18");
    assert!(m18.has_audio() && m18.has_video());
    assert_eq!((m18.ext.as_str(), m18.height), ("mp4", Some(240)));
    assert!(m18.abr.is_none() && m18.vbr.is_none());
    assert!(get("139-drc")
        .format_note
        .as_deref()
        .unwrap()
        .contains("DRC"));
}

#[test]
fn test_formats_are_ordered_audio_first_then_worst_to_best() {
    let fmts = build_formats(&both(), &solved_for_recording(), Some(19.0));
    let first_video = fmts.iter().position(|f| f.has_video()).unwrap();
    assert!(fmts[..first_video].iter().all(|f| !f.has_video()));
    assert!(fmts[first_video..].iter().all(|f| f.has_video()));
    let audio: Vec<f64> = fmts[..first_video].iter().filter_map(|f| f.abr).collect();
    assert!(audio.windows(2).all(|w| w[0] <= w[1] + 70.0), "{audio:?}");
    let heights: Vec<u32> = fmts[first_video..]
        .iter()
        .filter_map(|f| f.height)
        .collect();
    assert!(heights.windows(2).all(|w| w[0] <= w[1]), "{heights:?}");
}

#[test]
fn test_every_format_has_a_downloadable_https_url() {
    for f in build_formats(&both(), &solved_for_recording(), Some(19.0)) {
        assert!(
            f.url.starts_with("https://") && f.url.contains("googlevideo.com"),
            "{}",
            f.url
        );
        assert!(
            f.url.contains("sig=") || f.url.contains("lsig="),
            "{}",
            f.url
        );
    }
}

// ---- cipher ------------------------------------------------------------------

fn cipher_response(s: &str, sp: &str) -> ClientResponse {
    let url = "https://rr1.googlevideo.com/videoplayback?itag=140&n=NNN&mime=audio%2Fmp4";
    let cipher = format!(
        "s={}&sp={sp}&url={}",
        telluride::url::percent_encode(s),
        telluride::url::percent_encode(url)
    );
    ClientResponse {
        client: "web",
        body: json!({"streamingData": {"adaptiveFormats": [{
            "itag": 140, "signatureCipher": cipher, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
            "audioQuality": "AUDIO_QUALITY_MEDIUM", "averageBitrate": 130000, "contentLength": "1000"
        }]}}),
    }
}

#[test]
fn test_signature_cipher_is_parsed_and_applied() {
    let r = cipher_response("abcdefghij", "sig");
    let stream = &r.body["streamingData"]["adaptiveFormats"][0];
    match stream_url(stream) {
        Some(StreamUrl::Cipher { url, s, sp }) => {
            assert!(url.starts_with("https://rr1.googlevideo.com/videoplayback?itag=140"));
            assert_eq!((s.as_str(), sp.as_str()), ("abcdefghij", "sig"));
        }
        other => panic!("{other:?}"),
    }
    let needs = collect_challenges(std::slice::from_ref(&r));
    assert_eq!(needs.sig_lens.iter().copied().collect::<Vec<_>>(), [10]);
    assert_eq!(
        needs.n.iter().map(String::as_str).collect::<Vec<_>>(),
        ["NNN"]
    );

    let mut solved = Solved::default();
    solved.sig.insert(10, vec![9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    solved.n.insert("NNN".into(), "mmm".into());
    let url = final_url(stream, &solved).unwrap();
    assert!(url.ends_with("&sig=jihgfedcba"), "{url}");
    assert_eq!(query_value(&url, "n").as_deref(), Some("mmm"));
    let fmts = build_formats(&[r], &solved, None);
    assert_eq!(fmts.len(), 1);
    assert_eq!(fmts[0].format_id, "140");
}

#[test]
fn test_cipher_without_a_solved_signature_is_dropped() {
    let r = cipher_response("abcdefghij", "sig");
    let mut solved = Solved::default();
    solved.n.insert("NNN".into(), "mmm".into());
    assert!(build_formats(&[r], &solved, None).is_empty());
}

#[test]
fn test_cipher_uses_the_sp_parameter_name_and_defaults_to_signature() {
    let mut solved = Solved::default();
    solved.sig.insert(3, vec![2, 1, 0]);
    solved.n.insert("NNN".into(), "m".into());
    let r = cipher_response("xyz", "lsig");
    let u = final_url(&r.body["streamingData"]["adaptiveFormats"][0], &solved).unwrap();
    assert!(u.ends_with("&lsig=zyx"), "{u}");
    let no_sp = json!({"signatureCipher": "s=xyz&url=https%3A%2F%2Fh.example%2Fv%3Fn%3DNNN"});
    assert!(final_url(&no_sp, &solved)
        .unwrap()
        .contains("&signature=zyx"));
}

#[test]
fn test_malformed_ciphers_and_urls_are_ignored() {
    for bad in [
        json!({}),
        json!({"url": 5}),
        json!({"signatureCipher": 5}),
        json!({"signatureCipher": ""}),
        json!({"signatureCipher": "s=abc"}),
        json!({"signatureCipher": "url=notaurl&s=abc"}),
        json!({"signatureCipher": "url=https%3A%2F%2Fx.example%2F"}),
        json!({"signatureCipher": "url=https%3A%2F%2Fx.example%2F&s="}),
    ] {
        assert_eq!(stream_url(&bad), None, "{bad}");
    }
}

#[test]
fn test_apply_signature_rejects_out_of_range_indexes() {
    assert_eq!(apply_signature("abc", &[2, 0, 1]).as_deref(), Some("cab"));
    assert_eq!(apply_signature("abc", &[3]), None);
    assert_eq!(
        apply_signature("日本語", &[2, 1, 0]).as_deref(),
        Some("語本日")
    );
    assert_eq!(apply_signature("abc", &[]).as_deref(), Some(""));
}

// ---- helpers -----------------------------------------------------------------

#[test]
fn test_set_query_param_replaces_in_place_or_appends() {
    assert_eq!(
        set_query_param("https://h/p?a=1&n=old&z=%2C", "n", "new"),
        "https://h/p?a=1&n=new&z=%2C"
    );
    assert_eq!(
        set_query_param("https://h/p?a=1", "n", "x y"),
        "https://h/p?a=1&n=x%20y"
    );
    assert_eq!(set_query_param("https://h/p", "n", "v"), "https://h/p?n=v");
    assert_eq!(
        set_query_param("https://h/p?n=1#frag", "n", "2"),
        "https://h/p?n=2#frag"
    );
    assert_eq!(
        set_query_param("https://h/p?&&a=1", "b", "2"),
        "https://h/p?a=1&b=2"
    );
}

#[test]
fn test_query_value_decodes_and_handles_missing_parts() {
    assert_eq!(
        query_value("https://h/p?n=a%2Bb&x=1", "n").as_deref(),
        Some("a+b")
    );
    assert_eq!(query_value("https://h/p?x=1", "n"), None);
    assert_eq!(query_value("https://h/p", "n"), None);
    assert_eq!(
        query_value("https://h/p?n=1#n=2", "n").as_deref(),
        Some("1")
    );
}

#[test]
fn test_codec_and_mime_parsing() {
    assert_eq!(
        parse_codecs("avc1.4D400C"),
        ("avc1.4D400C".into(), "none".into())
    );
    assert_eq!(
        parse_codecs("avc1.42001E, mp4a.40.2"),
        ("avc1.42001E".into(), "mp4a.40.2".into())
    );
    assert_eq!(parse_codecs("opus"), ("none".into(), "opus".into()));
    assert_eq!(parse_codecs("vp9"), ("vp9".into(), "none".into()));
    assert_eq!(
        parse_codecs("av01.0.00M.08"),
        ("av01.0.00M.08".into(), "none".into())
    );
    assert_eq!(
        parse_codecs("vp09.00.10.08,opus"),
        ("vp09.00.10.08".into(), "opus".into())
    );
    assert_eq!(parse_codecs(""), ("none".into(), "none".into()));
    assert_eq!(parse_codecs("weird.codec"), ("none".into(), "none".into()));
    assert_eq!(
        split_mime("video/mp4; codecs=\"avc1.4D400C\""),
        ("video/mp4".into(), "avc1.4D400C".into())
    );
    assert_eq!(
        split_mime("audio/webm"),
        ("audio/webm".into(), String::new())
    );
    assert_eq!(mime_to_ext("audio/mp4"), Some("m4a"));
    assert_eq!(mime_to_ext("VIDEO/WEBM"), Some("webm"));
    assert_eq!(mime_to_ext("video/3gpp"), Some("3gp"));
    assert_eq!(mime_to_ext("application/x-unknown"), None);
}

fn stream(extra: Value) -> ClientResponse {
    let mut s = json!({"itag": 18, "url": "https://h.googlevideo.com/videoplayback?itag=18"});
    s.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    ClientResponse {
        client: "x",
        body: json!({"streamingData": {"formats": [s]}}),
    }
}

#[test]
fn test_streams_without_mime_type_fall_back_to_the_itag_table() {
    let f = &build_formats(&[stream(json!({}))], &Solved::default(), None)[0];
    assert_eq!((f.ext.as_str(), f.height), ("mp4", Some(360)));
    assert!(f.vcodec.starts_with("avc1") && f.acodec.starts_with("mp4a"));
    let f = &build_formats(&[stream(json!({"itag": 251}))], &Solved::default(), None)[0];
    assert_eq!(
        (f.ext.as_str(), f.acodec.as_str(), f.vcodec.as_str()),
        ("webm", "opus", "none")
    );
    assert_eq!(f.abr, Some(160.0));
}

#[test]
fn test_unwanted_streams_are_skipped() {
    for extra in [
        json!({"targetDurationSec": 5}),
        json!({"type": "FORMAT_STREAM_TYPE_OTF"}),
        json!({"drmFamilies": ["WIDEVINE"]}),
        json!({"itag": "not a number"}),
    ] {
        assert!(
            build_formats(&[stream(extra.clone())], &Solved::default(), None).is_empty(),
            "{extra}"
        );
    }
}

#[test]
fn test_super_resolution_and_audio_track_notes() {
    let f = &build_formats(
        &[stream(json!({
            "url": "https://h.googlevideo.com/videoplayback?itag=18&xtags=sr%3D1",
            "audioTrack": {"id": "en.4", "displayName": "English (original)", "audioIsDefault": true},
            "qualityLabel": "720p", "projectionType": "EQUIRECTANGULAR",
            "spatialAudioType": "SPATIAL_AUDIO_TYPE_AMBISONICS_QUAD"
        }))],
        &Solved::default(),
        None,
    )[0];
    assert_eq!(f.format_id, "18-sr");
    let note = f.format_note.as_deref().unwrap();
    for part in [
        "English (original) (default)",
        "720p",
        "AI-upscaled",
        "equi",
        "ambisonics_quad",
    ] {
        assert!(note.contains(part), "{note}");
    }
}

#[test]
fn test_quality_fixups_for_tiny_audio_and_itag_17() {
    let f = &build_formats(
        &[stream(
            json!({"itag": 139, "quality": "tiny", "audioQuality": "AUDIO_QUALITY_LOW",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\""}),
        )],
        &Solved::default(),
        None,
    )[0];
    assert_eq!(f.format_note.as_deref(), Some("low"));
    let f = &build_formats(
        &[stream(json!({"itag": 17, "quality": "small"}))],
        &Solved::default(),
        None,
    )[0];
    assert_eq!(f.format_id, "17");
}

#[test]
fn test_empty_and_garbage_responses_build_nothing() {
    for body in [
        json!({}),
        json!({"streamingData": 5}),
        json!({"streamingData": {"formats": "x"}}),
        json!({"streamingData": {"formats": [1, "a", null]}}),
    ] {
        let r = ClientResponse { client: "x", body };
        assert!(build_formats(std::slice::from_ref(&r), &Solved::default(), None).is_empty());
        assert!(collect_challenges(&[r]).is_empty());
    }
}

#[test]
fn test_http_chunk_size_is_set_only_on_throttled_googlevideo_formats() {
    use telluride::extractor::youtube::formats::{chunk_size_for, GOOGLEVIDEO_CHUNK};
    assert_eq!(GOOGLEVIDEO_CHUNK, 10 * 1024 * 1024);
    let gv = "https://rr1---sn-x.googlevideo.com/videoplayback?itag=251";
    assert_eq!(chunk_size_for(gv), Some(GOOGLEVIDEO_CHUNK));
    assert_eq!(chunk_size_for(&format!("{gv}&ratebypass=yes")), None);
    assert_eq!(
        chunk_size_for(&format!("{gv}&ratebypass=no")),
        Some(GOOGLEVIDEO_CHUNK)
    );
    assert_eq!(
        chunk_size_for("https://manifest.googlevideo.com/api/manifest/hls"),
        None
    );
    assert_eq!(
        chunk_size_for("https://example.com/videoplayback?itag=1"),
        None
    );
    assert_eq!(chunk_size_for("not a url"), None);
    // Recorded streams: every adaptive format is chunked; the rest follow the URL rule.
    let fmts = build_formats(&both(), &solved_for_recording(), Some(19.0));
    for f in &fmts {
        assert_eq!(f.http_chunk_size, chunk_size_for(&f.url), "{}", f.format_id);
    }
    assert!(fmts
        .iter()
        .filter(|f| !f.url.contains("ratebypass=yes"))
        .all(|f| f.http_chunk_size == Some(GOOGLEVIDEO_CHUNK)));
    assert!(fmts
        .iter()
        .filter(|f| f.url.contains("ratebypass=yes"))
        .all(|f| f.http_chunk_size.is_none()));
    assert!(fmts
        .iter()
        .any(|f| f.format_id == "251" && f.http_chunk_size.is_some()));
}

/// Regression: with the Samsung TV client first, the downloaded URLs were the
/// TV ones, which googlevideo answered with 403 on most requests (found by
/// running FrostWire's TellurideTests.testDownload against the Rust binary;
/// the Python Telluride only ever gets visionos URLs, which download
/// reliably). The visionos client must win duplicate streams.
#[test]
fn test_visionos_urls_take_priority_over_the_tv_clients() {
    use telluride::extractor::youtube::clients::STREAM_CLIENTS;
    assert_eq!(STREAM_CLIENTS[0].name, "visionos");
    let in_priority_order: Vec<ClientResponse> = STREAM_CLIENTS
        .iter()
        .map(|c| {
            let file = match c.name {
                "visionos" => "youtube/player_visionos_jNQXAC9IVRw.json",
                _ => "youtube/player_tv_samsung_jNQXAC9IVRw.json",
            };
            recorded(c.name, file)
        })
        .collect();
    let fmts = build_formats(&in_priority_order, &solved_for_recording(), Some(19.0));
    let f133 = fmts.iter().find(|f| f.format_id == "133").unwrap();
    assert!(f133.url.contains("c=VISIONOS"), "{}", f133.url);
}
