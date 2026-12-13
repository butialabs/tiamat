//! Parses processing URLs, verifies signatures and decrypts paths.

mod options;
mod origin;
mod parser;
mod signature;

pub use options::*;
pub use origin::Origin;
pub use parser::*;
pub use signature::*;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("invalid signature")]
    BadSignature,
    #[error("cannot decrypt source path")]
    Decrypt,
}

pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::InvalidUrl(msg.into())
}

/// Percent-decodes a URL path segment ('+' stays).
pub fn path_unescape(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.to_owned());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3)?;
            let v = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
