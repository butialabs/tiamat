//! Objects below a key prefix of one bucket (any S3-compatible storage).

use std::time::{Duration, SystemTime};

use aws_sdk_s3::Client;
use aws_sdk_s3::error::ProvideErrorMetadata;
use aws_sdk_s3::presigning::PresigningConfig;
use http::{HeaderName, HeaderValue};

use super::{Body, MediaInput, Meta};
use crate::config;
use crate::error::{Error, Result};

pub struct S3 {
    client: Client,
    bucket: String,
    prefix: String,
}

/// Static keys when given, else the default AWS chain.
pub async fn s3_client(c: &config::Source) -> Client {
    let region = if c.region.is_empty() {
        "us-east-1".to_string()
    } else {
        c.region.clone()
    };
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new(region));
    if !c.access_key_id.is_empty() {
        loader = loader.credentials_provider(aws_sdk_s3::config::Credentials::new(
            &c.access_key_id,
            &c.secret_access_key,
            None,
            None,
            "tiamat",
        ));
    }
    let shared = loader.load().await;
    let mut b = aws_sdk_s3::config::Builder::from(&shared).force_path_style(c.path_style);
    if !c.endpoint.is_empty() {
        b = b.endpoint_url(&c.endpoint);
    }
    Client::from_conf(b.build())
}

pub(crate) fn s3_err<E: ProvideErrorMetadata + std::fmt::Display>(e: &E) -> Error {
    match e.code() {
        Some("NoSuchKey" | "NotFound" | "NoSuchBucket") => Error::NotFound,
        _ => Error::Internal(format!("s3: {}", e.message().unwrap_or("request failed"))),
    }
}

pub fn prefix_of(p: &str) -> String {
    let p = p.trim_matches('/');
    if p.is_empty() {
        String::new()
    } else {
        format!("{p}/")
    }
}

impl S3 {
    pub async fn new(c: &config::Source) -> Result<S3> {
        Ok(S3 {
            client: s3_client(c).await,
            bucket: c.bucket.clone(),
            prefix: prefix_of(&c.prefix),
        })
    }

    fn key(&self, p: &str) -> String {
        format!("{}{p}", self.prefix)
    }

    pub async fn open(&self, p: &str) -> Result<(Body, Meta)> {
        let out = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key(p))
            .send()
            .await
            .map_err(|e| s3_err(&e.into_service_error()))?;
        let mut meta = Meta {
            size: out.content_length().and_then(|n| u64::try_from(n).ok()),
            etag: out.e_tag().unwrap_or_default().trim_matches('"').to_owned(),
            last_modified: out
                .last_modified()
                .and_then(|t| SystemTime::try_from(*t).ok()),
            header: Default::default(),
        };
        let mut set = |k: &str, v: &str| {
            if let (Ok(k), Ok(v)) = (HeaderName::try_from(k), HeaderValue::try_from(v)) {
                meta.header.insert(k, v);
            }
        };
        if let Some(v) = out.cache_control() {
            set("cache-control", v);
        }
        if let Some(v) = out.content_disposition() {
            set("content-disposition", v);
        }
        if let Some(m) = out.metadata() {
            for (k, v) in m {
                set(&format!("x-amz-meta-{k}"), v);
            }
        }
        Ok((Body::S3(out.body), meta))
    }

    /// A presigned URL so ffmpeg reads only the byte ranges it needs.
    pub async fn media(&self, p: &str) -> Result<MediaInput> {
        self.client
            .head_object()
            .bucket(&self.bucket)
            .key(self.key(p))
            .send()
            .await
            .map_err(|e| s3_err(&e.into_service_error()))?;
        let cfg =
            PresigningConfig::expires_in(Duration::from_secs(300)).map_err(Error::internal)?;
        let r = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key(p))
            .presigned(cfg)
            .await
            .map_err(|e| s3_err(&e.into_service_error()))?;
        Ok(MediaInput::Url(r.uri().to_string()))
    }
}
