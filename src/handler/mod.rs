//! The request lifecycle.

mod sign;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use axum::body::Body as HttpBody;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header};
use serde_json::json;
use sha2::{Digest, Sha256};

pub use sign::{BuildOpts, BuiltUrl, Keys, build_url, generate_keys};

use crate::cache::Entry;
use crate::ctx::{CancelOnDrop, Ctx};
use crate::error::{Error, Result};
use crate::imagetype::Type;
use crate::media::{self, FFmpeg};
use crate::process::{self, Params, WatermarkSpec};
use crate::provenance::{self, Label};
use crate::security::{self, Workers};
use crate::smart::FaceCache;
use crate::source::{self, Body as SrcBody, MediaInput, Meta};
use crate::tenant::{self, Router, Site, hex_lower};
use crate::urlopts::{self, Options};
use crate::{VERSION, log};

/// Separates /info signatures from image signatures (NUL never appears in a path).
pub const INFO_SIGN_PREFIX: &str = "info\x00";

const SVG_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:";

pub struct Handler {
    router: ArcSwap<Router>,
    workers: Arc<Workers>,
    ffmpeg: Option<Arc<FFmpeg>>,
    faces: Arc<FaceCache>,
    timeout: Duration,
    temp_dir: String,
}

/// Shared by every variant of one original.
pub fn cache_tag(site: &str, path: &str) -> String {
    let sum = Sha256::digest(format!("{site}|{path}").as_bytes());
    format!("src:{}", hex_lower(&sum[..8]))
}

