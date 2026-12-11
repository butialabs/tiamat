//! Fetches originals; a request carries only a relative path.

mod http;
mod local;
pub(crate) mod s3;

use std::fs::File;
use std::time::SystemTime;

use ::http::HeaderMap;
use bytes::{Bytes, BytesMut};

pub use self::http::{Http, is_private};
pub use local::Local;
pub use s3::{S3, s3_client};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default)]
pub struct Meta {
    /// None when unknown.
    pub size: Option<u64>,
    pub etag: String,
    pub last_modified: Option<SystemTime>,
    /// Origin response headers (http/s3), for pass-through.
    pub header: HeaderMap,
}

/// What the origin may need besides the path.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// Cleaned relative path, no leading slash.
    pub path: String,
    /// Headers to send to the origin (http only).
    pub header: HeaderMap,
}

/// A stream of the object.
pub enum Body {
    File(tokio::fs::File),
    Http(reqwest::Response),
    S3(aws_sdk_s3::primitives::ByteStream),
    Bytes(Option<Bytes>),
}

impl Body {
    /// The next chunk; None at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        match self {
            Body::File(f) => {
                use tokio::io::AsyncReadExt;
                let mut buf = BytesMut::with_capacity(256 << 10);
                let n = f.read_buf(&mut buf).await?;
                Ok((n > 0).then(|| buf.freeze()))
            }
            Body::Http(r) => r.chunk().await.map_err(http::map_err),
            Body::S3(s) => s
                .try_next()
                .await
                .map_err(|e| Error::Internal(format!("s3 read: {e}"))),
            Body::Bytes(b) => Ok(b.take()),
        }
    }
}

/// Where a video can be read by ffmpeg.
pub enum MediaInput {
    File(File),
    Url(String),
    /// The caller downloads the object to a temp file.
    None,
}

pub enum Source {
    Local(Local),
    S3(S3),
    Http(Http),
}

impl Source {
    pub async fn open(&self, req: &Request) -> Result<(Body, Meta)> {
        match self {
            Source::Local(s) => s.open(&req.path).await,
            Source::S3(s) => s.open(&req.path).await,
            Source::Http(s) => s.open(req).await,
        }
    }

    /// An open file (local) or a short-lived URL (s3); otherwise callers use a temp file.
    pub async fn media(&self, req: &Request) -> Result<MediaInput> {
        match self {
            Source::Local(s) => s.media(&req.path).await,
            Source::S3(s) => s.media(&req.path).await,
            Source::Http(_) => Ok(MediaInput::None),
        }
    }
}

/// A relative path, rejecting traversal, NUL and backslashes.
pub fn clean_path(p: &str) -> Result<String> {
    if p.is_empty() || p.contains(['\0', '\\']) {
        return Err(Error::InvalidPath);
    }
    if p.split('/').any(|s| s == "..") {
        return Err(Error::InvalidPath);
    }
    let parts: Vec<&str> = p
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if parts.is_empty() {
        return Err(Error::InvalidPath);
    }
    Ok(parts.join("/"))
}

/// Reads the whole body; fails with TooLarge once more than max bytes arrive (max 0 = unlimited).
pub async fn read_all(
    body: &mut Body,
    first: Bytes,
    size: Option<u64>,
    max: u64,
) -> Result<Vec<u8>> {
    if max > 0 && size.is_some_and(|s| s > max) {
        return Err(Error::TooLarge);
    }
    let cap = size.map_or(first.len().max(64 << 10), |s| s as usize + 1);
    let mut out = Vec::with_capacity(cap.min(if max > 0 {
        max as usize + 1
    } else {
        usize::MAX
    }));
    out.extend_from_slice(&first);
    if max > 0 && out.len() as u64 > max {
        return Err(Error::TooLarge);
    }
    while let Some(c) = body.chunk().await? {
        out.extend_from_slice(&c);
        if max > 0 && out.len() as u64 > max {
            return Err(Error::TooLarge);
        }
    }
    Ok(out)
}

/// Reads at least n bytes (or to the end) to sniff the type.
pub async fn peek(body: &mut Body, n: usize) -> Result<Bytes> {
    let mut buf = BytesMut::new();
    while buf.len() < n {
        match body.chunk().await? {
            Some(c) => buf.extend_from_slice(&c),
            None => break,
        }
    }
    Ok(buf.freeze())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_paths() {
        for (input, want) in [
            ("a.jpg", "a.jpg"),
            ("/a/b.jpg", "a/b.jpg"),
            ("a//b/./c.jpg", "a/b/c.jpg"),
            ("dir/café 1.png", "dir/café 1.png"),
        ] {
            assert_eq!(clean_path(input).unwrap(), want, "{input}");
        }
        for bad in ["", "../a.jpg", "a/../../b", "a\\..\\b", "a\0.jpg", "/", "."] {
            assert_eq!(clean_path(bad), Err(Error::InvalidPath), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn read_limits() {
        let body = |s: &'static str| Body::Bytes(Some(Bytes::from_static(s.as_bytes())));
        assert!(
            read_all(&mut body("12345"), Bytes::new(), None, 5)
                .await
                .is_ok()
        );
        assert_eq!(
            read_all(&mut body("123456"), Bytes::new(), None, 5).await,
            Err(Error::TooLarge)
        );
        assert_eq!(
            read_all(&mut body("123"), Bytes::new(), Some(100), 5).await,
            Err(Error::TooLarge)
        );
        let mut b = body("abcdef");
        let head = peek(&mut b, 3).await.unwrap();
        assert_eq!(read_all(&mut b, head, None, 0).await.unwrap(), b"abcdef");
    }
}
