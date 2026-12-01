//! `telluride::Error` rendering: the text after `ERROR: ` is what users see.

use telluride::Error;

/// Every variant renders a useful, single-line message.
#[test]
fn test_display_of_every_variant() {
    let cases: Vec<(Error, &str)> = vec![
        (Error::Usage("bad flag".into()), "bad flag"),
        (
            Error::InvalidUrl("nope".into()),
            "'nope' is not a valid URL",
        ),
        (
            Error::Network("timed out".into()),
            "Unable to download webpage: timed out",
        ),
        (
            Error::Http {
                status: 403,
                url: "https://x/".into(),
            },
            "HTTP Error 403: https://x/",
        ),
        (
            Error::Parse("no player".into()),
            "Unable to parse: no player",
        ),
        (
            Error::Unsupported("https://x/".into()),
            "Unsupported URL: https://x/",
        ),
        (
            Error::extractor("Youtube", "Video unavailable"),
            "[Youtube] Video unavailable",
        ),
        (Error::Io("disk full".into()), "I/O error: disk full"),
        (
            Error::Download("unable to download video data: HTTP Error 403: Forbidden".into()),
            "unable to download video data: HTTP Error 403: Forbidden",
        ),
        (
            Error::Postprocessing("ffmpeg failed".into()),
            "Postprocessing: ffmpeg failed",
        ),
        (
            Error::Js("out of memory".into()),
            "JavaScript engine error: out of memory",
        ),
    ];
    for (err, want) in cases {
        let text = err.to_string();
        assert_eq!(text, want);
        assert!(!text.contains('\n'));
    }
}

/// Conversions keep the cause text.
#[test]
fn test_from_conversions() {
    let io = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
    assert_eq!(Error::from(io), Error::Io("gone".into()));
    let json = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
    assert!(matches!(Error::from(json), Error::Parse(m) if m.starts_with("invalid JSON")));
}

/// It is a std error, so `?` and `Box<dyn Error>` work for callers.
#[test]
fn test_is_std_error() {
    let boxed: Box<dyn std::error::Error> = Box::new(Error::Usage("x".into()));
    assert_eq!(boxed.to_string(), "x");
}