fn base36(mut n: u128) -> String {
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(D[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

fn text_response(status: StatusCode, msg: &str) -> Response<HttpBody> {
    let mut r = Response::new(HttpBody::from(format!("{msg}\n")));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

fn hv(s: &str) -> HeaderValue {
    HeaderValue::try_from(s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

impl Handler {
    pub fn new(
        r: Router,
        workers: Arc<Workers>,
        ffmpeg: Option<Arc<FFmpeg>>,
        timeout: Duration,
        temp_dir: &str,
    ) -> Self {
        Handler {
            router: ArcSwap::from_pointee(r),
            workers,
            ffmpeg,
            faces: Arc::new(FaceCache::new(20_000)),
            timeout,
            temp_dir: temp_dir.to_owned(),
        }
    }

    /// Swaps the active configuration atomically and returns the old one.
    pub fn set_router(&self, r: Router) -> Arc<Router> {
        self.router.swap(Arc::new(r))
    }

    pub fn router(&self) -> Arc<Router> {
        self.router.load_full()
    }

    pub async fn serve<B>(self: Arc<Self>, r: Request<B>) -> Response<HttpBody> {
        let start = Instant::now();
        let (parts, _) = r.into_parts();
        if parts.method != Method::GET && parts.method != Method::HEAD {
            let mut resp = text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            resp.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return resp;
        }
        let host = parts
            .headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .or_else(|| parts.uri.host())
            .unwrap_or_default()
            .to_owned();
        let path = parts.uri.path().to_owned();
        let router = self.router.load_full();
        let Some((site, rest)) = router.resolve(&host, &path) else {
            let mut resp = text_response(StatusCode::NOT_FOUND, "not found");
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        };
        let rest = rest.to_owned();
        let ctx = Ctx::new(Some(self.timeout));
        let _deadline = DeadlineGuard(ctx.spawn_deadline());
        // Dropping this future (client gone) cancels the work.
        let _cancel = CancelOnDrop(Some(ctx.clone()));

        let mut q = Req {
            h: &self,
            parts: &parts,
            site: site.clone(),
            ctx: ctx.clone(),
            opts: Options::default(),
            path: String::new(),
            info: false,
            accept: Vec::new(),
            vary: false,
            key: String::new(),
            fallback: false,
            src_meta: Meta::default(),
            hdr: HeaderMap::new(),
            client_dep: false,
            cache_hit: false,
            ai: None,
        };
        let result = q.serve(&rest).await;
        let (resp, err) = match result {
            Ok(r) => (r, None),
            Err(e) => (q.fail(&e), Some(e)),
        };
        let status = resp.status().as_u16();
        let level = if status >= 500 {
            log::Level::Error
        } else {
            log::Level::Info
        };
        if log::enabled(level) {
            let bytes = resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                .unwrap_or(0);
            let mut attrs = vec![
                ("site", json!(site.name)),
                (
                    "path",
                    json!(urlopts::path_unescape(&path).unwrap_or(path.clone())),
                ),
                ("status", json!(status)),
                (
                    "bytes",
                    json!(if parts.method == Method::HEAD {
                        0
                    } else {
                        bytes
                    }),
                ),
                ("ms", json!(start.elapsed().as_millis() as u64)),
                ("cache", json!(q.cache_hit)),
            ];
            if let Some(e) = &err {
                attrs.push(("err", json!(e.to_string())));
            }
            log::log(level, "request", &attrs);
        }
        resp
    }
}

struct DeadlineGuard(Option<tokio::task::JoinHandle<()>>);

impl Drop for DeadlineGuard {
    fn drop(&mut self) {
        if let Some(h) = &self.0 {
            h.abort();
        }
    }
}

struct Req<'a> {
    h: &'a Arc<Handler>,
    parts: &'a http::request::Parts,
    site: Arc<Site>,
    ctx: Ctx,
    opts: Options,
    path: String,
    info: bool,
    accept: Vec<Type>,
    vary: bool,
    /// Canonical options key (without source version).
    key: String,
    fallback: bool,
    src_meta: Meta,
    /// Headers sent to the origin.
    hdr: HeaderMap,
    /// Client headers/cookies were forwarded to the origin.
    client_dep: bool,
    cache_hit: bool,
    ai: Option<Label>,
}

fn invalid(msg: &str) -> Error {
    Error::InvalidUrl(msg.to_owned())
}

fn negotiate(accept: &str, auto: &[String]) -> Vec<Type> {
    auto.iter()
        .map(|f| Type::parse(f))
        .filter(|t| *t != Type::Unknown && accept.contains(t.mime()))
        .collect()
}

fn etag_match(header: &str, etag: &str) -> bool {
    if header.is_empty() {
        return false;
    }
    if header.trim() == "*" {
        return true;
    }
    let want = etag.strip_prefix("W/").unwrap_or(etag);
    header.split(',').any(|v| {
        let v = v.trim();
        v.strip_prefix("W/").unwrap_or(v) == want
    })
}

/// `inline; filename=...`: bare token, quoted string, or RFC 2231 `filename*` for non-ASCII.
fn content_disposition(name: &str) -> String {
    let tspecial = |c: char| "()<>@,;:\\\"/[]?=".contains(c);
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_graphic() && !tspecial(c)) {
        return format!("inline; filename={name}");
    }
    if name.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
        let esc = name.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("inline; filename=\"{esc}\"");
    }
    let mut enc = String::new();
    for b in name.bytes() {
        let c = b as char;
        if b.is_ascii_graphic() && !tspecial(c) && !"*'%".contains(c) {
            enc.push(c);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    format!("inline; filename*=utf-8''{enc}")
}

fn split_ext(base: &str) -> &str {
    match base.rfind('.') {
        Some(i) => &base[..i],
        None => base,
    }
}

impl Req<'_> {
    fn header(&self, name: HeaderName) -> &str {
        self.parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }

    async fn serve(&mut self, rest: &str) -> Result<Response<HttpBody>> {
        let site = self.site.clone();
        let mut rest = rest.to_owned();
        if let Some(after) = rest.strip_prefix("/info/") {
            self.info = true;
            rest = format!("/{after}");
        }
        if rest.len() < 2 || !rest.starts_with('/') {
            return Err(invalid("malformed path"));
        }
        let Some((sig, signed)) = rest[1..].split_once('/') else {
            return Err(invalid("malformed path"));
        };
        let mut signed_path = format!("/{signed}");
        if self.info {
            signed_path = format!("{INFO_SIGN_PREFIX}{signed_path}");
        }
        urlopts::verify(&site.keys, site.unsigned, sig, &signed_path)?;
        let parsed = urlopts::parse(signed, &site.rules)?;
        self.opts = parsed.options;
        let o = &self.opts;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        if o.expires > 0 && now > o.expires {
            return Err(Error::Expired);
        }
        self.path = source::clean_path(&parsed.path)?;
        if o.raw && !site.opts.allow_raw {
            return Err(invalid("raw is disabled for this site"));
        }
        if o.format.is_video() && !site.opts.gif_to_mp4 {
            return Err(invalid("video output is disabled for this site"));
        }

        (self.hdr, self.client_dep) = site.source_headers(&self.parts.headers);
        let fmt_param = self.query_format()?;
        if self.opts.format == Type::Unknown && !self.opts.raw {
            match fmt_param {
                // ?fmt= is already in the CDN cache key.
                Some(f) => self.accept = f,
                None => {
                    self.accept = negotiate(self.header(header::ACCEPT), &site.opts.auto_formats);
                    self.vary = !site.opts.auto_formats.is_empty();
                }
            }
        }
        self.key = self.canonical_key();

        // The CPU slot is taken later, around describe/process, once the source is in memory.
        let _slot = self.h.workers.admit()?;
        let p = self.path.clone();
        self.fetch_and_respond(p).await
    }

    /// Validates the query (only ?fmt=). None when absent, empty for fmt=orig.
    fn query_format(&self) -> Result<Option<Vec<Type>>> {
        let o = &self.site.opts;
        let q = self.parts.uri.query().unwrap_or_default();
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(q.as_bytes())
            .into_owned()
            .collect();
        if o.strict_query {
            for (k, _) in &pairs {
                if k != "fmt" || !o.format_query {
                    return Err(Error::InvalidUrl(format!(
                        "unexpected query parameter {k:?}"
                    )));
                }
            }
        }
        if !o.format_query {
            return Ok(None);
        }
        let Some((_, v)) = pairs.iter().find(|(k, _)| k == "fmt") else {
            return Ok(None);
        };
        if v == "orig" {
            return Ok(Some(Vec::new()));
        }
        if o.auto_formats.iter().any(|f| f == v) {
            return Ok(Some(vec![Type::parse(v)]));
        }
        Err(Error::InvalidUrl(format!(
            "fmt={v:?} is not one of auto_formats"
        )))
    }

    fn canonical_key(&self) -> String {
        let mut s = Sha256::new();
        let accept: Vec<&str> = self.accept.iter().map(|t| t.name()).collect();
        s.update(
            format!(
                "{VERSION}\0{}\0{}\0{}\0{}\0{}\0{:?}\0{}",
                self.site.name,
                self.site.policy_digest,
                self.path,
                self.opts.canonical(),
                self.opts.format.name(),
                accept,
                self.info
            )
            .as_bytes(),
        );
        // Forwarded request headers can change the origin response.
        let mut keys: Vec<&str> = self.hdr.keys().map(|k| k.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            let vals: Vec<&str> = self
                .hdr
                .get_all(k)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .collect();
            s.update(format!("\0{k}={}", vals.join(",")).as_bytes());
        }
        hex_lower(&s.finalize())
    }

    fn fallback_path(&self) -> Option<String> {
        let fb = if self.opts.fallback.is_empty() {
            &self.site.opts.fallback
        } else {
            &self.opts.fallback
        };
        if fb.is_empty() {
            return None;
        }
        source::clean_path(fb).ok()
    }

    async fn fetch_and_respond(&mut self, mut p: String) -> Result<Response<HttpBody>> {
        let site = self.site.clone();
        let req = source::Request {
            path: p.clone(),
            header: self.hdr.clone(),
        };
        let opened = match site.source.open(&req).await {
            Err(Error::NotFound) if !self.fallback && !self.info => match self.fallback_path() {
                Some(fb) => {
                    self.fallback = true;
                    p = fb;
                    site.source
                        .open(&source::Request {
                            path: p.clone(),
                            header: self.hdr.clone(),
                        })
                        .await
                }
                None => Err(Error::NotFound),
            },
            r => r,
        };
        let (mut body, meta) = opened?;
        self.src_meta = meta;
        let meta = self.src_meta.clone();

        let mut version = meta.etag.clone();
        if version.is_empty()
            && let Some(lm) = meta.last_modified
        {
            version = base36(lm.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
        }
        let mut etag = String::new();
        let mut result_key = self.key.clone();
        if !version.is_empty() {
            result_key = hex_lower(&Sha256::digest(
                format!("{}\0{p}\0{version}", self.key).as_bytes(),
            ));
            etag = format!("W/\"{}\"", &result_key[..32]);
            if !self.fallback && etag_match(self.header(header::IF_NONE_MATCH), &etag) {
                return Ok(self.not_modified(&etag));
            }
        }
        if !self.fallback
            && self.header(header::IF_NONE_MATCH).is_empty()
            && let Some(lm) = meta.last_modified
            && let Ok(ims) = httpdate::parse_http_date(self.header(header::IF_MODIFIED_SINCE))
        {
            // Results are deterministic: unchanged original, unchanged result.
            let lm_s = lm.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let ims_s = ims.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            if lm_s <= ims_s {
                return Ok(self.not_modified(&etag));
            }
        }

        if let Some(c) = &site.cache
            && !self.info
            && !self.opts.raw
            && !version.is_empty()
            && let Some(e) = c.get(&result_key).await
        {
            self.cache_hit = true;
            return Ok(self.respond(e.data, e.kind, &etag));
        }

        let head = source::peek(&mut body, 512).await?;
        let t = Type::detect(&head);
        if t == Type::Unknown {
            return Err(Error::Unsupported);
        }
        if self.opts.raw {
            return Ok(self.stream_raw(body, head, t, &meta, &etag));
        }
        if t.is_video() {
            if !site.opts.video_enabled {
                return Err(Error::Unsupported);
            }
            drop(body);
            return self.video(&p, t, &etag, &result_key).await;
        }

        let data = source::read_all(
            &mut body,
            head,
            meta.size,
            site.opts.max_src_bytes.0.max(0) as u64,
        )
        .await?;
        drop(body);
        if self.info {
            let cpu = self.h.workers.work(&self.ctx).await?;
            let site2 = site.clone();
            let mut info = tokio::task::spawn_blocking(move || {
                // The CPU slot is held until libvips stops, even if the client left.
                let _cpu = cpu;
                let r = process::describe(&data, t, &site2.opts);
                r.map(|mut i| {
                    i.ai = provenance::detect(&data);
                    i
                })
            })
            .await
            .map_err(Error::internal)??;
            info.cache_tag = cache_tag(&site.name, &self.path);
            return Ok(self.respond_json(&info));
        }
        self.process(data, t, etag, result_key).await
    }

    async fn process(
        &mut self,
        data: Vec<u8>,
        t: Type,
        etag: String,
        result_key: String,
    ) -> Result<Response<HttpBody>> {
        let site = self.site.clone();
        if t == Type::Svg && matches!(self.opts.format, Type::Unknown | Type::Svg) {
            let clean =
                security::sanitize_svg(&data).map_err(|e| Error::BadSource(e.to_string()))?;
            self.vary = false;
            return Ok(self.finish(clean, Type::Svg, &etag, result_key));
        }
        if self.ai.is_none() {
            self.ai = Some(provenance::detect(&data));
        }
        let wm = match self.watermark().await {
            Ok(w) => w,
            Err(e) if !self.opts.watermark.image.is_empty() => return Err(e),
            Err(e) => {
                // Fail closed with a 500 + no-store.
                log::warn(
                    "watermark unavailable",
                    &[("site", json!(site.name)), ("err", json!(e.to_string()))],
                );
                return Err(Error::Internal(format!("watermark unavailable: {e}")));
            }
        };

        let cpu = self.h.workers.work(&self.ctx).await?;
        let (opts, accept, ai) = (self.opts.clone(), self.accept.clone(), self.ai.clone());
        let face_key = format!("{}|{}|{}", site.name, self.path, self.src_meta.etag);
        let (faces, ffmpeg, ctx, site2) = (
            self.h.faces.clone(),
            self.h.ffmpeg.clone(),
            self.ctx.clone(),
            site.clone(),
        );
        let res = tokio::task::spawn_blocking(move || {
            // The CPU slot is held until libvips stops, even if the client left.
            let _cpu = cpu;
            let mut p = Params::new(&opts, &site2.opts, t, ctx);
            p.accept = &accept;
            p.faces = Some(&faces);
            p.face_key = face_key;
            p.ffmpeg = ffmpeg;
            p.ai = ai;
            p.watermark = wm;
            process::process(&data, &p)
        })
        .await
        .map_err(Error::internal)??;
        Ok(self.finish(res.data, res.kind, &etag, result_key))
    }

    fn finish(&self, data: Vec<u8>, t: Type, etag: &str, result_key: String) -> Response<HttpBody> {
        let data = Bytes::from(data);
        if !etag.is_empty() && !self.fallback && self.site.cache.is_some() {
            let site = self.site.clone();
            let d = data.clone();
            tokio::spawn(async move {
                if let Some(c) = &site.cache {
                    c.put(
                        &result_key,
                        Entry {
                            data: d.to_vec(),
                            kind: t,
                        },
                    )
                    .await;
                }
            });
        }
        self.respond(data, t, etag)
    }

    /// Extracts one frame with ffmpeg and runs it through the pipeline.
    async fn video(
        &mut self,
        p: &str,
        t: Type,
        etag: &str,
        result_key: &str,
    ) -> Result<Response<HttpBody>> {
        let site = self.site.clone();
        let Some(ff) = self.h.ffmpeg.clone() else {
            return Err(Error::Unsupported);
        };
        let (mut input, _tmp) = self.media_input(p).await?;
        input.format = media::demuxer(t.name()).to_owned();
        let bad = |e: Error| Error::BadSource(e.to_string());
        let probe = ff.probe_video(&self.ctx, &input).await.map_err(bad)?;
        let d = site.opts.max_video_duration.d();
        if !d.is_zero() && probe.duration > d.as_secs_f64() {
            return Err(Error::SourceLimit(format!(
                "video longer than {}",
                crate::config::duration_string(d)
            )));
        }
        let mp = site.opts.max_src_megapixels;
        if mp > 0.0 && (probe.width as f64 * probe.height as f64) > mp * 1e6 {
            return Err(Error::SourceLimit(format!(
                "video resolution {}x{}",
                probe.width, probe.height
            )));
        }
        if self.info {
            // Keys in sorted order, like the image /info response.
            #[derive(serde::Serialize)]
            struct VideoInfo<'a> {
                cache_tag: String,
                #[serde(serialize_with = "crate::json::whole_f64")]
                duration: f64,
                format: &'a str,
                height: i32,
                width: i32,
            }
            return Ok(self.respond_json(&VideoInfo {
                cache_tag: cache_tag(&site.name, &self.path),
                duration: probe.duration,
                format: t.name(),
                height: probe.height,
                width: probe.width,
            }));
        }
        let at = if self.opts.video_pct > 0.0 {
            probe.duration * self.opts.video_pct / 100.0
        } else if self.opts.video_time < 0.0 {
            (probe.duration / 2.0).min(1.0)
        } else {
            self.opts.video_time
        };
        let png = ff.frame(&self.ctx, &input, at).await.map_err(bad)?;
        self.process(png, Type::Png, etag.to_owned(), result_key.to_owned())
            .await
    }

    /// Gives ffmpeg an open file, a presigned URL or a temp copy (kept alive by the second value).
    async fn media_input(
        &self,
        p: &str,
    ) -> Result<(media::Input, Option<tempfile::NamedTempFile>)> {
        let req = source::Request {
            path: p.to_owned(),
            header: self.hdr.clone(),
        };
        let mut input = media::Input::default();
        match self.site.source.media(&req).await? {
            MediaInput::File(f) => {
                input.file = Some(Arc::new(f));
                return Ok((input, None));
            }
            MediaInput::Url(u) => {
                input.url = u;
                return Ok((input, None));
            }
            MediaInput::None => {}
        }
        let (mut body, meta) = self.site.source.open(&req).await?;
        let limit = self.site.opts.max_video_bytes.0.max(0) as u64;
        if limit > 0 && meta.size.is_some_and(|s| s > limit) {
            return Err(Error::TooLarge);
        }
        let tmp = tempfile::Builder::new()
            .prefix("tiamat-src-")
            .tempfile_in(&self.h.temp_dir)?;
        let mut f = tokio::fs::File::from_std(tmp.reopen()?);
        let mut n = 0u64;
        while let Some(c) = body.chunk().await? {
            n += c.len() as u64;
            if limit > 0 && n > limit {
                return Err(Error::TooLarge);
            }
            tokio::io::AsyncWriteExt::write_all(&mut f, &c).await?;
        }
        tokio::io::AsyncWriteExt::flush(&mut f).await?;
        input.file = Some(Arc::new(tmp.reopen()?));
        Ok((input, Some(tmp)))
    }

    async fn watermark(&self) -> Result<Option<WatermarkSpec>> {
        let cfg = &self.site.opts.watermark;
        let uw = &self.opts.watermark;
        let enabled = if uw.set {
            !uw.disabled
        } else {
            cfg.enabled || !uw.text.is_empty() || !uw.image.is_empty()
        };
        let text = if !uw.image.is_empty() {
            String::new()
        } else if !uw.text.is_empty() {
            uw.text.clone()
        } else {
            cfg.text.clone()
        };
        if !enabled || (text.is_empty() && uw.image.is_empty() && cfg.image.is_empty()) {
            return Ok(None);
        }
        let mut spec = WatermarkSpec {
            image: None,
            text,
            font: cfg.font.clone(),
            color: urlopts::parse_hex_color(&cfg.color).unwrap_or(urlopts::Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            }),
            opacity: cfg.opacity,
            position: cfg.position.clone(),
            x: cfg.offset_x as f64,
            y: cfg.offset_y as f64,
            scale: cfg.scale,
            width: uw.width,
            height: uw.height,
            rotate: uw.rotate,
            shadow: uw.shadow,
        };
        if uw.width > 0 || uw.height > 0 {
            spec.scale = 0.0;
        }
        if uw.set {
            if uw.opacity > 0.0 {
                spec.opacity = uw.opacity;
            }
            if !uw.position.is_empty() {
                spec.position = uw.position.clone();
            }
            if uw.x != 0.0 || uw.y != 0.0 {
                (spec.x, spec.y) = (uw.x, uw.y);
            }
            if uw.scale > 0.0 {
                spec.scale = uw.scale;
            }
        }
        if spec.position.is_empty() {
            spec.position = "soea".into();
        }
        if spec.opacity <= 0.0 || spec.opacity > 1.0 {
            spec.opacity = 1.0;
        }
        if !spec.text.is_empty() {
            return Ok(Some(spec));
        }
        let site = self.site.clone();
        spec.image = Some(if uw.image.is_empty() {
            self.site
                .watermark_image(load_watermark(site, cfg.image.clone()))
                .await?
        } else {
            self.site
                .url_watermark(&uw.image, load_watermark(site, uw.image.clone()))
                .await?
        });
        Ok(Some(spec))
    }

    fn stream_raw(
        &self,
        body: SrcBody,
        head: Bytes,
        t: Type,
        meta: &Meta,
        etag: &str,
    ) -> Response<HttpBody> {
        let mut h = self.common_headers(etag, true);
        h.insert(header::CONTENT_TYPE, hv(t.mime()));
        if let Some(s) = meta.size.filter(|s| *s > 0) {
            h.insert(header::CONTENT_LENGTH, HeaderValue::from(s));
        }
        if t == Type::Svg {
            h.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(SVG_CSP),
            );
        }
        let body = if self.parts.method == Method::HEAD {
            HttpBody::empty()
        } else {
            let first = futures_util::stream::once(async move { Ok::<_, Error>(head) });
            let rest = futures_util::stream::unfold(body, |mut b| async move {
                match b.chunk().await {
                    Ok(Some(c)) => Some((Ok(c), b)),
                    Ok(None) => None,
                    Err(e) => Some((Err(e), b)),
                }
            });
            HttpBody::from_stream(futures_util::StreamExt::chain(first, rest))
        };
        let mut r = Response::new(body);
        *r.headers_mut() = h;
        r
    }

    fn respond(&self, data: impl Into<Bytes>, t: Type, etag: &str) -> Response<HttpBody> {
        let data: Bytes = data.into();
        let mut h = self.common_headers(etag, true);
        h.insert(header::CONTENT_TYPE, hv(t.mime()));
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(data.len()));
        let base = self.path.rsplit('/').next().unwrap_or_default();
        let name = format!("{}.{}", split_ext(base), t.name());
        h.insert(header::CONTENT_DISPOSITION, hv(&content_disposition(&name)));
        if t == Type::Svg {
            h.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(SVG_CSP),
            );
        }
        if self.site.opts.ai_label == "keep" {
            // A result cache hit carries the label in its XMP.
            let label = self.ai.clone().unwrap_or_else(|| provenance::detect(&data));
            if label.generated {
                h.insert("x-ai-generated", hv(&label.kind));
            }
        }
        let mut status = StatusCode::OK;
        if self.fallback
            && self.site.opts.fallback_status > 0
            && let Ok(s) = StatusCode::from_u16(self.site.opts.fallback_status as u16)
        {
            status = s;
        }
        let body = if self.parts.method == Method::HEAD {
            HttpBody::empty()
        } else {
            HttpBody::from(data)
        };
        let mut r = Response::new(body);
        *r.status_mut() = status;
        *r.headers_mut() = h;
        r
    }

    fn respond_json(&mut self, v: &impl serde::Serialize) -> Response<HttpBody> {
        self.vary = false;
        let mut h = self.common_headers("", true);
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let mut b = serde_json::to_vec(v).unwrap_or_default();
        b.push(b'\n');
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(b.len()));
        let body = if self.parts.method == Method::HEAD {
            HttpBody::empty()
        } else {
            HttpBody::from(b)
        };
        let mut r = Response::new(body);
        *r.headers_mut() = h;
        r
    }

    fn not_modified(&self, etag: &str) -> Response<HttpBody> {
        let mut r = Response::new(HttpBody::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        *r.headers_mut() = self.common_headers(etag, false);
        r
    }

    /// Whether forwarded client headers or cookies affect the response.
    fn private(&self) -> bool {
        self.client_dep && !self.site.opts.cookies_public
    }

    fn common_headers(&self, etag: &str, full: bool) -> HeaderMap {
        let mut h = HeaderMap::new();
        let o = &self.site.opts;
        let mut ttl = o.ttl.as_secs_i64();
        if self.fallback {
            ttl = o.ttl_fallback.as_secs_i64();
        } else if self.opts.max_age >= 0 {
            ttl = self.opts.max_age;
        }
        if self.opts.expires > 0 {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let left = self.opts.expires - now;
            if left < ttl {
                ttl = left.max(0);
            }
        }
        let mut browser_ttl = ttl;
        let bt = o.browser_ttl.as_secs_i64();
        if bt > 0 && !self.fallback && self.opts.max_age < 0 {
            browser_ttl = bt.min(ttl);
        }
        if self.private() {
            h.insert(
                header::CACHE_CONTROL,
                hv(&format!("private, max-age={browser_ttl}")),
            );
        } else {
            let mut cc = format!("public, max-age={browser_ttl}");
            // Stale directives would outlive exp:.
            if !self.fallback && self.opts.expires <= 0 {
                let v = o.stale_while_revalidate.as_secs_i64();
                if v > 0 {
                    cc += &format!(", stale-while-revalidate={v}");
                }
                let v = o.stale_if_error.as_secs_i64();
                if v > 0 {
                    cc += &format!(", stale-if-error={v}");
                }
                if o.immutable {
                    cc += ", immutable";
                }
            }
            h.insert(header::CACHE_CONTROL, hv(&cc));
            // CDN-Cache-Control is edge only; browsers use browser_ttl.
            h.insert("cdn-cache-control", hv(&format!("max-age={ttl}")));
            if !o.cache_tag_header.is_empty()
                && let Ok(name) = HeaderName::try_from(o.cache_tag_header.as_str())
            {
                let mut tags = format!(
                    "tiamat,site:{},{}",
                    self.site.name,
                    cache_tag(&self.site.name, &self.path)
                );
                if self.fallback {
                    tags += ",fallback";
                }
                h.insert(name, hv(&tags));
            }
        }
        if !etag.is_empty() {
            h.insert(header::ETAG, hv(etag));
        }
        if let Some(lm) = self.src_meta.last_modified
            && !self.fallback
        {
            h.insert(header::LAST_MODIFIED, hv(&httpdate::fmt_http_date(lm)));
        }
        if self.vary {
            h.append(header::VARY, HeaderValue::from_static("Accept"));
        }
        if !o.cors_origin.is_empty() {
            h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, hv(&o.cors_origin));
        }
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if !full {
            return h;
        }
        for name in &o.forward_response_headers {
            if tenant::blocked_response_header(name) {
                continue;
            }
            let Ok(n) = HeaderName::try_from(name.as_str()) else {
                continue;
            };
            let vals: Vec<HeaderValue> = self.src_meta.header.get_all(&n).iter().cloned().collect();
            if !vals.is_empty() {
                h.remove(&n);
                for v in vals {
                    h.append(n.clone(), v);
                }
            }
        }
        for (k, v) in &o.response_headers {
            if !tenant::blocked_response_header(k)
                && let (Ok(k), Ok(v)) = (
                    HeaderName::try_from(k.as_str()),
                    HeaderValue::try_from(v.as_str()),
                )
            {
                h.insert(k, v);
            }
        }
        h
    }

    fn fail(&self, err: &Error) -> Response<HttpBody> {
        let (status, msg): (u16, String) = match err {
            Error::BadSignature => (403, "invalid signature".into()),
            Error::Forbidden => (403, "forbidden".into()),
            Error::InvalidUrl(_) | Error::InvalidPath => (400, err.to_string()),
            Error::NotFound | Error::Expired => (404, "not found".into()),
            Error::TooLarge => (413, "source file too large".into()),
            Error::Unsupported => (422, "unsupported source format".into()),
            Error::SourceLimit(_) => (422, err.to_string()),
            // Decoder output may hold paths or presigned URLs: log only.
            Error::BadSource(_) => (422, "cannot decode source image".into()),
            Error::QueueFull => (429, "too many requests".into()),
            Error::Timeout => (504, "processing timeout".into()),
            Error::Canceled => (499, "client closed request".into()),
            Error::PrivateNetwork | Error::CrossOriginRedirect => {
                (502, "origin not allowed".into())
            }
            Error::Internal(_) => (500, "internal error".into()),
        };
        let mut r = text_response(StatusCode::from_u16(status).unwrap(), &msg);
        let cc = if status < 500 && status != 429 {
            let scope = if self.private() { "private" } else { "public" };
            format!(
                "{scope}, max-age={}",
                self.site.opts.ttl_error.as_secs_i64()
            )
        } else {
            "no-store".into()
        };
        r.headers_mut().insert(header::CACHE_CONTROL, hv(&cc));
        r
    }
}

