//! Signed URL construction for the CLI and the WebUI.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::{INFO_SIGN_PREFIX, cache_tag};
use crate::config;
use crate::source::clean_path;
use crate::tenant::hex_lower;
use crate::urlopts::{self, Key};

#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOpts {
    /// Encrypt the source path (/enc/).
    pub encrypt: bool,
    /// Adds exp: when > 0.
    pub expires: Duration,
    /// Sign an /info/ URL.
    pub info: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct BuiltUrl {
    /// Path with prefix and signature.
    pub path: String,
    /// https://first-host/path; empty for wildcard hosts.
    pub url: String,
    /// Host used for url, "" when none.
    pub host: String,
    /// Source tag shared by every variant.
    pub cache_tag: String,
}

/// `^[a-z_]+:`
fn option_seg(s: &str) -> bool {
    let n = s
        .bytes()
        .take_while(|b| b.is_ascii_lowercase() || *b == b'_')
        .count();
    n > 0 && s.as_bytes().get(n) == Some(&b':')
}

fn unhex(s: &str) -> Vec<u8> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return Vec::new();
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<_, _>>()
        .unwrap_or_default()
}

/// Signs "opt:a/opt:b/path/photo.jpg[@fmt]" with the site's first key.
pub fn build_url(site: &config::Site, spec: &str, o: BuildOpts) -> Result<BuiltUrl, String> {
    let segs: Vec<&str> = spec.strip_prefix('/').unwrap_or(spec).split('/').collect();
    let i = segs.iter().take_while(|s| option_seg(s)).count();
    let mut opts: Vec<String> = segs[..i].iter().map(|s| s.to_string()).collect();
    let src = segs[i..].join("/");
    if src.is_empty() {
        return Err("missing source path".into());
    }
    if !o.expires.is_zero() {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            + o.expires;
        opts.push(format!("exp:{}", at.as_secs()));
    }
    let (src, format) = src
        .split_once('@')
        .map_or((src.as_str(), ""), |(a, b)| (a, b));
    let src_path = src.to_owned();
    let mut src = src.to_owned();
    if o.encrypt {
        let key = unhex(&site.encryption.key);
        if key.len() != 32 {
            return Err("site has no valid encryption.key".into());
        }
        src = format!(
            "enc/{}",
            urlopts::encrypt(&key, &src).map_err(|e| e.to_string())?
        );
    } else if option_seg(&src) || src.starts_with("enc/") {
        src = format!("plain/{src}");
    }
    if !format.is_empty() {
        src = format!("{src}@{format}");
    }
    opts.push(src);
    let p = format!("/{}", opts.join("/"));

    let signed = if o.info {
        format!("{INFO_SIGN_PREFIX}{p}")
    } else {
        p.clone()
    };
    let sig = match site.signing.keys.first() {
        Some(k) => urlopts::sign(
            &Key {
                key: unhex(&k.key),
                salt: unhex(&k.salt),
            },
            &signed,
        ),
        None => "_".into(),
    };
    let mut full = format!("/{sig}{p}");
    if o.info {
        full = format!("/info{full}");
    }
    let mut b = BuiltUrl {
        path: format!("{}{full}", site.path_prefix),
        ..Default::default()
    };
    if let Some(h) = site.hosts.first()
        && !h.starts_with("*.")
    {
        b.host = h.clone();
        b.url = format!("https://{}{}", b.host, b.path);
    }
    if let Ok(clean) = clean_path(&src_path) {
        b.cache_tag = cache_tag(&site.name, &clean);
    }
    Ok(b)
}

/// Freshly generated site secrets (hex).
#[derive(Debug, Clone, Serialize)]
pub struct Keys {
    pub key: String,
    pub salt: String,
    pub encryption_key: String,
}

/// A random signing key, salt and AES-256 key.
pub fn generate_keys() -> Keys {
    let r = |n: usize| {
        let mut b = vec![0u8; n];
        getrandom::fill(&mut b).expect("system random source");
        hex_lower(&b)
    };
    Keys {
        key: r(32),
        salt: r(16),
        encryption_key: r(32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> config::Site {
        config::Site {
            name: "s".into(),
            hosts: vec!["i.site.com".into()],
            path_prefix: "/img".into(),
            signing: config::Signing {
                keys: vec![config::SignKey {
                    key: "6b6579".into(),
                    salt: "73616c74".into(),
                }],
                allow_unsigned: false,
            },
            encryption: config::Encryption {
                key: "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90".into(),
                required: false,
            },
            ..Default::default()
        }
    }

    #[test]
    fn builds_verifiable_urls() {
        let s = site();
        let b = build_url(
            &s,
            "rs:fill:300:200/dir/photo.jpg@webp",
            BuildOpts::default(),
        )
        .unwrap();
        assert!(b.path.starts_with("/img/"));
        assert!(b.path.ends_with("/rs:fill:300:200/dir/photo.jpg@webp"));
        assert_eq!(b.url, format!("https://i.site.com{}", b.path));
        assert_eq!(b.cache_tag, cache_tag("s", "dir/photo.jpg"));
        let rest = b.path.strip_prefix("/img/").unwrap();
        let (sig, signed) = rest.split_once('/').unwrap();
        let k = Key {
            key: b"key".to_vec(),
            salt: b"salt".to_vec(),
        };
        urlopts::verify(std::slice::from_ref(&k), false, sig, &format!("/{signed}")).unwrap();

        let e = build_url(
            &s,
            "w:10/secret/a.jpg",
            BuildOpts {
                encrypt: true,
                info: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(e.path.starts_with("/img/info/"));
        let rest = e.path.strip_prefix("/img/info/").unwrap();
        let (sig, signed) = rest.split_once('/').unwrap();
        assert!(signed.contains("enc/"));
        urlopts::verify(&[k], false, sig, &format!("{INFO_SIGN_PREFIX}/{signed}")).unwrap();

        // A path that looks like an option gets plain/.
        let p = build_url(&s, "w:10/enc/x.jpg", BuildOpts::default()).unwrap();
        assert!(p.path.ends_with("/w:10/plain/enc/x.jpg"));
        assert!(build_url(&s, "w:10", BuildOpts::default()).is_err());
    }

    #[test]
    fn keys_are_random() {
        let (a, b) = (generate_keys(), generate_keys());
        assert_ne!(a.key, b.key);
        assert_eq!(
            (a.key.len(), a.salt.len(), a.encryption_key.len()),
            (64, 32, 64)
        );
    }
}
