//! Command line parsing: four flags and one URL.
//!
//! Telluride has no `clap` (every dependency costs binary size on Android and
//! in FrostWire's installer), so this is a tiny hand-written parser that
//! mirrors `argparse` with `parse_known_args()` in `telluride.py`, the program
//! FrostWire used to launch:
//!
//! - **unknown options are ignored** (FrostWire passes yt-dlp-era flags we do
//!   not implement; a hard error would break it),
//! - the **first positional argument is the URL**; later ones are ignored,
//! - **short flags combine** (`-am` is `-a -m`),
//! - `--` ends option parsing, `-` alone is a positional.
//!
//! [`parse`] never fails and never panics, whatever `argv` holds (it is a fuzz
//! target, `fuzz/fuzz_targets/cli_parse.rs`).
//!
//! # Examples
//!
//! ```
//! use telluride::cli;
//!
//! let args = cli::parse(["-am", "https://example.com/v"]);
//! assert!(args.audio_only && args.meta_only && !args.playlist);
//! assert_eq!(args.page_url.as_deref(), Some("https://example.com/v"));
//! ```

/// The parsed command line.
///
/// Built by [`parse`]; every flag defaults to `false` and the URL to `None`.
///
/// # Examples
///
/// ```
/// use telluride::cli::Args;
///
/// let args = Args::default();
/// assert!(!args.help && args.page_url.is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    /// `-a` / `--audio-only`: keep only the audio, saved as it is (mp3 copied through, AAC as .m4a,
    /// Opus as .webm; never transcoded, so the extension is not always .mp3).
    pub audio_only: bool,
    /// `-m` / `--meta-only`: print metadata JSON, download nothing.
    pub meta_only: bool,
    /// `-p` / `--playlist`: print up to 50 playlist entries as JSON.
    pub playlist: bool,
    /// `-h` / `--help`.
    pub help: bool,
    /// `--no-check-certificate`: skip TLS certificate verification (off by default; the
    /// Python build always skipped it, which is unsafe: opt in only behind a TLS-inspecting proxy).
    pub no_check_certificate: bool,
    /// The page URL: the first positional argument, verbatim (not validated here).
    pub page_url: Option<String>,
}

/// Parses `argv` (the arguments **without** the program name).
///
/// Accepts anything iterable of string-likes, so both `std::env::args().skip(1)`
/// and a `&[&str]` work. Unknown options are skipped silently.
///
/// # Examples
///
/// ```
/// use telluride::cli::parse;
///
/// // Unknown options are ignored; the first positional is the URL.
/// let a = parse(["--format", "best", "--meta-only", "-x"]);
/// assert!(a.meta_only);
/// assert_eq!(a.page_url.as_deref(), Some("best")); // yt-dlp-style values look like positionals
///
/// // After `--` everything is positional, even things that look like flags.
/// let b = parse(["--", "-weird-url"]);
/// assert_eq!(b.page_url.as_deref(), Some("-weird-url"));
///
/// assert!(parse(["--no-check-certificate"]).no_check_certificate);
/// ```
pub fn parse<I, S>(argv: I) -> Args
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = Args::default();
    let mut only_positionals = false;
    for raw in argv {
        let a = raw.as_ref();
        if only_positionals || !a.starts_with('-') || a == "-" {
            if args.page_url.is_none() {
                args.page_url = Some(a.to_string());
            }
            continue;
        }
        if a == "--" {
            only_positionals = true;
            continue;
        }
        match a {
            "--audio-only" => args.audio_only = true,
            "--meta-only" => args.meta_only = true,
            "--playlist" => args.playlist = true,
            "--help" => args.help = true,
            "--no-check-certificate" => args.no_check_certificate = true,
            _ if a.starts_with("--") => {}
            _ => {
                for c in a[1..].chars() {
                    match c {
                        'a' => args.audio_only = true,
                        'm' => args.meta_only = true,
                        'p' => args.playlist = true,
                        'h' => args.help = true,
                        _ => {}
                    }
                }
            }
        }
    }
    args
}

/// The `--help` text, printed by `telluride --help` (and `-h`).
///
/// It is word for word the `argparse` help of the Python program, so
/// scripts that grep it keep working, followed by how to support development.
///
/// # Examples
///
/// ```
/// assert!(telluride::cli::HELP.starts_with("usage: telluride"));
/// assert!(telluride::cli::HELP.contains("--meta-only"));
/// ```
pub const HELP: &str = "\
usage: telluride [-h] [--audio-only] [--meta-only] [--playlist] [--no-check-certificate] [page_url]

positional arguments:
  page_url          The URL of the page that hosts the video you need to backup locally

options:
  -h, --help        show this help message and exit
  --audio-only, -a  Downloads only the audio, saved as it is: .mp3 stays .mp3, AAC is .m4a, Opus is
                    .webm or .opus (nothing is re-encoded, so the extension is not always .mp3)
  --meta-only, -m   Prints a JSON dictionary with all the metadata available on the video file
                    found in the page_url. Does not download the video file
  --playlist, -p    Extracts playlist/channel entries (up to 50) as JSON without downloading
  --no-check-certificate
                    Do not verify TLS certificates (insecure; only behind a TLS-inspecting proxy)

Support development: https://www.frostwire.com/give
";
