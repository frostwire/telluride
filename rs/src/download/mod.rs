//! Downloading. File names, progress lines and format selection so far; the
//! transfer and ffmpeg steps land in the next commit of this branch.

pub mod filename;
pub mod progress;
pub mod select;

use crate::error::{Error, Result};
use crate::extractor::Context;
use crate::model::Info;
use std::io::Write;

/// Downloads the best format of `info` into the current directory, printing
/// `[download] Destination:` and progress lines to `out`.
///
/// # Errors
/// [`Error::Unsupported`] until the downloader lands.
pub fn download<W: Write>(
    _ctx: &Context<'_>,
    _info: &Info,
    _audio_only: bool,
    _out: &mut W,
) -> Result<()> {
    Err(Error::Unsupported(
        "downloading is not implemented yet".into(),
    ))
}
