//! Files below a fixed base URL, with SSRF protection.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect;

use super::{Body, Meta, Request};
use crate::config;
use crate::error::{Error, Result};

#[derive(Debug)]
struct PrivateNetwork;

impl std::fmt::Display for PrivateNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("source address is in a private network")
    }
}
impl std::error::Error for PrivateNetwork {}

#[derive(Debug)]
struct CrossOrigin;

impl std::fmt::Display for CrossOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("origin redirected to a different host or scheme")
    }
}
impl std::error::Error for CrossOrigin {}

fn v4_in(ip: Ipv4Addr, net: [u8; 4], bits: u32) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
}

fn v6_in(ip: Ipv6Addr, net: Ipv6Addr, bits: u32) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u128::MAX << (128 - bits)
    };
    (u128::from(ip) & mask) == (u128::from(net) & mask)
}

/// Non-public addresses, including IPv4 embedded in NAT64/6to4.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || v.is_broadcast()
                || v4_in(v, [0, 0, 0, 0], 8) // "this network"
                || v4_in(v, [100, 64, 0, 0], 10) // CGNAT
                || v4_in(v, [192, 0, 0, 0], 24) // IETF protocol assignments
                || v4_in(v, [198, 18, 0, 0], 15) // benchmarking
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return is_private(IpAddr::V4(m));
            }
            let seg0 = v.segments()[0];
            if v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // unique local
                || (seg0 & 0xffc0) == 0xfe80 // link local
                || v6_in(v, Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 32) // Teredo
                || v6_in(v, Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48)
            // local-use NAT64
            {
                return true;
            }
            let b = v.octets();
            if v6_in(v, Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96) {
                return is_private(IpAddr::V4(Ipv4Addr::new(b[12], b[13], b[14], b[15])));
            }
            if v6_in(v, Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16) {
                return is_private(IpAddr::V4(Ipv4Addr::new(b[2], b[3], b[4], b[5])));
            }
            false
        }
    }
}

/// Resolves with the system resolver and refuses any non-public address.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addrs.iter().any(|a| is_private(a.ip())) {
                return Err(Box::new(PrivateNetwork) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

pub(super) fn map_err(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Internal("origin timeout".into());
    }
    let mut src: Option<&dyn std::error::Error> = Some(&e);
    while let Some(s) = src {
        if s.is::<PrivateNetwork>() {
            return Error::PrivateNetwork;
        }
        if s.is::<CrossOrigin>() {
            return Error::CrossOriginRedirect;
        }
        src = s.source();
    }
    Error::Internal(format!("origin: {}", e.without_url()))
}

pub struct Http {
    base: reqwest::Url,
    client: reqwest::Client,
    user_agent: String,
    allow_private: bool,
}

fn literal_private(u: &reqwest::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(v)) => is_private(IpAddr::V4(v)),
        Some(url::Host::Ipv6(v)) => is_private(IpAddr::V6(v)),
        _ => false,
    }
}

impl Http {
    pub fn new(c: &config::Source) -> Result<Http> {
        let base = reqwest::Url::parse(c.base_url.trim_end_matches('/'))
            .map_err(|e| Error::Internal(format!("invalid base_url: {e}")))?;
        let timeout = if c.timeout.d().is_zero() {
            Duration::from_secs(10)
        } else {
            c.timeout.d()
        };
        let max_redirects = if c.max_redirects == 0 {
            3
        } else {
            c.max_redirects.max(0) as usize
        };
        let allow_private = c.allow_private;
        let policy = redirect::Policy::custom(move |a| {
            if a.previous().len() >= max_redirects {
                return a.error("too many redirects");
            }
            // Site credentials only go to the configured origin.
            let first = &a.previous()[0];
            let next = a.url();
            let same_host = next.host_str().map(str::to_ascii_lowercase)
                == first.host_str().map(str::to_ascii_lowercase)
                && next.port_or_known_default() == first.port_or_known_default();
            if !same_host || (first.scheme() == "https" && next.scheme() != "https") {
                return a.error(CrossOrigin);
            }
            if !allow_private && literal_private(next) {
                return a.error(PrivateNetwork);
            }
            a.follow()
        });
        let mut b = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(32)
            .pool_idle_timeout(Duration::from_secs(90))
            .redirect(policy);
        if !allow_private {
            b = b.dns_resolver(Arc::new(PublicOnly));
        }
        let client = b.build().map_err(Error::internal)?;
        let user_agent = if c.user_agent.is_empty() {
            "Tiamat/1.0".into()
        } else {
            c.user_agent.clone()
        };
        Ok(Http {
            base,
            client,
            user_agent,
            allow_private,
        })
    }