async fn load_watermark(site: Arc<Site>, p: String) -> Result<crate::vips::SharedImage> {
    let clean = source::clean_path(&p)?;
    let fetch = async {
        let (mut body, meta) = site
            .source
            .open(&source::Request {
                path: clean,
                header: site.source_headers(&HeaderMap::new()).0,
            })
            .await?;
        source::read_all(&mut body, Bytes::new(), meta.size, 10 << 20).await
    };
    let data = tokio::time::timeout(Duration::from_secs(15), fetch)
        .await
        .map_err(|_| Error::Internal("watermark fetch timeout".into()))??;
    tokio::task::spawn_blocking(move || process::load_watermark(&data, &site.opts))
        .await
        .map_err(Error::internal)?
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn etags() {
        assert!(etag_match("W/\"abc\"", "W/\"abc\""));
        assert!(etag_match("\"x\", \"abc\"", "W/\"abc\""));
        assert!(etag_match("*", "W/\"abc\""));
        assert!(!etag_match("", "W/\"abc\""));
        assert!(!etag_match("\"abd\"", "W/\"abc\""));
    }

    #[test]
    fn disposition() {
        assert_eq!(
            content_disposition("photo.webp"),
            "inline; filename=photo.webp"
        );
        assert_eq!(
            content_disposition("my photo.webp"),
            "inline; filename=\"my photo.webp\""
        );
        assert_eq!(
            content_disposition("café.webp"),
            "inline; filename*=utf-8''caf%C3%A9.webp"
        );
    }

    #[test]
    fn negotiation() {
        let auto = vec!["avif".to_string(), "webp".to_string()];
        assert_eq!(
            negotiate("image/avif,image/webp,*/*", &auto),
            vec![Type::Avif, Type::WebP]
        );
        assert_eq!(negotiate("image/webp", &auto), vec![Type::WebP]);
        assert!(negotiate("*/*", &auto).is_empty());
    }
}
