//! The optional result cache behind the CDN.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::ByteStream;

use crate::config;
use crate::imagetype::Type;
use crate::log;
use crate::source::s3::prefix_of;
use crate::source::s3_client;

#[derive(Debug, Clone)]
pub struct Entry {
    pub data: Vec<u8>,
    pub kind: Type,
}

pub enum Cache {
    Disk(Arc<Disk>),
    S3(S3),
}

impl Cache {
    pub async fn new(c: &config::Cache) -> Result<Option<Cache>, String> {
        Ok(match c.kind.as_str() {
            "disk" => Some(Cache::Disk(Disk::new(&c.dir, c.max_size.0, c.ttl.d())?)),
            "s3" => Some(Cache::S3(S3 {
                client: s3_client(&c.s3).await,
                bucket: c.s3.bucket.clone(),
                prefix: prefix_of(&c.s3.prefix),
                ttl: c.ttl.d(),
            })),
            _ => None,
        })
    }

    pub async fn get(&self, key: &str) -> Option<Entry> {
        match self {
            Cache::Disk(d) => {
                let d = d.clone();
                let key = key.to_owned();
                tokio::task::spawn_blocking(move || d.get(&key))
                    .await
                    .ok()
                    .flatten()
            }
            Cache::S3(s) => s.get(key).await,
        }
    }

    pub async fn put(&self, key: &str, e: Entry) {
        match self {
            Cache::Disk(d) => {
                let d = d.clone();
                let key = key.to_owned();
                let _ = tokio::task::spawn_blocking(move || d.put(&key, &e)).await;
            }
            Cache::S3(s) => s.put(key, e).await,
        }
    }
}

/// Results as <dir>/ab/cd/<key>.<ext>, evicting least recently used files above max_size.
pub struct Disk {
    dir: PathBuf,

    ttl: Duration,
    janitor: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Disk {
    fn drop(&mut self) {
        if let Some(j) = &self.janitor {
            j.abort();
        }
    }
}

impl Disk {
    pub fn new(dir: &str, max_size: i64, ttl: Duration) -> Result<Arc<Disk>, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("cache dir {dir}: {e}"))?;
        let base = Disk {
            dir: dir.into(),
            ttl,
            janitor: None,
        };
        if max_size <= 0 || tokio::runtime::Handle::try_current().is_err() {
            return Ok(Arc::new(base));
        }
        // The janitor holds only the path and limits, so dropping the cache stops it.
        let (dir, max) = (base.dir.clone(), max_size);
        let janitor = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let d = dir.clone();
                let _ = tokio::task::spawn_blocking(move || cleanup(&d, max)).await;
            }
        });
        let mut base = base;
        base.janitor = Some(janitor);
        Ok(Arc::new(base))
    }

    fn base(&self, key: &str) -> PathBuf {
        self.dir.join(&key[0..2]).join(&key[2..4]).join(key)
    }

    fn get(&self, key: &str) -> Option<Entry> {
        if key.len() < 4 {
            return None;
        }
        let base = self.base(key);
        let parent = base.parent()?;
        let prefix = format!("{key}.");
        for de in std::fs::read_dir(parent).ok()?.flatten() {
            let name = de.file_name();
            let Some(ext) = name.to_str().and_then(|n| n.strip_prefix(&prefix)) else {
                continue;
            };
            let path = de.path();
            let Ok(st) = de.metadata() else { continue };
            if !self.ttl.is_zero()
                && st
                    .modified()
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age > self.ttl)
            {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Ok(data) = std::fs::read(&path) else {
                continue;
            };
            if let Ok(f) = std::fs::File::options().write(true).open(&path) {
                let now = SystemTime::now();
                let _ = f.set_times(
                    std::fs::FileTimes::new()
                        .set_accessed(now)
                        .set_modified(now),
                );
            }
            return Some(Entry {
                data,
                kind: Type::parse(ext),
            });
        }
        None
    }

    fn put(&self, key: &str, e: &Entry) {
        if key.len() < 4 {
            return;
        }
        let name = self.base(key).with_extension(e.kind.name());
        let dir = name.parent().unwrap();
        if let Err(err) = std::fs::create_dir_all(dir) {
            log::warn("cache mkdir", &[("err", err.to_string().into())]);
            return;
        }
        let r = tempfile::Builder::new()
            .prefix(".tmp-")
            .tempfile_in(dir)
            .and_then(|mut t| {
                use std::io::Write;
                t.write_all(&e.data)?;
                t.persist(&name).map_err(|e| e.error)?;
                Ok(())
            });
        if let Err(err) = r {
            log::warn("cache write", &[("err", err.to_string().into())]);
        }
    }
}

fn cleanup(dir: &Path, max_size: i64) {
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: i64 = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for de in rd.flatten() {
            let Ok(st) = de.metadata() else { continue };
            if st.is_dir() {
                stack.push(de.path());
            } else {
                total += st.len() as i64;
                files.push((
                    de.path(),
                    st.len(),
                    st.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                ));
            }
        }
    }
    if total <= max_size {
        return;
    }
    files.sort_by_key(|f| f.2);
    let target = max_size * 9 / 10;
    for (p, size, _) in files {
        if total <= target {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= size as i64;
        }
    }
}

pub struct S3 {
    client: Client,
    bucket: String,
    prefix: String,
    ttl: Duration,
}

impl S3 {
    fn key(&self, k: &str) -> String {
        format!("{}{}/{k}", self.prefix, &k[..2.min(k.len())])
    }

    async fn get(&self, key: &str) -> Option<Entry> {
        let out = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .send()
            .await
            .ok()?;
        if !self.ttl.is_zero()
            && let Some(lm) = out
                .last_modified()
                .and_then(|t| SystemTime::try_from(*t).ok())
            && lm.elapsed().is_ok_and(|age| age > self.ttl)
        {
            return None;
        }
        let t = out
            .metadata()
            .and_then(|m| m.get("tiamat-type"))
            .map_or(Type::Unknown, |v| Type::parse(v));
        if t == Type::Unknown {
            return None;
        }
        let data = out.body.collect().await.ok()?.into_bytes().to_vec();
        Some(Entry { data, kind: t })
    }

    async fn put(&self, key: &str, e: Entry) {
        let r = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .content_type(e.kind.mime())
            .metadata("tiamat-type", e.kind.name())
            .body(ByteStream::from(e.data))
            .send()
            .await;
        if let Err(err) = r {
            log::warn(
                "cache put",
                &[(
                    "err",
                    format!("{}", aws_sdk_s3::error::DisplayErrorContext(err)).into(),
                )],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_round_trip_and_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let d = Disk::new(dir.path().to_str().unwrap(), 0, Duration::ZERO).unwrap();
        let key = "abcdef0123";
        assert!(d.get(key).is_none());
        d.put(
            key,
            &Entry {
                data: b"img".to_vec(),
                kind: Type::WebP,
            },
        );
        let e = d.get(key).unwrap();
        assert_eq!((e.data.as_slice(), e.kind), (&b"img"[..], Type::WebP));

        let short = Disk::new(dir.path().to_str().unwrap(), 0, Duration::from_nanos(1)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(short.get(key).is_none(), "expired entry served");
    }

    #[test]
    fn cleanup_evicts_oldest() {
        let dir = tempfile::tempdir().unwrap();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            let p = dir.path().join(name);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + i as u64);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        cleanup(dir.path(), 250);
        assert!(!dir.path().join("a").exists());
        assert!(dir.path().join("c").exists());
    }
}
