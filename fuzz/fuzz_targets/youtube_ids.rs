#![no_main]
//! URL, id, player-id and small-parser handling of the YouTube extractor:
//! none may panic, ids must be what they claim to be.
use libfuzzer_sys::fuzz_target;
use telluride::extractor::youtube::formats::{query_value, set_query_param};
use telluride::extractor::youtube::ids::{
    classify, extract_id, is_playlist_id, player_id, player_variant, signature_timestamp,
    video_id_prefix, Target,
};
use telluride::extractor::youtube::jv::{iso_to_utc_date, parse_count};
use telluride::extractor::youtube::tab::{requested_tab, with_default_tab};
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else { return };
    if let Ok(url) = Url::parse(s) {
        if let Some(Target::Video(id)) = classify(&url) {
            assert_eq!(id.chars().count(), 11);
            assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        }
    }
    let _ = extract_id(s);
    let _ = video_id_prefix(s);
    let _ = is_playlist_id(s);
    let _ = player_id(s);
    let _ = player_variant(s);
    let _ = signature_timestamp(s);
    let _ = with_default_tab(s);
    let _ = requested_tab(s);
    let _ = parse_count(s);
    let _ = iso_to_utc_date(s);
    let (a, b) = s.split_once('\n').unwrap_or((s, ""));
    let _ = query_value(a, b);
    let replaced = set_query_param(a, "n", b);
    if !a.contains('#') && !b.is_empty() {
        assert_eq!(query_value(&replaced, "n").as_deref(), Some(b));
    }
});
