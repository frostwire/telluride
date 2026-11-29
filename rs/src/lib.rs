//! Telluride: FrostWire's video and audio extractor.
//!
//! The binary (`src/main.rs`) is a thin shell over [`app::run`]. Extractors
//! live in [`extractor`]; everything that touches the network goes through
//! [`http::Fetcher`] so it can be tested against recorded fixtures.

pub mod api;
pub mod app;
pub mod cli;
pub mod download;
pub mod error;
pub mod extractor;
pub mod formats;
pub mod html;
pub mod http;
#[cfg(feature = "android")]
pub mod jni;
#[cfg(feature = "js")]
pub mod js;
pub mod model;
pub mod normalize;
pub mod scrape;
pub mod url;
pub mod util;

pub use error::{Error, Result};
