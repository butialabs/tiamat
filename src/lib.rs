//! Tiamat: multi-site, on-the-fly image processor on libvips.

pub mod app;
pub mod cache;
pub mod config;
pub mod ctx;
pub mod error;
pub mod handler;
pub mod imagetype;
pub mod json;
pub mod log;
pub mod media;
pub mod process;
pub mod provenance;
pub mod security;
pub mod server;
pub mod smart;
pub mod source;
pub mod tenant;
pub mod urlopts;
pub mod vips;
pub mod webui;

/// Part of every cache key and ETag; set from the git tag on release (TIAMAT_VERSION at build time).
pub const VERSION: &str = match option_env!("TIAMAT_VERSION") {
    Some(v) => v,
    None => "dev",
};
