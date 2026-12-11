//! Errors that decide the HTTP status of a request.

use crate::urlopts;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("invalid signature")]
    BadSignature,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid source path")]
    InvalidPath,
    #[error("source file not found")]
    NotFound,
    #[error("URL expired")]
    Expired,
    #[error("source file too large")]
    TooLarge,
    #[error("unsupported source format")]
    Unsupported,
    #[error("source exceeds limits: {0}")]
    SourceLimit(String),
    #[error("cannot decode source image: {0}")]
    BadSource(String),
    #[error("too many requests")]
    QueueFull,
    #[error("processing timeout")]
    Timeout,
    #[error("client closed request")]
    Canceled,
    #[error("source address is in a private network")]
    PrivateNetwork,
    #[error("origin redirected to a different host or scheme")]
    CrossOriginRedirect,
    #[error("{0}")]
    Internal(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn internal(e: impl std::fmt::Display) -> Self {
        Error::Internal(e.to_string())
    }
}

impl From<urlopts::Error> for Error {
    fn from(e: urlopts::Error) -> Self {
        match e {
            urlopts::Error::InvalidUrl(m) => Error::InvalidUrl(m),
            urlopts::Error::BadSignature => Error::BadSignature,
            urlopts::Error::Decrypt => Error::InvalidUrl("cannot decrypt source path".into()),
        }
    }
}

impl From<crate::vips::Error> for Error {
    fn from(e: crate::vips::Error) -> Self {
        Error::Internal(e.0)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Internal(e.to_string())
    }
}
