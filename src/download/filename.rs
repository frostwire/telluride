//! Output file names, byte-for-byte what yt-dlp produces with the options
//! `telluride.py` uses (`restrictfilenames=True`, `trim_file_name=200`).
//!
//! Ported from `yt_dlp/utils/_utils.py::sanitize_filename` (restricted mode,
//! `is_id=NO_DEFAULT`) and yt-dlp's `_prepare_filename`; cross-checked
//! against Python over `tests/fixtures/download/sanitize.tsv`.
//!
//! The names matter beyond looks: FrostWire reads the `Destination:` line and
//! finds the file on disk by it, so a single differing character would make a
//! finished download unfindable.
//!
//! # Sanitizing rules (restricted mode)
//!
//! 1. NFKC-normalise (full-width and compatibility characters become plain).
//! 2. `12:30:05` style timestamps keep their digits, colons become `_`.
//! 3. Latin letters with diacritics are transliterated (`é` to `e`, `Æ` to
//!    `AE`, `ß` to `ss`).
//! 4. `?`, `"` and control characters vanish; `:` becomes `_-`; `\ / | * < >`
//!    become `_`; spaces, quotes, brackets, punctuation and every non-ASCII
//!    character become `_` (non-ASCII control, format and combining marks
//!    vanish instead).
//! 5. Runs of the same substitution collapse, and `_`, `-` and spaces are
//!    stripped from both ends where a substitution touches them.
//! 6. An empty result is `_`; an empty *field* (title, id) renders as `NA`.
//! 7. The stem is trimmed to [`TRIM_FILE_NAME`] characters, keeping the
//!    extension.
//!
//! The result never contains a path separator, so it cannot escape the
//! download directory.
//!
//! ```
//! use telluride::download::filename::{output_filename, sanitize_filename};
//! assert_eq!(sanitize_filename("Café déjà vu: part 2"), "Cafe_deja_vu_-_part_2");
//! assert_eq!(output_filename("My Video", "x1", "mp4"), "My_Video-[x1].mp4");
//! assert_eq!(output_filename("", "", "mp4"), "NA-[NA].mp4");
//! ```

use unicode_normalization::char::{is_combining_mark, is_public_assigned};
use unicode_normalization::UnicodeNormalization;

/// `trim_file_name` of `base_ydl_opts`: the stem is cut to this many
/// characters, so the whole name stays under common 255-byte filesystem
/// limits.
pub const TRIM_FILE_NAME: usize = 200;

/// Unicode `Cf` (format) ranges as of Unicode 16: the one category the
/// normalization crate cannot answer. Generated from Python's `unicodedata`.
const FORMAT_RANGES: &[(u32, u32)] = &[
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x890, 0x891),
    (0x8E2, 0x8E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

/// Python's `unicodedata.category(c)[0] in 'CM'`: control, format, unassigned,
/// private-use, or a combining mark.
fn is_other_or_mark(c: char) -> bool {
    let cp = c as u32;
    c.is_control()
        || is_combining_mark(c)
        || !is_public_assigned(c)
        || FORMAT_RANGES
            .iter()
            .any(|&(lo, hi)| (lo..=hi).contains(&cp))
}

/// yt-dlp's `ACCENT_CHARS`: Latin letters with diacritics to ASCII.
/// `None` for any other character.
fn accent(c: char) -> Option<&'static str> {
    Some(match c {
        'Â' | 'Ã' | 'Ä' | 'À' | 'Á' | 'Å' => "A",
        'Æ' => "AE",
        'Ç' => "C",
        'È' | 'É' | 'Ê' | 'Ë' => "E",
        'Ì' | 'Í' | 'Î' | 'Ï' => "I",
        'Ð' => "D",
        'Ñ' => "N",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ő' | 'Ø' => "O",
        'Œ' => "OE",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ű' => "U",
        'Ý' => "Y",
        'Þ' => "TH",
        'ß' => "ss",
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => "a",
        'æ' => "ae",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ð' => "d",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ő' | 'ø' => "o",
        'œ' => "oe",
        'ù' | 'ú' | 'û' | 'ü' | 'ű' => "u",
        'ý' | 'ÿ' => "y",
        'þ' => "th",
        _ => return None,
    })
}

/// Python's `\0X` substitute-character pairs are modelled as [`Tok::Mark`]:
/// they are collapsed and stripped at the ends, then the `\0` is dropped and
/// the `X` stays.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Lit(char),
    Mark(char),
}

/// `re.sub(r'[0-9]+(?::[0-9]+)+', lambda m: m.group(0).replace(':', '_'), s)`.
fn replace_timestamp_colons(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        let mut end = j;
        let mut colons = Vec::new();
        while end + 1 < chars.len() && chars[end] == ':' && chars[end + 1].is_ascii_digit() {
            colons.push(end);
            end += 1;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
        }
        for (k, ch) in chars.iter().enumerate().take(end).skip(i) {
            out.push(if colons.contains(&k) { '_' } else { *ch });
        }
        i = end;
    }
    out
}

/// `replace_insane` for restricted mode, appending to `toks`. Characters that
/// vanish (`?`, quotes, controls) append nothing; `Mark`s are substitutes the
/// later tidy pass may collapse or strip.
fn replace_insane(c: char, toks: &mut Vec<Tok>) {
    if let Some(a) = accent(c) {
        toks.extend(a.chars().map(Tok::Lit));
    } else if c == '?' || (c as u32) < 32 || c as u32 == 127 || c == '"' {
    } else if c == ':' {
        toks.push(Tok::Mark('_'));
        toks.push(Tok::Mark('-'));
    } else if "\\/|*<>".contains(c) {
        toks.push(Tok::Mark('_'));
    } else if "!&'()[]{}$;`^,#".contains(c) || c.is_whitespace() || c as u32 > 127 {
        if !is_other_or_mark(c) {
            toks.push(Tok::Mark('_'));
        }
    } else {
        toks.push(Tok::Lit(c));
    }
}

