//! Command line parsing: four flags and one URL.
//!
//! Mirrors `argparse` with `parse_known_args()` in telluride.py: unknown
//! options are ignored, the first positional argument is the URL, and short
//! flags can be combined (`-am`).

/// Parsed command line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    /// `-a` / `--audio-only`: keep only an mp3 (needs ffmpeg).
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
    /// The page URL.
    pub page_url: Option<String>,
}

/// Parses `argv` without the program name.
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

/// The `--help` text.
pub const HELP: &str = "\
usage: telluride [-h] [--audio-only] [--meta-only] [--playlist] [--no-check-certificate] [page_url]

positional arguments:
  page_url          The URL of the page that hosts the video you need to backup locally

options:
  -h, --help        show this help message and exit
  --audio-only, -a  Downloads the video and keeps only a separate audio file usually a .mp3.
                    (requires ffmpeg installed in the system)
  --meta-only, -m   Prints a JSON dictionary with all the metadata available on the video file
                    found in the page_url. Does not download the video file
  --playlist, -p    Extracts playlist/channel entries (up to 50) as JSON without downloading
  --no-check-certificate
                    Do not verify TLS certificates (insecure; only behind a TLS-inspecting proxy)
";