    fn url(&self, p: &str) -> reqwest::Url {
        let mut u = self.base.clone();
        let path = format!("{}/{}", self.base.path().trim_end_matches('/'), p);
        u.set_path(&path);
        u
    }

    pub async fn open(&self, req: &Request) -> Result<(Body, Meta)> {
        let u = self.url(&req.path);
        if !self.allow_private && literal_private(&u) {
            return Err(Error::PrivateNetwork);
        }
        let resp = self
            .client
            .get(u)
            .headers(req.header.clone())
            .header(reqwest::header::USER_AGENT, &self.user_agent)
            .send()
            .await
            .map_err(map_err)?;
        match resp.status().as_u16() {
            200 => {}
            404 | 410 => return Err(Error::NotFound),
            s => return Err(Error::Internal(format!("origin responded {s}"))),
        }
        let h = resp.headers();
        let get = |n: &str| {
            h.get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let meta = Meta {
            size: resp.content_length(),
            etag: get("etag").trim_matches('"').to_owned(),
            last_modified: httpdate::parse_http_date(&get("last-modified")).ok(),
            header: h.clone(),
        };
        Ok((Body::Http(resp), meta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn private_addresses() {
        let private = [
            "127.0.0.1",
            "10.1.2.3",
            "169.254.169.254",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "0.1.2.3",
            "100.64.0.1",
            "198.18.0.1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001::1",
            "64:ff9b:1::1",
        ];
        let public = [
            "8.8.8.8",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ];
        for s in private {
            assert!(
                is_private(IpAddr::from_str(s).unwrap()),
                "{s} should be blocked"
            );
        }
        for s in public {
            assert!(
                !is_private(IpAddr::from_str(s).unwrap()),
                "{s} should be allowed"
            );
        }
    }

    async fn serve(router: axum::Router) -> SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        addr
    }

    #[tokio::test]
    async fn redirect_to_another_host_is_refused() {
        use axum::http::HeaderMap as H;
        use axum::response::Redirect;
        use axum::routing::get;
        let leaked = Arc::new(std::sync::Mutex::new(String::new()));
        let l2 = leaked.clone();
        let target = serve(axum::Router::new().route(
            "/x.gif",
            get(move |h: H| async move {
                *l2.lock().unwrap() = h
                    .get("x-api-key")
                    .map(|v| v.to_str().unwrap().to_owned())
                    .unwrap_or_default();
                "GIF89a"
            }),
        ))
        .await;
        // Same loopback IP, different host name: a different origin.
        let away = format!("http://localhost:{}/x.gif", target.port());
        let origin = serve(
            axum::Router::new()
                .route(
                    "/media/away.gif",
                    get(move || async move { Redirect::to(&away) }),
                )
                .route(
                    "/media/same.gif",
                    get(|| async { Redirect::to("/media/final.gif") }),
                )
                .route("/media/final.gif", get(|| async { "GIF89a" })),
        )
        .await;
        let h = Http::new(&config::Source {
            base_url: format!("http://{origin}/media"),
            allow_private: true,
            ..Default::default()
        })
        .unwrap();
        let mut hdr = http::HeaderMap::new();
        hdr.insert("x-api-key", "SECRET".parse().unwrap());
        let req = |p: &str| Request {
            path: p.into(),
            header: hdr.clone(),
        };
        assert!(matches!(
            h.open(&req("away.gif")).await,
            Err(Error::CrossOriginRedirect)
        ));
        assert_eq!(
            *leaked.lock().unwrap(),
            "",
            "redirect target received the API key"
        );
        assert!(h.open(&req("same.gif")).await.is_ok());

        // Without allow_private_networks, loopback origins are refused.
        let strict = Http::new(&config::Source {
            base_url: format!("http://{origin}/media"),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(
            strict.open(&req("final.gif")).await,
            Err(Error::PrivateNetwork)
        ));
        let strict = Http::new(&config::Source {
            base_url: format!("http://localhost:{}/media", origin.port()),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(
            strict.open(&req("final.gif")).await,
            Err(Error::PrivateNetwork)
        ));
    }
}
