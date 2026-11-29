//! Channels, playlists and searches (`-p`).

use super::ids::Target;
use crate::error::{Error, Result};
use crate::http::Fetcher;
use crate::model::Playlist;

/// Flat listing for a non-video target.
///
/// # Errors
/// See [`Error`].
pub fn extract(_fetcher: &dyn Fetcher, target: &Target, _max: usize) -> Result<Playlist> {
    Err(Error::Unsupported(format!("{target:?}")))
}
