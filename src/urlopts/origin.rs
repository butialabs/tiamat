//! Maps the absolute source URLs imgproxy signs to paths below the site's own source.

use super::{Error, invalid, path_unescape};

#[derive(Debug, Clone)]
pub enum Origin {
    Http(url::Url),
    S3 {
        bucket: String,
        prefix: String,
    },
    Local,
}

pub(super) fn is_absolute(src: &str) -> bool {
    ["http://", "https://", "s3://", "local://"]
        .iter()
        .any(|s| src.starts_with(s))
}

fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let path = path.trim_start_matches('/');
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

impl Origin {
    pub fn relative(&self, src: &str) -> Result<String, Error> {
        if src.contains(['?', '#']) {
            return Err(invalid("source URL must not have a query or fragment"));
        }
        self.strip(src)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| invalid("source URL is outside this site's source"))
    }

    fn strip(&self, src: &str) -> Option<String> {
        match self {
            Origin::Http(base) => {
                let u = url::Url::parse(src).ok()?;
                let same = u.scheme() == base.scheme()
                    && u.host() == base.host()
                    && u.port_or_known_default() == base.port_or_known_default();
                if !same || !u.username().is_empty() || u.password().is_some() {
                    return None;
                }
                path_unescape(below(u.path(), base.path())?)
            }
            Origin::S3 { bucket, prefix } => {
                let (b, key) = src.strip_prefix("s3://")?.split_once('/')?;
                if b != bucket {
                    return None;
                }
                below(key, prefix).map(str::to_owned)
            }
            Origin::Local => below(src.strip_prefix("local:///")?, "").map(str::to_owned),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::clean_path;

    fn http(base: &str) -> Origin {
        Origin::Http(url::Url::parse(base).unwrap())
    }

    fn s3(prefix: &str) -> Origin {
        Origin::S3 {
            bucket: "media".into(),
            prefix: prefix.into(),
        }
    }

    #[test]
    fn inside_the_source() {
        for (o, src, want) in [
            (
                http("https://a.com/media"),
                "https://a.com/media/x/1.jpg",
                "x/1.jpg",
            ),
            (
                http("https://a.com/media/"),
                "https://A.com:443/media/1.jpg",
                "1.jpg",
            ),
            (
                http("https://a.com"),
                "https://a.com/caf%C3%A9.jpg",
                "café.jpg",
            ),
            (http("https://a.com"), "https://a.com/café.jpg", "café.jpg"),
            (s3("uploads/"), "s3://media/uploads/a b.jpg", "a b.jpg"),
            (s3(""), "s3://media/a.jpg", "a.jpg"),
            (Origin::Local, "local:///dir/a.jpg", "dir/a.jpg"),
        ] {
            assert_eq!(o.relative(src).unwrap(), want, "{src}");
        }
    }

    #[test]
    fn outside_the_source() {
        for (o, src) in [
            (
                http("https://a.com/media"),
                "https://a.com.evil.com/media/1.jpg",
            ),
            (http("https://a.com/media"), "https://evil.com/media/1.jpg"),
            (http("https://a.com/media"), "http://a.com/media/1.jpg"),
            (
                http("https://a.com/media"),
                "https://a.com:8443/media/1.jpg",
            ),
            (http("https://a.com/media"), "https://u:p@a.com/media/1.jpg"),
            (
                http("https://a.com/media"),
                "https://a.com@evil.com/media/1.jpg",
            ),
            (
                http("https://a.com/media"),
                "https://a.com/media-private/1.jpg",
            ),
            (http("https://a.com/media"), "https://a.com/media/../1.jpg"),
            (
                http("https://a.com/media"),
                "https://a.com/media/%2e%2e/1.jpg",
            ),
            (http("https://a.com/media"), "https://a.com/media/"),
            (http("https://a.com/media"), "https://a.com/media/1.jpg?v=2"),
            (http("https://a.com/media"), "https://a.com/media/1.jpg#x"),
            (http("https://a.com/media"), "s3://media/1.jpg"),
            (s3("uploads"), "s3://other/uploads/1.jpg"),
            (s3("uploads"), "s3://media/uploads-private/1.jpg"),
            (s3("uploads"), "s3://media"),
            (Origin::Local, "local://dir/a.jpg"),
            (Origin::Local, "https://a.com/a.jpg"),
        ] {
            assert!(
                matches!(o.relative(src), Err(Error::InvalidUrl(_))),
                "{src} should be refused"
            );
        }
    }

    #[test]
    fn traversal_never_survives_clean_path() {
        for (o, src) in [
            (
                http("https://a.com/media"),
                "https://a.com/media/..%2f1.jpg",
            ),
            (s3("uploads"), "s3://media/uploads/../1.jpg"),
            (Origin::Local, "local:///../a.jpg"),
        ] {
            assert!(clean_path(&o.relative(src).unwrap()).is_err(), "{src}");
        }
    }
}
