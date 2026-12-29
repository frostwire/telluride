//! DASH segment downloading: a template MPD fixture served by a loopback
//! server, manifest errors, and a real ffmpeg-made DASH stream merged to mp4.

mod common;
use common::loopback::{pattern, serve_dir, Reply, Server};
use common::{find_ffmpeg, fixture};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use telluride::download::transfer::TransferConfig;
use telluride::download::{download_with, Config};
use telluride::extractor::Context;
use telluride::formats::mpd::{parse_mpd, MpdOptions};
use telluride::http::UreqFetcher;
use telluride::model::{Format, Info};
use telluride::url::Url;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-dash-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path) -> Config {
    Config {
        dir: dir.to_path_buf(),
        transfer: TransferConfig {
            retries: 1,
            backoff: Duration::ZERO,
            progress_interval: Duration::ZERO,
        },
        skip_unavailable_fragments: true,
    }
}

fn run(info: &Info, cfg: &Config) -> (Result<(), telluride::Error>, String) {
    let fetcher = UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &fetcher,
        max_entries: 50,
    };
    let mut out = Vec::new();
    let r = download_with(&ctx, info, false, &mut out, cfg);
    (r, String::from_utf8(out).unwrap())
}

fn info_of(formats: Vec<Format>) -> Info {
    Info {
        id: "dash1".into(),
        title: "DASH Test".into(),
        formats,
        ..Info::default()
    }
}

fn seg_body(path: &str) -> Vec<u8> {
    let seed = path
        .bytes()
        .fold(3u64, |a, b| a.wrapping_mul(131).wrapping_add(u64::from(b)));
    pattern(500 + (seed % 700) as usize, seed)
}

fn dashif_server() -> (Server, String) {
    // 20 s instead of 1 h: ten 2 s segments per representation.
    let mpd = fixture("formats/dashif_vod.mpd").replace("PT1H", "PT20S");
    let text = mpd.clone();
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/vod/manifest.mpd" {
            Reply::ok(text.clone().into_bytes())
        } else {
            Reply::ok(seg_body(&req.path))
        }
    }));
    (srv, mpd)
}

fn parsed(srv: &Server, mpd: &str) -> telluride::formats::mpd::Mpd {
    parse_mpd(
        mpd,
        &Url::parse(&srv.url("/vod/manifest.mpd")).unwrap(),
        &MpdOptions::default(),
    )
    .unwrap()
}

#[test]
fn test_template_mpd_representation_is_downloaded_in_fragment_order() {
    let (srv, mpd) = dashif_server();
    let parsed = parsed(&srv, &mpd);
    let video = parsed
        .formats
        .iter()
        .find(|f| f.format.format_id.contains("V300"))
        .expect("video rep");
    assert!(video.is_fragmented());
    assert!(video.fragments.len() >= 10);
    let expected: Vec<u8> = video
        .fragments
        .iter()
        .flat_map(|f| seg_body(f.url.strip_prefix(&srv.base).unwrap()))
        .collect();
    let dir = scratch("template");
    let (r, log) = run(&info_of(vec![video.format.clone()]), &config(&dir));
    r.unwrap();
    let out = dir.join("DASH_Test-[dash1].mp4");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert!(log.contains("(frag 10/10)"), "{log}");
    assert!(log.contains("[download] Destination: "));
    // The init segment is requested first, then segments in order.
    let paths = srv.paths();
    assert_eq!(paths[0], "/vod/manifest.mpd");
    assert!(paths.iter().any(|p| p.ends_with("V300/init.mp4")));
    assert!(
        paths.iter().position(|p| p.ends_with("V300/init.mp4"))
            < paths.iter().position(|p| p.ends_with("V300/1.m4s"))
    );
}

#[test]
fn test_format_id_prefix_may_differ_from_ours() {
    let (srv, mpd) = dashif_server();
    let parsed = parsed(&srv, &mpd);
    let mut video = parsed
        .formats
        .iter()
        .find(|f| f.format.format_id.contains("V300"))
        .unwrap()
        .format
        .clone();
    video.format_id = video.format_id.replace("dash-", "custom-");
    let dir = scratch("prefix");
    run(&info_of(vec![video]), &config(&dir)).0.unwrap();
    assert!(dir.join("DASH_Test-[dash1].mp4").exists());
}