/// Is this token part of yt-dlp's `STRIP_RE = (?:\0.|[ _-])*`?
fn is_strippable(t: Tok) -> bool {
    matches!(t, Tok::Mark(_) | Tok::Lit(' ' | '_' | '-'))
}

/// Collapses runs of the same substitute pair and strips them from both ends
/// (yt-dlp's `STRIP_RE`), so `"-- a --"` does not become `"_a_"`.
fn tidy_marks(toks: Vec<Tok>) -> Vec<Tok> {
    let mut collapsed: Vec<Tok> = Vec::with_capacity(toks.len());
    for t in toks {
        if matches!(t, Tok::Mark(_)) && collapsed.last() == Some(&t) {
            continue;
        }
        collapsed.push(t);
    }
    let start = match collapsed.first() {
        Some(Tok::Mark(_)) => collapsed.iter().take_while(|t| is_strippable(**t)).count(),
        _ => 0,
    };
    let mut rest = &collapsed[start..];
    if matches!(rest.last(), Some(Tok::Mark(_))) {
        let run = rest.iter().rev().take_while(|t| is_strippable(**t)).count();
        rest = &rest[..rest.len() - run];
    }
    rest.to_vec()
}

/// `sanitize_filename(s, restricted=True)` as yt-dlp calls it for every
/// template field: ASCII only, no spaces, never a path separator.
///
/// An empty input gives an empty string; an input that sanitizes away
/// entirely gives `_`. See the module docs for the rules.
///
/// ```
/// use telluride::download::filename::sanitize_filename;
/// assert_eq!(sanitize_filename("a/b\\c"), "a_b_c");
/// assert_eq!(sanitize_filename("What?"), "What");
/// assert_eq!(sanitize_filename("12:30:05 news"), "12_30_05_news");
/// assert_eq!(sanitize_filename(""), "");
/// ```
pub fn sanitize_filename(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let normalized: String = s.nfkc().collect();
    let text = replace_timestamp_colons(&normalized);
    let mut toks = Vec::with_capacity(text.len());
    for c in text.chars() {
        replace_insane(c, &mut toks);
    }
    let out: String = tidy_marks(toks)
        .into_iter()
        .map(|t| match t {
            Tok::Lit(c) | Tok::Mark(c) => c,
        })
        .collect();
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

/// A template field: empty values render as `NA` (yt-dlp's placeholder for a
/// missing field), others are sanitized.
fn field(value: &str) -> String {
    if value.is_empty() {
        "NA".to_string()
    } else {
        sanitize_filename(value)
    }
}

/// `no_ext, *ext = filename.rsplit('.', 2); join_nonempty(no_ext[:n], *ext, '.')`.
fn trim_file_name(filename: &str, max_chars: usize) -> String {
    let mut parts: Vec<&str> = filename.rsplitn(3, '.').collect();
    parts.reverse();
    let (head, tail) = parts.split_first().map_or(("", &[][..]), |(h, t)| (*h, t));
    let cut: String = head.chars().take(max_chars).collect();
    std::iter::once(cut.as_str())
        .chain(tail.iter().copied())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}

/// The file name yt-dlp's `prepare_filename` yields for these fields. Under
/// `restrictfilenames` the stock template `%(title)s [%(id)s].%(ext)s` becomes
/// `%(title)s-[%(id)s].%(ext)s` (yt-dlp swaps its spaces for `-`).
///
/// Each field is sanitized separately, then the stem is trimmed to
/// [`TRIM_FILE_NAME`] characters keeping the extension.
///
/// ```
/// use telluride::download::filename::output_filename;
/// assert_eq!(output_filename("Hello: World?", "abc123", "mp4"), "Hello_-_World-[abc123].mp4");
/// ```
pub fn output_filename(title: &str, id: &str, ext: &str) -> String {
    let rendered = format!("{}-[{}].{}", field(title), field(id), field(ext));
    trim_file_name(&rendered, TRIM_FILE_NAME)
}

/// `prepend_extension(filename, "f137")`: `a.mp4` becomes `a.f137.mp4`, the
/// name of one half of a merged download. The tag can contain a remote format
/// id, so sanitize it before insertion.
///
/// ```
/// use telluride::download::filename::prepend_extension;
/// assert_eq!(prepend_extension("a.mp4", "f137"), "a.f137.mp4");
/// assert_eq!(prepend_extension("noext", "f1"), "noext.f1");
/// ```
pub fn prepend_extension(filename: &str, tag: &str) -> String {
    let tag = sanitize_filename(tag);
    match filename.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}.{tag}.{ext}"),
        None => format!("{filename}.{tag}"),
    }
}

/// `replace_extension(filename, ext)`: swaps the last extension, or appends
/// one when there is none.
///
/// ```
/// use telluride::download::filename::replace_extension;
/// assert_eq!(replace_extension("a.b.webm", "mp3"), "a.b.mp3");
/// assert_eq!(replace_extension("a", "mp3"), "a.mp3");
/// ```
pub fn replace_extension(filename: &str, ext: &str) -> String {
    match filename.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.{ext}"),
        None => format!("{filename}.{ext}"),
    }
}
