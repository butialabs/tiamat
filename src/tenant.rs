//! Builds live sites from the configuration and resolves Host + path.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use http::{HeaderMap, HeaderName, HeaderValue};
use lru::LruCache;
use sha2::{Digest, Sha256};

use crate::cache::Cache;
use crate::config;
use crate::error::{Error, Result};
use crate::source::{Http, Local, S3, Source};
use crate::urlopts::{self, Key, Origin, Rules};
use crate::vips::SharedImage;

/// How long a failed watermark load is remembered.
pub static WATERMARK_RETRY_MS: AtomicU64 = AtomicU64::new(10_000);

/// `wmu` images cached per site, and the pixel limit for each.
const URL_WATERMARKS: NonZeroUsize = NonZeroUsize::new(16).unwrap();
const URL_WATERMARK_MAX_PIXELS: i64 = 1_000_000;

#[derive(Default)]
struct WmState {
    img: Option<Arc<SharedImage>>,
    err: Option<(Error, Instant)>,
    closed: bool,
}

pub struct Site {
    pub name: String,
    pub path_prefix: String,
    pub opts: config::Options,
    pub source: Source,
    pub cache: Option<Cache>,
    pub keys: Vec<Key>,
    pub unsigned: bool,
    pub rules: Rules,
    /// Hash of output-affecting options, part of cache keys.
    pub policy_digest: String,
    wm: tokio::sync::Mutex<WmState>,
    url_wm: Mutex<LruCache<String, Arc<SharedImage>>>,
}

impl Site {
    /// Lazily loads the watermark; failures are retried after WATERMARK_RETRY.
    pub async fn watermark_image<F>(&self, load: F) -> Result<Arc<SharedImage>>
    where
        F: Future<Output = Result<SharedImage>>,
    {
        let mut st = self.wm.lock().await;
        if st.closed {
            return Err(Error::Internal("site configuration was replaced".into()));
        }
        if let Some(i) = &st.img {
            return Ok(i.clone());
        }
        if let Some((e, at)) = &st.err
            && at.elapsed() < Duration::from_millis(WATERMARK_RETRY_MS.load(Ordering::Relaxed))
        {
            return Err(e.clone());
        }
        match load.await {
            Ok(img) => {
                let img = Arc::new(img);
                st.img = Some(img.clone());
                st.err = None;
                Ok(img)
            }
            Err(e) => {
                st.err = Some((e.clone(), Instant::now()));
                Err(e)
            }
        }
    }

    pub async fn url_watermark<F>(&self, path: &str, load: F) -> Result<Arc<SharedImage>>
    where
        F: Future<Output = Result<SharedImage>>,
    {
        if let Some(i) = self.url_wm.lock().unwrap().get(path) {
            return Ok(i.clone());
        }
        let img = Arc::new(load.await?);
        if img.width() as i64 * img.height() as i64 <= URL_WATERMARK_MAX_PIXELS {
            self.url_wm
                .lock()
                .unwrap()
                .put(path.to_owned(), img.clone());
        }
        Ok(img)
    }

    async fn close(&self) {
        let mut st = self.wm.lock().await;
        st.closed = true;
        st.img = None;
        self.url_wm.lock().unwrap().clear();
    }

    /// Origin headers; the bool reports whether any client value was forwarded.
    pub fn source_headers(&self, client: &HeaderMap) -> (HeaderMap, bool) {
        let mut h = HeaderMap::new();
        let mut from_client = false;
        for (k, v) in &self.opts.source_headers {
            if blocked_request_header(k) {
                continue;
            }
            if let (Ok(k), Ok(v)) = (
                HeaderName::try_from(k.as_str()),
                HeaderValue::try_from(v.as_str()),
            ) {
                h.insert(k, v);
            }
        }
        for name in &self.opts.forward_request_headers {
            if blocked_request_header(name) {
                continue;
            }
            let Ok(n) = HeaderName::try_from(name.as_str()) else {
                continue;
            };
            let mut any = false;
            for v in client.get_all(&n) {
                if !any {
                    h.remove(&n);
                }
                h.append(n.clone(), v.clone());
                any = true;
            }
            from_client |= any;
        }
        if self.opts.forward_cookies {
            let c = self.cookies(client);
            if !c.is_empty()
                && let Ok(v) = HeaderValue::try_from(c)
            {
                h.insert(http::header::COOKIE, v);
                from_client = true;
            }
        }
        (h, from_client)
    }

    fn cookies(&self, client: &HeaderMap) -> String {
        let allowed: HashSet<&str> = self
            .opts
            .forward_cookie_names
            .iter()
            .map(String::as_str)
            .collect();
        let mut parts = Vec::new();
        for line in client.get_all(http::header::COOKIE) {
            let Ok(line) = line.to_str() else { continue };
            for part in line.split(';') {
                let Some((name, value)) = part.trim().split_once('=') else {
                    continue;
                };
                let value = value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(value);
                if !valid_cookie_name(name) || !value.bytes().all(valid_cookie_byte) {
                    continue;
                }
                if allowed.is_empty() || allowed.contains(name) {
                    parts.push(format!("{name}={value}"));
                }
            }
        }
        parts.join("; ")
    }
}

