//! Files below a root; cap-std blocks escapes, including through symlinks.

use std::fs::File;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use super::{Body, MediaInput, Meta};
use crate::error::{Error, Result};

pub struct Local {
    root: Arc<Dir>,
}

fn base36(mut n: u128) -> String {
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(D[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

impl Local {
    pub fn new(dir: &str) -> Result<Local> {
        let root = Dir::open_ambient_dir(dir, ambient_authority())
            .map_err(|e| Error::Internal(format!("open local source {dir:?}: {e}")))?;
        Ok(Local {
            root: Arc::new(root),
        })
    }

    async fn open_file(&self, p: &str) -> Result<(File, std::fs::Metadata)> {
        let root = self.root.clone();
        let p = p.to_owned();
        tokio::task::spawn_blocking(move || {
            // Escapes and missing files both read as not found.
            let f = root.open(&p).map_err(|_| Error::NotFound)?.into_std();
            let st = f.metadata().map_err(|_| Error::NotFound)?;
            if st.is_dir() {
                return Err(Error::NotFound);
            }
            Ok((f, st))
        })
        .await
        .map_err(Error::internal)?
    }

    pub async fn open(&self, p: &str) -> Result<(Body, Meta)> {
        let (f, st) = self.open_file(p).await?;
        let mtime = st.modified().ok();
        let nanos = mtime
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let meta = Meta {
            size: Some(st.len()),
            etag: format!("{}-{}", base36(nanos), base36(st.len() as u128)),
            last_modified: mtime,
            header: Default::default(),
        };
        Ok((Body::File(tokio::fs::File::from_std(f)), meta))
    }

    pub async fn media(&self, p: &str) -> Result<MediaInput> {
        Ok(MediaInput::File(self.open_file(p).await?.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{Request, Source, read_all};
    use bytes::Bytes;

    #[tokio::test]
    async fn cannot_escape_root() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("site");
        std::fs::create_dir_all(root.join("img")).unwrap();
        std::fs::write(root.join("img/ok.jpg"), "inside").unwrap();
        std::fs::write(base.path().join("secret.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(base.path().join("secret.txt"), root.join("img/link.jpg"))
            .unwrap();
        std::os::unix::fs::symlink(base.path(), root.join("up")).unwrap();

        let s = Source::Local(Local::new(root.to_str().unwrap()).unwrap());
        let req = |p: &str| Request {
            path: p.into(),
            ..Default::default()
        };
        let (mut body, meta) = s.open(&req("img/ok.jpg")).await.unwrap();
        assert_eq!(
            read_all(&mut body, Bytes::new(), meta.size, 0)
                .await
                .unwrap(),
            b"inside"
        );
        assert!(!meta.etag.is_empty());
        for p in ["img/link.jpg", "up/secret.txt", "img"] {
            assert!(
                matches!(s.open(&req(p)).await, Err(Error::NotFound)),
                "{p} escaped the root or opened a directory"
            );
        }
    }
}
