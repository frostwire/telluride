#![no_main]
//! Parse, print, re-parse and join: none may panic, and a printed URL must
//! parse back to itself.
use libfuzzer_sys::fuzz_target;
use telluride::url::{form_decode, percent_decode, percent_encode, Url};

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let (a, b) = s.split_once('\n').unwrap_or((s, ""));
    if let Ok(u) = Url::parse(a) {
        let printed = u.to_string();
        let again = Url::parse(&printed).expect("a printed URL must parse");
        assert_eq!(again, u);
        let _ = u.join(b);
        let _ = u.query_pairs();
        let _ = u.last_segment();
        let _ = u.host_is("youtube.com");
    }
    let _ = percent_decode(s);
    let _ = form_decode(s);
    assert_eq!(percent_decode(&percent_encode(s)), s);
});