fn valid_cookie_name(n: &str) -> bool {
    !n.is_empty()
        && n.bytes()
            .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
}

fn valid_cookie_byte(b: u8) -> bool {
    (0x20..0x7f).contains(&b) && b != b'"' && b != b';' && b != b'\\'
}

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    "cookie",
    "accept-encoding",
];

fn blocked_request_header(name: &str) -> bool {
    HOP_BY_HOP.iter().any(|h| h.eq_ignore_ascii_case(name))
}

const BLOCKED_RESPONSE: &[&str] = &[
    "connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "trailer",
    "set-cookie",
    "content-length",
    "content-type",
    "content-encoding",
    "etag",
    "last-modified",
    "cache-control",
    "vary",
    "content-range",
    "accept-ranges",
];

/// Headers Tiamat always controls itself.
pub fn blocked_response_header(name: &str) -> bool {
    BLOCKED_RESPONSE
        .iter()
        .any(|h| h.eq_ignore_ascii_case(name))
}

/// sha256 of the JSON options, first 8 bytes in hex.
pub fn policy_digest(o: &config::Options) -> String {
    let b = serde_json::to_vec(o).unwrap_or_default();
    hex_lower(&Sha256::digest(&b)[..8])
}

pub fn hex_lower(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

fn hex_decode(s: &str) -> Vec<u8> {
    if !s.len().is_multiple_of(2) {
        return Vec::new();
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<_, _>>()
        .unwrap_or_default()
}

async fn new_site(c: &config::Site) -> Result<Site, String> {
    let source = match c.source.kind.as_str() {
        "local" => Source::Local(Local::new(&c.source.root).map_err(|e| e.to_string())?),
        "s3" => Source::S3(S3::new(&c.source).await.map_err(|e| e.to_string())?),
        "http" => Source::Http(Http::new(&c.source).map_err(|e| e.to_string())?),
        t => return Err(format!("unknown source type {t:?}")),
    };
    let cache = Cache::new(&c.cache)
        .await
        .map_err(|e| format!("cache: {e}"))?;
    let keys = c
        .signing
        .keys
        .iter()
        .map(|k| Key {
            key: hex_decode(&k.key),
            salt: hex_decode(&k.salt),
        })
        .collect();

    let o = &c.options;
    let mut rules = Rules {
        presets: o
            .presets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<HashMap<_, _>>(),
        only_presets: o.only_presets,
        default_gravity: o.default_gravity.clone(),
        max_result_dim: o.max_result_dim,
        require_encrypted: c.encryption.required,
        encryption_key: hex_decode(&c.encryption.key),
        origin: Some(match c.source.kind.as_str() {
            "local" => Origin::Local,
            "s3" => Origin::S3 {
                bucket: c.source.bucket.clone(),
                prefix: c.source.prefix.clone(),
            },
            _ => Origin::Http(
                url::Url::parse(&c.source.base_url).map_err(|e| format!("base_url: {e}"))?,
            ),
        }),
        ..Default::default()
    };
    for n in &o.allowed_options {
        let Some(cn) = urlopts::canonical_name(n) else {
            return Err(format!("allowed_options: unknown option {n:?}"));
        };
        rules.allowed_options.insert(cn.to_string());
    }
    for sz in &o.allowed_sizes {
        let lower = sz.to_lowercase();
        let parsed = lower
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
        let Some(p) = parsed else {
            return Err(format!(
                "allowed_sizes: invalid size {sz:?} (use WxH, 0 for auto)"
            ));
        };
        rules.allowed_sizes.insert(p);
    }
    // Validate presets eagerly so a typo fails at load, not per request.
    let only = Rules {
        presets: rules.presets.clone(),
        origin: rules.origin.clone(),
        ..Default::default()
    };
    for name in o.presets.keys() {
        if let Err(e) = urlopts::parse(&format!("pr:{name}/x"), &only) {
            return Err(format!("preset {name:?}: {e}"));
        }
    }
    Ok(Site {
        name: c.name.clone(),
        path_prefix: c.path_prefix.clone(),
        policy_digest: policy_digest(o),
        opts: o.clone(),
        source,
        cache,
        keys,
        unsigned: c.signing.allow_unsigned,
        rules,
        wm: Default::default(),
        url_wm: Mutex::new(LruCache::new(URL_WATERMARKS)),
    })
}

#[derive(Clone)]
struct Route {
    prefix: String,
    site: Arc<Site>,
}

#[derive(Default)]
pub struct Router {
    pub sites: Vec<Arc<Site>>,
    exact: HashMap<String, Vec<Route>>,
    /// "site.com" for "*.site.com".
    wildcard: HashMap<String, Vec<Route>>,
}

impl Router {
    pub async fn build(cfg: &config::Config) -> Result<Router, String> {
        let mut r = Router::default();
        for c in &cfg.sites {
            let s = Arc::new(
                new_site(c)
                    .await
                    .map_err(|e| format!("site {:?}: {e}", c.name))?,
            );
            r.sites.push(s.clone());
            for h in &c.hosts {
                let rt = Route {
                    prefix: s.path_prefix.clone(),
                    site: s.clone(),
                };
                match h.strip_prefix("*.") {
                    Some(suffix) => r.wildcard.entry(suffix.to_owned()).or_default().push(rt),
                    None => r.exact.entry(h.clone()).or_default().push(rt),
                }
            }
        }
        for routes in r.exact.values_mut().chain(r.wildcard.values_mut()) {
            routes.sort_by_key(|rt| std::cmp::Reverse(rt.prefix.len()));
        }
        Ok(r)
    }

    /// The site and the escaped path after its prefix.
    pub fn resolve<'p>(&self, host: &str, escaped_path: &'p str) -> Option<(Arc<Site>, &'p str)> {
        let mut host = host.to_ascii_lowercase();
        if !host.starts_with('[')
            && let Some(i) = host.find(':')
        {
            host.truncate(i);
        }
        let host = host.strip_suffix('.').unwrap_or(&host);
        if let Some(m) = self.exact.get(host).and_then(|r| matches(r, escaped_path)) {
            return Some(m);
        }
        let mut h = host;
        while let Some((_, parent)) = h.split_once('.') {
            if let Some(m) = self
                .wildcard
                .get(parent)
                .and_then(|r| matches(r, escaped_path))
            {
                return Some(m);
            }
            h = parent;
        }
        None
    }

    /// Releases site resources after delay (config reload).
    pub fn close(&self, delay: Duration) {
        let sites = self.sites.clone();
        let release = async move {
            tokio::time::sleep(delay).await;
            for s in sites {
                s.close().await;
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(release);
        }
    }
}

fn matches<'p>(routes: &[Route], p: &'p str) -> Option<(Arc<Site>, &'p str)> {
    for rt in routes {
        if rt.prefix.is_empty() {
            return Some((rt.site.clone(), p));
        }
        if let Some(rest) = p.strip_prefix(rt.prefix.as_str())
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return Some((rt.site.clone(), rest));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolve() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let cfg = config::parse(
            format!(
                r#"
sites:
  - name: a
    hosts: ["i.site.com", "*.cdn.site.com"]
    source: {{ type: local, root: "{d}" }}
    signing: {{ allow_unsigned: true }}
  - name: b
    hosts: ["ambiente.com"]
    path_prefix: /i
    source: {{ type: local, root: "{d}" }}
    signing: {{ allow_unsigned: true }}
  - name: c
    hosts: ["ambiente.com"]
    path_prefix: /img/v2
    source: {{ type: local, root: "{d}" }}
    signing: {{ allow_unsigned: true }}
"#
            )
            .as_str(),
        )
        .unwrap();
        let r = Router::build(&cfg).await.unwrap();
        for (host, path, site, rest) in [
            ("i.site.com", "/_/a.jpg", "a", "/_/a.jpg"),
            ("I.SITE.COM:8080", "/x", "a", "/x"),
            ("x.cdn.site.com", "/x", "a", "/x"),
            ("a.b.cdn.site.com", "/x", "a", "/x"),
            ("ambiente.com", "/i/_/a.jpg", "b", "/_/a.jpg"),
            ("ambiente.com", "/img/v2/_/a.jpg", "c", "/_/a.jpg"),
            ("ambiente.com", "/images/_/a.jpg", "", ""),
            ("ambiente.com", "/i", "b", ""),
            ("cdn.site.com", "/x", "", ""),
            ("evil.com", "/x", "", ""),
        ] {
            let got = r
                .resolve(host, path)
                .map(|(s, rest)| (s.name.clone(), rest))
                .unwrap_or_default();
            assert_eq!(got, (site.to_string(), rest), "resolve({host}, {path})");
        }
    }

    #[tokio::test]
    async fn source_headers() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = config::Site {
            name: "s".into(),
            source: config::Source {
                kind: "local".into(),
                root: dir.path().display().to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        c.options.source_headers = [
            ("X-Api-Key".into(), "k".into()),
            ("Host".into(), "evil".into()),
        ]
        .into();
        c.options.forward_request_headers = vec!["Authorization".into(), "Connection".into()];
        c.options.forward_cookies = true;
        c.options.forward_cookie_names = vec!["session".into()];
        let s = new_site(&c).await.unwrap();

        let mut input = HeaderMap::new();
        input.insert("authorization", "Bearer t".parse().unwrap());
        input.insert("connection", "close".parse().unwrap());
        input.insert("cookie", "session=abc; tracking=xyz".parse().unwrap());
        let (out, from_client) = s.source_headers(&input);
        assert!(from_client);
        assert_eq!(out["x-api-key"], "k");
        assert_eq!(out["authorization"], "Bearer t");
        assert!(
            out.get("host").is_none() && out.get("connection").is_none(),
            "{out:?}"
        );
        assert_eq!(out["cookie"], "session=abc");

        let mut other = HeaderMap::new();
        other.insert("x-other", "1".parse().unwrap());
        assert!(
            !s.source_headers(&other).1,
            "static source_headers alone must not mark the response client-dependent"
        );
    }
}
