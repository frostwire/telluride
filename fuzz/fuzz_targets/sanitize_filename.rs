#![no_main]
//! Titles and ids come straight from web pages: whatever they hold, the file
//! name must be ASCII, free of path separators and control characters, and
//! trimmed.
use libfuzzer_sys::fuzz_target;
use telluride::download::filename::{output_filename, prepend_extension, sanitize_filename};

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    let clean = sanitize_filename(&s);
    assert_eq!(clean.is_empty(), s.is_empty());
    assert!(clean.is_ascii());
    assert!(!clean.contains(['/', '\\', ' ', '\0', '\n', '\r']));
    let (title, rest) = s.split_once('\n').unwrap_or((&s, ""));
    let (id, ext) = rest.split_once('\n').unwrap_or((rest, "mp4"));
    let name = output_filename(title, id, ext);
    let name = prepend_extension(&name, &s);
    assert!(name.is_ascii());
    assert!(!name.contains(['/', '\\', ':', '\0']));
    assert!(!name.is_empty());
});
