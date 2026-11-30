//! `app::run` in download mode, end to end. This file holds ONE test because
//! it changes the process working directory (FrostWire sets the cwd and
//! Telluride writes there); no other test in this binary may run.

mod common;
use common::{fixture, MockFetcher};
use telluride::app::run;
use telluride::download::ffmpeg::find_ffmpeg;

fn go(argv: &[&str], fetcher: &MockFetcher) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let code = run(&argv, fetcher, &mut out);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn test_download_modes_through_app_run_in_the_cwd() {
    let dir = std::env::temp_dir().join(format!("telluride-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();

    // 1. Default mode: the page's og:video is downloaded into the cwd.
    let media = vec![7u8; 200_000];
    let fetcher = MockFetcher::new()
        .page(
            "https://site.example.com/w",
            &fixture("generic/og_video.html"),
        )
        .route(
            "https://cdn.example.com/v/sunset.mp4",
            200,
            "video/mp4",
            media.clone(),
        )
        .route(
            "http://cdn.example.com/v/sunset.mp4",
            200,
            "video/mp4",
            media.clone(),
        );
    let (code, text) = go(&["https://site.example.com/w"], &fetcher);
    assert_eq!(code, 0, "{text}");
    let dest = text
        .lines()
        .find_map(|l| l.strip_prefix("[download] Destination: "))
        .expect("Destination line");
    assert!(dest.starts_with("Sunset_Waves-["), "{dest}");
    assert!(dest.ends_with("].mp4"), "{dest}");
    assert_eq!(std::fs::read(dest).unwrap(), media);
    assert!(text.lines().any(|l| l.starts_with("[download] 100% of")));
    assert!(!text.contains("ERROR:"));

    // 2. A refusal: the probe drops the link and yt-dlp's 'not available' is the one ERROR line,
    //    exit 1, nothing left behind (the downloader's own 403 path is in test_download_flow).
    let denied = MockFetcher::new()
        .page(
            "https://site.example.com/w",
            &fixture("generic/og_video.html"),
        )
        .route(
            "https://cdn.example.com/v/sunset.mp4",
            403,
            "text/plain",
            b"no".to_vec(),
        )
        .route(
            "http://cdn.example.com/v/sunset.mp4",
            403,
            "text/plain",
            b"no".to_vec(),
        );
    std::fs::remove_file(dest).unwrap();
    let (code, text) = go(&["https://site.example.com/w"], &denied);
    assert_eq!(code, 1);
    let errors: Vec<&str> = text.lines().filter(|l| l.contains("ERROR:")).collect();
    assert_eq!(errors, ["ERROR: Requested format is not available"]);

    // 3. -a: a direct mp3 URL comes out as a 192k mp3 (needs ffmpeg).
    if let Some(ffmpeg) = find_ffmpeg() {
        let src = dir.join("tone.mp3");
        assert!(std::process::Command::new(ffmpeg)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-b:a",
                "64k"
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        let bytes = std::fs::read(&src).unwrap();
        std::fs::remove_file(&src).unwrap();
        let f = MockFetcher::new().route(
            "https://cdn.example.com/files/My%20Song.mp3",
            200,
            "audio/mpeg",
            bytes,
        );
        let (code, text) = go(&["-a", "https://cdn.example.com/files/My%20Song.mp3"], &f);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("Audio-only download."));
        assert!(text.contains("[ExtractAudio] Destination: "));
        let mp3s: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".mp3"))
            .collect();
        assert_eq!(mp3s.len(), 1, "{mp3s:?}");
    } else {
        eprintln!("skipped -a step: ffmpeg is not installed");
    }
}
