//! `telluride::util` helpers.

use telluride::util::*;

/// Truncation is char-boundary safe.
#[test]
fn test_truncate_for_log_respects_char_boundaries() {
    assert_eq!(truncate_for_log("hello", 10), "hello");
    assert_eq!(truncate_for_log("hello world", 5), "hello...");
    assert_eq!(truncate_for_log("日本語テキスト", 3), "日本語...");
    assert_eq!(truncate_for_log("", 0), "");
}

/// Named and numeric entities decode; broken ones are kept.
#[test]
fn test_html_unescape() {
    assert_eq!(
        html_unescape("a &amp; b &lt;i&gt; &quot;q&quot; &#39;s&#39;"),
        "a & b <i> \"q\" 's'"
    );
    assert_eq!(html_unescape("&#x41;&#66;&nbsp;"), "AB ");
    assert_eq!(html_unescape("fish &chips; &amp"), "fish &chips; &amp");
    assert_eq!(html_unescape("no entities"), "no entities");
}

/// XVideos titles carry `&quest;`: HTML5 punctuation names and the HTML 4 set decode.
#[test]
fn test_html_unescape_named_entities() {
    assert_eq!(
        html_unescape("IS SHE HOT OR WHAT&quest;&quest;&quest; CARWASH MILF"),
        "IS SHE HOT OR WHAT??? CARWASH MILF"
    );
    assert_eq!(
        html_unescape("Wow&excl; 50&percnt; off&colon; a&lpar;b&rpar;&comma;c&period;"),
        "Wow! 50% off: a(b),c."
    );
    assert_eq!(
        html_unescape("caf&eacute; &ndash; na&iuml;ve &hellip; &copy; 2026 &euro;5 &hearts;"),
        "café – naïve … © 2026 €5 ♥"
    );
    assert_eq!(html_unescape("a&nbsp;b&NewLine;c&Tab;d"), "a b\nc\td");
    // Entities are decoded once; unknown names and missing semicolons are left alone.
    assert_eq!(
        html_unescape("&amp;quest; &notanentity; &quest"),
        "&quest; &notanentity; &quest"
    );
    // Invalid numeric references stay as text.
    assert_eq!(
        html_unescape("&#xD800; &#99999999;"),
        "&#xD800; &#99999999;"
    );
    assert_eq!(html_unescape("&#99999999999;"), "&#99999999999;");
}

/// Counts with separators and K/M/B suffixes.
#[test]
fn test_str_to_int() {
    assert_eq!(str_to_int("1,234"), Some(1234));
    assert_eq!(str_to_int("12K"), Some(12_000));
    assert_eq!(str_to_int("1.5M"), Some(1_500_000));
    assert_eq!(str_to_int("2B"), Some(2_000_000_000));
    assert_eq!(str_to_int("abc"), None);
    assert_eq!(str_to_int(""), None);
    assert_eq!(str_to_int("-5"), None);
}

/// Every duration notation yt-dlp sites use.
#[test]
fn test_parse_duration() {
    assert_eq!(parse_duration("90"), Some(90));
    assert_eq!(parse_duration("1:30"), Some(90));
    assert_eq!(parse_duration("01:02:03"), Some(3723));
    assert_eq!(parse_duration("PT1H2M3S"), Some(3723));
    assert_eq!(parse_duration("PT45S"), Some(45));
    assert_eq!(parse_duration("1h2m3s"), Some(3723));
    assert_eq!(parse_duration("28 min"), Some(1680));
    assert_eq!(parse_duration("12 min"), Some(720));
    assert_eq!(parse_duration("1 hour 2 minutes and 3 seconds"), Some(3723));
    assert_eq!(parse_duration("2 days, 1 hr"), Some(176_400));
    assert_eq!(parse_duration("45 sec"), Some(45));
    assert_eq!(parse_duration("5 minutes of fun"), None);
    assert_eq!(parse_duration("nonsense"), None);
    assert_eq!(parse_duration("PT1X"), None);
    assert_eq!(parse_duration(""), None);
    assert_eq!(parse_duration("1:xx"), None);
}

/// Dates collapse to YYYYMMDD.
#[test]
fn test_unified_date() {
    assert_eq!(unified_date("2024-03-09").as_deref(), Some("20240309"));
    assert_eq!(unified_date("20240309").as_deref(), Some("20240309"));
    assert_eq!(
        unified_date("2024/03/09 10:00").as_deref(),
        Some("20240309")
    );
    assert_eq!(
        unified_date("2024-03-09T10:00:00Z").as_deref(),
        Some("20240309")
    );
    assert_eq!(unified_date("March 9"), None);
    assert_eq!(unified_date("2024"), None);
}

/// Whitespace runs collapse.
#[test]
fn test_clean_text() {
    assert_eq!(clean_text("  a \n\t b   c "), "a b c");
}

/// The first pattern that matches wins, preferring capture group 1.
#[test]
fn test_search_regex_first_pattern_and_group() {
    let a = regex::Regex::new(r"id=(\d+)").unwrap();
    let b = regex::Regex::new(r"\d+").unwrap();
    assert_eq!(search_regex(&[&a, &b], "x id=42 y 7"), Some("42"));
    assert_eq!(search_regex(&[&a, &b], "x 7"), Some("7"));
    assert_eq!(search_regex(&[&a], "none"), None);
}

/// `Set-Cookie` lines (newline-joined) become one `Cookie` header value.
#[test]
fn test_cookie_header_from_set_cookie_lines() {
    use telluride::util::cookie_header;
    assert_eq!(cookie_header(""), "");
    assert_eq!(cookie_header("a=1; Path=/\nb=2; HttpOnly\n"), "a=1; b=2");
    // deleted cookies, empty values and nameless fragments are not sent
    assert_eq!(
        cookie_header(
            "keep=1\ngone=deleted; expires=Thu, 01 Jan 1970 00:00:01 GMT\nbad\n=x\nempty="
        ),
        "keep=1"
    );
    // a later Set-Cookie for the same name replaces the earlier value
    assert_eq!(cookie_header("a=1\nb=2\na=3"), "a=3; b=2");
}

#[test]
fn test_par_map_keeps_the_order_of_the_items() {
    let items: Vec<u32> = (0..20).collect();
    let doubled = par_map(&items, |n| n * 2);
    assert_eq!(doubled, (0..20).map(|n| n * 2).collect::<Vec<_>>());
    assert!(par_map(&Vec::<u32>::new(), |n| *n).is_empty());
    assert_eq!(par_map(&[7u32], |n| n + 1), vec![8]);
}

#[test]
fn test_par_map_waits_for_all_at_once_not_one_after_another() {
    let items = [0u8; 6];
    let start = std::time::Instant::now();
    par_map(&items, |_| {
        std::thread::sleep(std::time::Duration::from_millis(200))
    });
    // six sleeps of 200 ms one after another would take 1.2 s
    assert!(
        start.elapsed() < std::time::Duration::from_millis(800),
        "{:?}",
        start.elapsed()
    );
}
