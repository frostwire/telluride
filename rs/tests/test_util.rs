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
