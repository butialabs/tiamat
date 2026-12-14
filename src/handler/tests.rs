use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use super::*;
use crate::config;
use crate::urlopts::Key;
use crate::vips::{self, Image, LoadOptions, SaveOptions};

const SIGN_KEY: &str = "943b421c9eb07c830af81030552c86009268de4e532ba2ee2eab8247c6da0881";
const SIGN_SALT: &str = "520f986b998545b4785e0defbc4f3c1203f22de2374a3d53cb7a7fe9fea309c5";
const ENC_KEY: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

struct Env {
    h: Arc<Handler>,
    last_req: Arc<Mutex<Option<HeaderMap>>>,
    origin_url: String,
    cache_dir: tempfile::TempDir,
    ai_root: tempfile::TempDir,
    _tmp: tempfile::TempDir,
}

struct Resp {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

impl Resp {
    fn h(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).trim().to_owned()
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/site-local")
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn key() -> Key {
    Key {
        key: unhex(SIGN_KEY),
        salt: unhex(SIGN_SALT),
    }
}

fn signed_path(p: &str) -> String {
    format!("/{}{p}", urlopts::sign(&key(), p))
}

fn enc_path(src: &str) -> String {
    format!("enc/{}", urlopts::encrypt(&unhex(ENC_KEY), src).unwrap())
}

fn dims(b: &[u8]) -> (i32, i32) {
    let img = Image::load(Type::detect(b), b, LoadOptions::default()).expect("decode result");
    (img.width(), img.height())
}

fn has_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A JPEG with an AI DigitalSourceType in XMP, as image generators do.
fn make_ai_fixture(jpeg: &[u8]) -> tempfile::TempDir {
    let mut img = Image::load(Type::Jpeg, jpeg, LoadOptions::default()).unwrap();
    img.set_blob(
        "xmp-data",
        &provenance::xmp(
            &Label {
                generated: true,
                kind: "trainedAlgorithmicMedia".into(),
                ..Default::default()
            },
            "",
        ),
    );
    let data = img
        .save(
            Type::Jpeg,
            SaveOptions {
                quality: 90,
                keep: vips::keep::ALL,
                ..Default::default()
            },
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("gen.jpg"), data).unwrap();
    std::fs::write(dir.path().join("real.jpg"), jpeg).unwrap();
    // JPEG magic followed by garbage: detected as JPEG, fails to decode.
    let mut bad = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bad.extend([0u8; 64]);
    std::fs::write(dir.path().join("bad.jpg"), bad).unwrap();
    dir
}

async fn setup() -> Env {
    vips::init().unwrap();
    let root = root();
    let jpeg = Bytes::from(std::fs::read(root.join("samples/example.jpg")).unwrap());
    let last_req = Arc::new(Mutex::new(None));

    let lr = last_req.clone();
    let origin = axum::Router::new().fallback(move |r: Request<axum::body::Body>| {
        let (lr, jpeg) = (lr.clone(), jpeg.clone());
        async move {
            *lr.lock().unwrap() = Some(r.headers().clone());
            if r.uri().path() != "/media/photo.jpg" {
                return Response::builder()
                    .status(404)
                    .body(axum::body::Body::from("404 page not found"))
                    .unwrap();
            }
            Response::builder()
                .header("set-cookie", "origin=secret")
                .header("x-robots-tag", "noindex")
                .header("etag", "\"v1\"")
                .body(axum::body::Body::from(jpeg))
                .unwrap()
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, origin).await.unwrap() });

    let ai_root = make_ai_fixture(&std::fs::read(root.join("samples/example.jpg")).unwrap());
    let cache_dir = tempfile::tempdir().unwrap();
    let (r, c, a) = (
        root.display(),
        cache_dir.path().display(),
        ai_root.path().display(),
    );
    let yaml = format!(
        r#"
server: {{ timeout: 30s }}
defaults:
  auto_formats: [avif, webp]
  gif_to_mp4: true
sites:
  - name: open
    hosts: ["i.teste.com"]
    path_prefix: /i
    source: {{ type: local, root: "{r}" }}
    signing: {{ allow_unsigned: true }}
    cache: {{ type: disk, dir: "{c}" }}
    options:
      fallback: samples/noface.jpg
      fallback_status: 404
      ttl_fallback: 60
  - name: signed
    hosts: ["i.site.com"]
    source: {{ type: local, root: "{r}" }}
    signing: {{ keys: [{{ key: "{SIGN_KEY}", salt: "{SIGN_SALT}" }}] }}
    encryption: {{ key: "{ENC_KEY}", required: true }}
    options:
      allowed_sizes: ["300x200"]
      watermark: {{ enabled: true, image: wm/logo.png, opacity: 0.5, scale: 0.3 }}
  - name: remote
    hosts: ["i.remote.com"]
    source: {{ type: http, base_url: "{origin_url}/media", allow_private_networks: true }}
    signing: {{ allow_unsigned: true }}
    options:
      auto_formats: []
      source_headers: {{ X-Api-Key: "k1" }}
      forward_request_headers: [Authorization]
      forward_cookies: true
      forward_response_headers: [X-Robots-Tag, Set-Cookie]
  - name: ai
    hosts: ["i.ai.com"]
    source: {{ type: local, root: "{a}" }}
    signing: {{ allow_unsigned: true }}
  - name: ai-strip
    hosts: ["i.aistrip.com"]
    source: {{ type: local, root: "{a}" }}
    signing: {{ allow_unsigned: true }}
    options: {{ ai_label: strip }}
  - name: wm-missing
    hosts: ["i.wm.com"]
    source: {{ type: local, root: "{a}" }}
    signing: {{ allow_unsigned: true }}
    options:
      watermark: {{ enabled: true, image: wm/later.png, opacity: 1, scale: 0.5 }}
  - name: auth-only
    hosts: ["i.auth.com"]
    source: {{ type: http, base_url: "{origin_url}/media", allow_private_networks: true }}
    signing: {{ allow_unsigned: true }}
    options:
      auto_formats: []
      forward_request_headers: [Authorization]
"#
    );
    let cfg = config::parse(&yaml).unwrap();
    let router = Router::build(&cfg).await.unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let td = tmp.path().display().to_string();
    let ff = has_ffmpeg()
        .then(|| Arc::new(FFmpeg::new("ffmpeg", "ffprobe", &td, 2).with_gifsicle("gifsicle")));
    let h = Arc::new(Handler::new(
        router,
        Arc::new(Workers::new(4, 10)),
        ff,
        Duration::from_secs(30),
        &td,
    ));
    Env {
        h,
        last_req,
        origin_url,
        cache_dir,
        ai_root,
        _tmp: tmp,
    }
}

impl Env {
    async fn get(&self, host: &str, path: &str, hdr: &[(&str, &str)]) -> Resp {
        let mut b = Request::builder().uri(path).header("host", host);
        for (k, v) in hdr {
            b = b.header(*k, *v);
        }
        let resp = self.h.clone().serve(b.body(()).unwrap()).await;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        Resp {
            status,
            headers,
            body,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn imgproxy_source_urls() {
    use base64::Engine;
    let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
    let e = setup().await;
    let src = format!("{}/media/photo.jpg", e.origin_url);
    let rel = e.get("i.remote.com", "/_/w:100/photo.jpg", &[]).await;
    assert_eq!(rel.status, 200, "{}", rel.text());
    assert_ne!(rel.h("cache-tag"), "");
    for p in [
        format!("/_/w:100/plain/{src}"),
        format!("/_/w:100/{}", b64(&src)),
    ] {
        let w = e.get("i.remote.com", &p, &[]).await;
        assert_eq!(w.status, 200, "{p}: {}", w.text());
        assert_eq!(w.h("cache-tag"), rel.h("cache-tag"), "{p}");
        assert_eq!(w.h("etag"), rel.h("etag"), "{p}");
    }
    let other = "http://example.com/media/photo.jpg";
    for p in [
        format!("/_/w:100/plain/{other}"),
        format!("/_/w:100/{}", b64(other)),
    ] {
        assert_eq!(e.get("i.remote.com", &p, &[]).await.status, 400, "{p}");
    }
    let p = "/i/_/w:100/plain/local:///samples/example.jpg@jpg";
    let w = e.get("i.teste.com", p, &[]).await;
    assert_eq!(w.status, 200, "{}", w.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn resize_and_negotiation() {
    let e = setup().await;
    let w = e
        .get(
            "i.teste.com",
            "/i/_/rs:fill:300:200/samples/example.jpg",
            &[],
        )
        .await;
    assert_eq!(
        (w.status, w.h("content-type")),
        (200, "image/jpeg"),
        "{}",
        w.text()
    );
    assert_eq!(dims(&w.body), (300, 200));
    assert!(w.h("vary").contains("Accept"));

    let w = e
        .get(
            "i.teste.com",
            "/i/_/w:100/samples/example.jpg",
            &[("accept", "image/avif,image/webp,*/*")],
        )
        .await;
    assert_eq!(w.h("content-type"), "image/avif");
    let w = e
        .get(
            "i.teste.com",
            "/i/_/w:100/samples/example.jpg",
            &[("accept", "image/webp,*/*")],
        )
        .await;
    assert_eq!(w.h("content-type"), "image/webp");
    let w = e
        .get(
            "i.teste.com",
            "/i/_/w:100/samples/example.jpg@png",
            &[("accept", "image/avif")],
        )
        .await;
    assert_eq!((w.h("content-type"), w.h("vary")), ("image/png", ""));
}

#[tokio::test(flavor = "multi_thread")]
async fn conditional_and_cache() {
    let e = setup().await;
    let w = e
        .get("i.teste.com", "/i/_/w:120/samples/example.jpg", &[])
        .await;
    let etag = w.h("etag").to_owned();
    assert!(w.status == 200 && !etag.is_empty());
    let c = e
        .get(
            "i.teste.com",
            "/i/_/w:120/samples/example.jpg",
            &[("if-none-match", &etag)],
        )
        .await;
    assert_eq!(c.status, 304);
    // The disk cache is written asynchronously.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let n = walk(e.cache_dir.path());
        if n > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "result was not written to the disk cache"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let w2 = e
        .get("i.teste.com", "/i/_/w:120/samples/example.jpg", &[])
        .await;
    assert_eq!(w.body, w2.body, "cached response differs");
    assert_eq!(w2.h("etag"), etag);
}

fn walk(p: &std::path::Path) -> usize {
    std::fs::read_dir(p)
        .map(|rd| {
            rd.flatten()
                .map(|d| {
                    if d.path().is_dir() {
                        walk(&d.path())
                    } else {
                        1
                    }
                })
                .sum()
        })
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn security() {
    let e = setup().await;
    let cases = [
        (
            "unknown.com",
            "/_/w:100/samples/example.jpg".to_string(),
            404,
        ),
        (
            "i.teste.com",
            "/i/_/w:100/samples/%2e%2e/%2e%2e/%2e%2e/Cargo.toml".into(),
            400,
        ),
        (
            "i.teste.com",
            "/i/_/w:100/samples/..%2f..%2f..%2fCargo.toml".into(),
            400,
        ),
        ("i.teste.com", "/i/_/nope:1/samples/example.jpg".into(), 400),
        ("i.teste.com", "/i/_/w:100/samples/bomb.png".into(), 422),
        ("i.teste.com", "/i/_/w:100/samples/bomb2.png".into(), 422),
        (
            "i.teste.com",
            "/i/_/exp:1000/samples/example.jpg".into(),
            404,
        ),
        ("i.teste.com", "/i/_/raw:1/samples/example.jpg".into(), 400),
        ("i.site.com", "/_/w:100/samples/example.jpg".into(), 403),
        (
            "i.site.com",
            signed_path("/rs:fill:300:200/samples/example.jpg"),
            400,
        ),
        (
            "i.site.com",
            signed_path(&format!(
                "/rs:fill:640:480/{}",
                enc_path("samples/example.jpg")
            )),
            400,
        ),
    ];
    for (host, path, code) in cases {
        let w = e.get(host, &path, &[]).await;
        assert_eq!(w.status, code, "{host}{path}: {}", w.text());
    }
    let p = signed_path(&format!(
        "/rs:fill:300:200/{}",
        enc_path("samples/example.jpg")
    ));
    let w = e
        .get("i.site.com", &p.replacen("rs:fill", "rs:fit", 1), &[])
        .await;
    assert_eq!(w.status, 403, "tampered URL");
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_encrypted_watermark() {
    let e = setup().await;
    let p = signed_path(&format!(
        "/rs:fill:300:200/{}@png",
        enc_path("samples/example.jpg")
    ));
    let w = e.get("i.site.com", &p, &[]).await;
    assert_eq!(w.status, 200, "{}", w.text());
    assert_eq!(dims(&w.body), (300, 200));
    let p2 = signed_path(&format!(
        "/rs:fill:300:200/wm:0/{}@png",
        enc_path("samples/example.jpg")
    ));
    let w2 = e.get("i.site.com", &p2, &[]).await;
    assert!(
        w2.status == 200 && w.body != w2.body,
        "watermark had no effect ({})",
        w2.status
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fallback() {
    let e = setup().await;
    let w = e
        .get("i.teste.com", "/i/_/w:100/samples/missing.jpg", &[])
        .await;
    assert_eq!((w.status, w.h("content-type")), (404, "image/jpeg"));
    assert_eq!(w.h("cache-control"), "public, max-age=60");
}

#[tokio::test(flavor = "multi_thread")]
async fn http_source_headers() {
    let e = setup().await;
    let w = e
        .get(
            "i.remote.com",
            "/_/w:100/photo.jpg",
            &[
                ("authorization", "Bearer abc"),
                ("cookie", "sess=1"),
                ("x-other", "no"),
            ],
        )
        .await;
    assert_eq!(w.status, 200, "{}", w.text());
    let h = e.last_req.lock().unwrap().clone().unwrap();
    assert_eq!(h["x-api-key"], "k1");
    assert_eq!(h["authorization"], "Bearer abc");
    assert_eq!(h["cookie"], "sess=1");
    assert!(h.get("x-other").is_none(), "unlisted header forwarded");
    assert_eq!(w.h("x-robots-tag"), "noindex");
    assert_eq!(w.h("set-cookie"), "", "Set-Cookie leaked to the client");
    assert!(
        w.h("cache-control").starts_with("private"),
        "{}",
        w.h("cache-control")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn media_formats() {
    let e = setup().await;
    if e.h.ffmpeg.is_none() {
        eprintln!("ffmpeg not installed, skipping");
        return;
    }
    for (path, ctype) in [
        ("/i/_/w:200/samples/doc.pdf@png", "image/png"),
        ("/i/_/w:200/pg:2/samples/doc.pdf@jpg", "image/jpeg"),
        ("/i/_/w:200/samples/art.psd@png", "image/png"),
        ("/i/_/w:200/vt:3/samples/video.mp4@jpg", "image/jpeg"),
        ("/i/_/w:120/samples/earth.gif@mp4", "video/mp4"),
        ("/i/_/w:120/samples/earth.gif@webm", "video/webm"),
        ("/i/_/rs:fill:120:80/samples/earth.gif@gif", "image/gif"),
        ("/i/_/w:120/samples/earth.gif@webp", "image/webp"),
        ("/i/_/samples/logo.svg", "image/svg+xml"),
    ] {
        let w = e.get("i.teste.com", path, &[]).await;
        assert_eq!(
            (w.status, w.h("content-type")),
            (200, ctype),
            "{path}: {}",
            w.text().chars().take(200).collect::<String>()
        );
    }
    let w = e
        .get("i.teste.com", "/i/info/_/samples/person.jpg", &[])
        .await;
    let v: serde_json::Value = serde_json::from_slice(&w.body).unwrap();
    assert_eq!(v["width"], 1600, "{v}");
    assert!(!v["faces"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn format_query() {
    let e = setup().await;
    for (path, ctype, code) in [
        ("/i/_/w:100/samples/example.jpg?fmt=avif", "image/avif", 200),
        ("/i/_/w:100/samples/example.jpg?fmt=webp", "image/webp", 200),
        ("/i/_/w:100/samples/example.jpg?fmt=orig", "image/jpeg", 200),
        (
            "/i/_/w:100/samples/example.jpg@png?fmt=avif",
            "image/png",
            200,
        ),
        ("/i/_/w:100/samples/example.jpg?fmt=jxl", "", 400),
        ("/i/_/w:100/samples/example.jpg?x=1", "", 400),
        ("/i/_/w:100/samples/example.jpg?fmt=webp&utm=1", "", 400),
    ] {
        // Accept says AVIF; ?fmt= must win because the CDN already decided.
        let w = e
            .get("i.teste.com", path, &[("accept", "image/avif,image/webp")])
            .await;
        assert_eq!(w.status, code, "{path}");
        if !ctype.is_empty() {
            assert_eq!(w.h("content-type"), ctype, "{path}");
        }
        if code == 200 {
            assert_eq!(w.h("vary"), "", "{path}: Vary must be absent with ?fmt=");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cdn_headers() {
    let e = setup().await;
    let a = e
        .get("i.teste.com", "/i/_/w:100/samples/example.jpg", &[])
        .await;
    let b = e
        .get("i.teste.com", "/i/_/rs:fill:50:50/samples/example.jpg", &[])
        .await;
    let c = e
        .get("i.teste.com", "/i/_/w:100/samples/person.jpg", &[])
        .await;
    let cc = a.h("cache-control");
    for want in [
        "public",
        "max-age=31536000",
        "stale-while-revalidate=86400",
        "stale-if-error=604800",
    ] {
        assert!(cc.contains(want), "Cache-Control {cc:?} missing {want:?}");
    }
    assert_eq!(a.h("cdn-cache-control"), "max-age=31536000");
    let (ta, tb, tc) = (a.h("cache-tag"), b.h("cache-tag"), c.h("cache-tag"));
    assert!(
        !ta.is_empty() && ta == tb && ta != tc && ta.contains("site:open"),
        "{ta} {tb} {tc}"
    );
    assert!(ta.contains(&cache_tag("open", "samples/example.jpg")));
    let lm = a.h("last-modified").to_owned();
    assert!(!lm.is_empty(), "missing Last-Modified");
    let w = e
        .get(
            "i.teste.com",
            "/i/_/w:100/samples/example.jpg",
            &[("if-modified-since", &lm)],
        )
        .await;
    assert_eq!(w.status, 304);
    let fb = e
        .get("i.teste.com", "/i/_/w:100/samples/missing.jpg", &[])
        .await;
    assert!(fb.h("cache-tag").contains("fallback") && !fb.h("cache-control").contains("stale"));
    let w = e
        .get("i.teste.com", "/i/_/nope:1/samples/example.jpg", &[])
        .await;
    assert!(w.h("cache-tag").is_empty() && w.h("cdn-cache-control").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn ai_label() {
    let e = setup().await;
    for f in ["", "@webp", "@png", "@avif"] {
        let w = e
            .get("i.ai.com", &format!("/_/w:200/gen.jpg{f}"), &[])
            .await;
        assert_eq!(w.status, 200, "{f}: {}", w.text());
        assert_eq!(w.h("x-ai-generated"), "trainedAlgorithmicMedia", "{f}");
        assert!(
            provenance::detect(&w.body).generated,
            "{f}: AI label (XMP) lost"
        );
    }
    let w = e.get("i.ai.com", "/_/w:200/real.jpg", &[]).await;
    assert!(w.h("x-ai-generated").is_empty() && !provenance::detect(&w.body).generated);
    let w = e.get("i.aistrip.com", "/_/w:200/gen.jpg", &[]).await;
    assert!(w.h("x-ai-generated").is_empty() && !provenance::detect(&w.body).generated);
    let w = e.get("i.ai.com", "/info/_/gen.jpg", &[]).await;
    let v: serde_json::Value = serde_json::from_slice(&w.body).unwrap();
    assert_eq!(v["ai"]["generated"], true, "{v}");
    assert!(!v["cache_tag"].as_str().unwrap_or_default().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn forwarded_credential_is_private() {
    let e = setup().await;
    let w = e
        .get(
            "i.auth.com",
            "/_/w:100/photo.jpg",
            &[("authorization", "Bearer dummy")],
        )
        .await;
    assert_eq!(w.status, 200, "{}", w.text());
    assert!(w.h("cache-control").starts_with("private"));
    assert!(w.h("cdn-cache-control").is_empty() && w.h("cache-tag").is_empty());
    let w = e.get("i.auth.com", "/_/w:100/photo.jpg", &[]).await;
    assert!(
        w.h("cache-control").starts_with("public"),
        "{}",
        w.h("cache-control")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expiring_url_has_no_stale_directives() {
    let e = setup().await;
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 60;
    let w = e
        .get(
            "i.teste.com",
            &format!("/i/_/exp:{exp}/w:100/samples/example.jpg"),
            &[],
        )
        .await;
    assert!(
        w.status == 200 && !w.h("cache-control").contains("stale-"),
        "{} {}",
        w.status,
        w.h("cache-control")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn info_signature_is_domain_separated() {
    let e = setup().await;
    let enc = enc_path("samples/example.jpg");
    let info = format!(
        "/info/{}/{enc}",
        urlopts::sign(&key(), &format!("{INFO_SIGN_PREFIX}/{enc}"))
    );
    let w = e.get("i.site.com", &info, &[]).await;
    assert_eq!(
        (w.status, w.h("content-type")),
        (200, "application/json"),
        "{}",
        w.text()
    );
    let old = urlopts::sign(&key(), &format!("/info/{enc}"));
    assert_eq!(
        e.get("i.site.com", &format!("/info/{old}/{enc}"), &[])
            .await
            .status,
        403
    );
    let info_sig = urlopts::sign(&key(), &format!("{INFO_SIGN_PREFIX}/{enc}"));
    assert_eq!(
        e.get("i.site.com", &format!("/{info_sig}/info/{enc}"), &[])
            .await
            .status,
        403
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn watermark_fails_closed_and_retries() {
    let e = setup().await;
    tenant::WATERMARK_RETRY_MS.store(0, Ordering::Relaxed);
    let w = e.get("i.wm.com", "/_/w:100/real.jpg@png", &[]).await;
    assert_eq!((w.status, w.h("cache-control")), (500, "no-store"));
    // The watermark appears: the next request retries and succeeds.
    let wm = e.ai_root.path().join("wm");
    std::fs::create_dir_all(&wm).unwrap();
    std::fs::copy(root().join("wm/logo.png"), wm.join("later.png")).unwrap();
    let with = e.get("i.wm.com", "/_/w:100/real.jpg@png", &[]).await;
    let without = e.get("i.wm.com", "/_/w:100/wm:0/real.jpg@png", &[]).await;
    assert!(
        with.status == 200 && with.body != without.body,
        "watermark not applied: {}",
        with.status
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn watermark_from_url() {
    use base64::Engine;
    let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
    let e = setup().await;
    let get = async |o: &str| {
        let p = format!("/i/_/w:200/{o}samples/example.jpg@png");
        e.get("i.teste.com", &p, &[]).await
    };
    let logo = format!("wmu:{}/", b64("wm/logo.png"));
    let plain = get("").await;
    let with = get(&logo).await;
    assert_eq!(with.status, 200, "{}", with.text());
    assert_ne!(with.body, plain.body);
    assert_ne!(with.h("etag"), plain.h("etag"));
    let abs = get(&format!("wmu:{}/", b64("local:///wm/logo.png"))).await;
    assert_eq!(abs.body, with.body);
    assert_eq!(get(&format!("{logo}wmt:VGlhbWF0/")).await.body, with.body);
    for o in [format!("wm:0/{logo}"), "wmt:VGlhbWF0/wm:0/".into()] {
        assert_eq!(get(&o).await.body, plain.body, "{o}");
    }
    for (src, status) in [
        ("wm/none.png", 404),
        ("../Cargo.toml", 400),
        ("https://evil.com/logo.png", 400),
        ("samples/video.mp4", 422),
        ("samples/bomb.png", 422),
    ] {
        let w = get(&format!("wmu:{}/", b64(src))).await;
        assert_eq!(w.status, status, "{src}: {}", w.text());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_change_changes_etag() {
    let e = setup().await;
    let a = e.get("i.ai.com", "/_/w:100/real.jpg", &[]).await;
    let b = e.get("i.aistrip.com", "/_/w:100/real.jpg", &[]).await;
    assert!(!a.h("etag").is_empty() && a.h("etag") != b.h("etag"));
}

#[tokio::test(flavor = "multi_thread")]
async fn decode_error_is_generic() {
    let e = setup().await;
    let w = e.get("i.ai.com", "/_/w:100/bad.jpg", &[]).await;
    assert_eq!(
        (w.status, w.text().as_str()),
        (422, "cannot decode source image")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn method_and_unknown_site() {
    let e = setup().await;
    let r =
        e.h.clone()
            .serve(
                Request::builder()
                    .method("POST")
                    .uri("/x")
                    .header("host", "i.teste.com")
                    .body(())
                    .unwrap(),
            )
            .await;
    assert_eq!(r.status(), 405);
    assert_eq!(r.headers()["allow"], "GET, HEAD");
    let w = e.get("nope.com", "/x", &[]).await;
    assert_eq!((w.status, w.h("cache-control")), (404, "no-store"));
}
