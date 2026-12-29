//! `telluride::url`: parsing, joining, percent coding.

use telluride::url::{form_decode, percent_decode, percent_encode, Url};

/// A full URL splits into every component and prints back unchanged.
#[test]
fn test_parse_all_components_and_display_roundtrip() {
    let u = Url::parse("HTTPS://User:pw@Example.COM:8443/a/b.mp4?x=1&y=two#frag").unwrap();
    assert_eq!(u.scheme, "https");
    assert_eq!(u.host, "example.com");
    assert_eq!(u.port, Some(8443));
    assert_eq!(u.path, "/a/b.mp4");
    assert_eq!(u.query.as_deref(), Some("x=1&y=two"));
    assert_eq!(u.fragment.as_deref(), Some("frag"));
    assert_eq!(
        u.to_string(),
        "https://example.com:8443/a/b.mp4?x=1&y=two#frag"
    );
}

/// A bare host gets the root path.
#[test]
fn test_parse_bare_host_has_root_path() {
    assert_eq!(Url::parse("http://example.com").unwrap().path, "/");
}

/// IPv6 literals keep brackets and accept a port.
#[test]
fn test_parse_ipv6_host_with_port() {
    let u = Url::parse("http://[::1]:8080/x").unwrap();
    assert_eq!(u.host, "[::1]");
    assert_eq!(u.port, Some(8080));
}

/// Inputs that are not absolute URLs are rejected, never panic.
#[test]
fn test_parse_rejects_garbage() {
    for bad in [
        "",
        "example.com/path",
        "://x",
        "http://",
        "http://:80/",
        "1http://x/",
        "http://h:notaport/",
        "http://h:+80/",
        "http://[::1]:+80/",
        "http://[::1/",
    ] {
        assert!(Url::parse(bad).is_err(), "{bad:?} should be rejected");
    }
}

/// `host_is` matches the domain and its subdomains but not look-alikes.
#[test]
fn test_host_is_matches_subdomains_only() {
    let u = Url::parse("https://m.youtube.com/watch").unwrap();
    assert!(u.host_is("youtube.com"));
    assert!(!Url::parse("https://notyoutube.com/")
        .unwrap()
        .host_is("youtube.com"));
    assert!(Url::parse("https://youtube.com/")
        .unwrap()
        .host_is("youtube.com"));
    assert_eq!(
        Url::parse("https://www.example.com/").unwrap().bare_host(),
        "example.com"
    );
}

/// Query parameters are decoded and found by name.
#[test]
fn test_query_params_decoded() {
    let u = Url::parse("https://x.com/w?v=abc%20d&list=PL1&empty=&flag").unwrap();
    assert_eq!(u.query_param("v").as_deref(), Some("abc d"));
    assert_eq!(u.query_param("list").as_deref(), Some("PL1"));
    assert_eq!(u.query_param("empty").as_deref(), Some(""));
    assert_eq!(u.query_param("flag").as_deref(), Some(""));
    assert_eq!(u.query_param("nope"), None);
}

/// RFC 3986 reference resolution cases.
#[test]
fn test_join_resolves_relative_references() {
    let base = Url::parse("https://example.com/a/b/c.html?q=1#f").unwrap();
    let cases = [
        ("d.mp4", "https://example.com/a/b/d.mp4"),
        ("../d.mp4", "https://example.com/a/d.mp4"),
        ("../../../../d.mp4", "https://example.com/d.mp4"),
        ("/root.mp4", "https://example.com/root.mp4"),
        ("//cdn.example.org/x.mp4", "https://cdn.example.org/x.mp4"),
        ("?z=9", "https://example.com/a/b/c.html?z=9"),
        ("./e/./f.mp4?k=v#g", "https://example.com/a/b/e/f.mp4?k=v#g"),
        ("http://other.net/p", "http://other.net/p"),
    ];
    for (reference, want) in cases {
        assert_eq!(
            base.join(reference).unwrap().to_string(),
            want,
            "join {reference:?}"
        );
    }
}

/// Percent decoding keeps invalid escapes and survives truncation.
#[test]
fn test_percent_decode_edge_cases() {
    assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
    assert_eq!(percent_decode("100%"), "100%");
    assert_eq!(percent_decode("%zz%4"), "%zz%4");
    assert_eq!(percent_decode("%E2%82%AC"), "€");
    assert_eq!(percent_decode("%FF"), "\u{FFFD}");
    assert_eq!(form_decode("a+b%2Bc"), "a b+c");
}

/// Encoding then decoding returns the original text.
#[test]
fn test_percent_encode_roundtrip() {
    for s in ["hello world", "a/b?c=d&e", "日本語", "~-._ok"] {
        assert_eq!(percent_decode(&percent_encode(s)), s);
    }
    assert_eq!(percent_encode("a b"), "a%20b");
}

/// The last path segment is decoded and ignores trailing slashes.
#[test]
fn test_last_segment() {
    assert_eq!(
        Url::parse("https://x.com/a/b%20c/")
            .unwrap()
            .last_segment()
            .as_deref(),
        Some("b c")
    );
    assert_eq!(Url::parse("https://x.com/").unwrap().last_segment(), None);
}

#[test]
fn test_at_uris_keep_a_did_as_their_host_instead_of_reading_a_port() {
    let u = Url::parse("at://did:plc:abc123/app.bsky.feed.post/3kxyz").unwrap();
    assert_eq!(u.scheme, "at");
    assert_eq!(u.host, "did:plc:abc123");
    assert_eq!(u.port, None);
    assert_eq!(u.path, "/app.bsky.feed.post/3kxyz");
    assert_eq!(
        Url::parse("at://did:web:example.org/x").unwrap().host,
        "did:web:example.org"
    );
    // The relaxation is for `at` only: an http host with letters after a colon is still bad.
    assert!(Url::parse("https://did:plc:abc/x").is_err());
    assert!(Url::parse("at:///no-authority").is_err());
}