#[test]
fn test_unknown_representation_live_and_missing_manifest_are_errors() {
    let (srv, mpd) = dashif_server();
    let parsed = parsed(&srv, &mpd);
    let mut ghost = parsed.formats[0].format.clone();
    ghost.format_id = "dash-nope".into();
    let dir = scratch("errors");
    let msg = run(&info_of(vec![ghost]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("no representation dash-nope"), "{msg}");

    let live = fixture("formats/dashif_livesim_dynamic.mpd");
    let live_srv = Server::start(Box::new(move |_| Reply::ok(live.clone().into_bytes())));
    let mut f = parsed.formats[0].format.clone();
    f.url = live_srv.url("/live/manifest.mpd");
    let msg = run(&info_of(vec![f.clone()]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("Live DASH"), "{msg}");

    let gone = Server::start(Box::new(|_| Reply::not_found()));
    f.url = gone.url("/x.mpd");
    let msg = run(&info_of(vec![f]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert_eq!(
        msg,
        "Unable to download MPD information: HTTP Error 404: Not Found"
    );
}

#[test]
fn test_drm_protected_manifest_is_refused() {
    let drm = fixture("formats/axinom_drm.mpd");
    let srv = Server::start(Box::new(move |_| Reply::ok(drm.clone().into_bytes())));
    let base = Url::parse(&srv.url("/d/manifest.mpd")).unwrap();
    let parsed = parse_mpd(
        &fixture("formats/axinom_drm.mpd"),
        &base,
        &MpdOptions::default(),
    )
    .unwrap();
    let Some(protected) = parsed.formats.iter().find(|f| f.extra.has_drm) else {
        eprintln!("skipped: the fixture marks no representation as DRM");
        return;
    };
    let dir = scratch("drm");
    let msg = run(&info_of(vec![protected.format.clone()]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("DRM"), "{msg}");
}

fn ffmpeg_dash(ffmpeg: &Path, dir: &Path) -> bool {
    Command::new(ffmpeg)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=4:size=96x96:rate=10",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=4",
        ])
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "20",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
        ])
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-f",
            "dash",
            "-seg_duration",
            "2",
            "-adaptation_sets",
            "id=0,streams=v id=1,streams=a",
        ])
        .arg(dir.join("manifest.mpd"))
        .stdin(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn test_real_ffmpeg_dash_is_expanded_downloaded_and_merged() {
    let Some(ffmpeg) = find_ffmpeg() else {
        eprintln!("skipped: ffmpeg is not installed");
        return;
    };
    let site = scratch("real-site");
    if !ffmpeg_dash(&ffmpeg, &site) {
        eprintln!("skipped: this ffmpeg cannot write DASH");
        return;
    }
    let srv = Server::start(serve_dir(site));
    // Generic style: the manifest URL alone, expanded by the downloader.
    let info = info_of(vec![Format {
        protocol: Some("http_dash_segments".into()),
        vcodec: "unknown".into(),
        acodec: "unknown".into(),
        ..Format::new("direct", srv.url("/manifest.mpd"), "mpd")
    }]);
    let dir = scratch("real-out");
    let (r, log) = run(&info, &config(&dir));
    r.unwrap();
    assert!(log.contains("[Merger] Merging formats into"), "{log}");
    let out = dir.join("DASH_Test-[dash1].mp4");
    let probe = Command::new(&ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(&out)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&probe.stderr).into_owned();
    assert!(
        text.contains("Video: h264") && text.contains("Audio: aac"),
        "{text}"
    );
    assert!(text.contains("Duration: 00:00:04"), "{text}");
    let decode = Command::new(&ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&out)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        decode.status.success() && decode.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&decode.stderr)
    );
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        ["DASH_Test-[dash1].mp4"],
        "halves are deleted after the merge"
    );
}

#[test]
fn test_garbage_manifests_and_fragmentless_representations_are_errors() {
    let dir = scratch("garbage");
    let junk = Server::start(Box::new(|_| {
        Reply::ok(b"<html>not a manifest</html>".to_vec())
    }));
    let f = Format {
        protocol: Some("http_dash_segments".into()),
        ..Format::new("dash-v", junk.url("/m.mpd"), "mp4")
    };
    let msg = run(&info_of(vec![f]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert!(
        msg.starts_with("Unable to download MPD information:"),
        "{msg}"
    );

    // A single-file representation (BaseURL only) has no fragments to fetch.
    let mpd = r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT10S"><Period><AdaptationSet mimeType="video/mp4"><Representation id="v1" bandwidth="1000" codecs="avc1.64001e" width="640" height="360"><BaseURL>video.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"#;
    let srv = Server::start(Box::new(move |_| Reply::ok(mpd.as_bytes().to_vec())));
    let parsed = parse_mpd(
        mpd,
        &Url::parse(&srv.url("/s/m.mpd")).unwrap(),
        &MpdOptions::default(),
    )
    .unwrap();
    let mut fmt = parsed.formats[0].format.clone();
    fmt.url = srv.url("/s/m.mpd");
    fmt.protocol = Some("http_dash_segments".into());
    let msg = run(&info_of(vec![fmt]), &config(&dir))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("has no fragments"), "{msg}");
}

#[test]
fn test_dash_refuses_non_media_extension_before_writing() {
    let url = "https://example.com/video.mpd";
    let mpd = br#"<MPD><Period><AdaptationSet mimeType="video/exe">
        <Representation id="av" codecs="avc1.64001f,mp4a.40.2"><BaseURL>av</BaseURL></Representation>
        </AdaptationSet></Period></MPD>"#;
    let f = common::MockFetcher::new()
        .route(url, 200, "application/dash+xml", mpd.to_vec())
        .route(
            "https://example.com/av",
            200,
            "video/mp4",
            b"media".to_vec(),
        );
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let info = info_of(vec![Format::new("dash", url, "mpd")]);
    let dir = scratch("extension");
    for audio in [false, true] {
        let err = download_with(&ctx, &info, audio, &mut Vec::new(), &config(&dir)).unwrap_err();
        assert!(
            matches!(&err, telluride::Error::Download(msg) if msg.contains("unsupported media extension")),
            "{err}"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}
