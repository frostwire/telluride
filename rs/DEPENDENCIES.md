# Dependencies beyond the defaults

Anything not in `skills/rust-engineering/SKILL.md`'s allow-list is justified here
with its size cost.

## unicode-normalization 0.1 (no default features)

Why: yt-dlp's `sanitize_filename(restricted=True)` starts with
`unicodedata.normalize('NFKC', s)` and then keeps ASCII only, so
fullwidth letters, ligatures, `™`, `①`, `…` and combining sequences must be
folded exactly as Python folds them or output file names differ
(`Ａｂｃ ™` -> `Abc_TM`). std has no normalization. Hand-writing the NFKC tables
would be thousands of lines of generated data; this crate is pure Rust, has no
unsafe in the API we use and depends only on `tinyvec`. It also supplies the
`General_Category` answers (`Mark`, assigned/unassigned) that restricted mode
needs. Only `Cf` (21 ranges) is embedded in `download/filename.rs`.

Size: `cargo build --release` (opt-level s, lto fat, stripped) grows from
2,128,976 to 2,277,616 bytes: +148,640 bytes (about 145 KiB, 7%), almost all of
it the NFKC decomposition/composition tables. `cargo bloat` is not installed
here, so this is the measured before/after of the binary, not a per-crate figure.

Known drift: the crate follows a newer Unicode than CPython 3.14 (16.0), so
characters assigned after that are treated as assigned. The cross-check corpus
therefore avoids code points that are unassigned in Python's Unicode.

## aes / cbc (planned)

For HLS AES-128 segments once `formats::m3u8` lands; not added yet.
