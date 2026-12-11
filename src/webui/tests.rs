use std::sync::Once;

use tower::ServiceExt;

use super::auth::{MAX_FAILURES, SESSION_COOKIE};
use super::*;

const TEST_PASSWORD: &str = "correct horse battery";

fn set_env() {
    static ONCE: Once = Once::new();
    // SAFETY: set once before any test reads these variables.
    ONCE.call_once(|| unsafe {
        std::env::set_var("UI_KEY", "abcd");
        std::env::set_var("UI_SALT", "ef01");
    });
}

fn test_config(root: &str) -> String {
    format!(
        r#"server:
  listen: ":8080"   # main port

sites:
  - name: local
    hosts: ["img.test"]
    source: {{ type: local, root: {root} }}
    signing:
      keys:
        - key: ${{UI_KEY}}
          salt: ${{UI_SALT}}
"#
    )
}

struct Env {
    app: Router,
    path: String,
    cookie: Option<String>,
    h: Arc<Handler>,
    _dir: tempfile::TempDir,
}

struct Resp {
    status: u16,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn h(&self, n: &str) -> &str {
        self.headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }
}

async fn new_env() -> Env {
    set_env();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tiamat.yaml").display().to_string();
    std::fs::write(&path, test_config(&dir.path().display().to_string())).unwrap();
    let h = Arc::new(Handler::new(
        SiteRouter::default(),
        Arc::new(Workers::new(2, 4)),
        None,
        Duration::from_secs(10),
        &std::env::temp_dir().display().to_string(),
    ));
    let opts = Options {
        password: TEST_PASSWORD.into(),
        config_path: path.clone(),
        applier: Some(Arc::new(Applier::new(h.clone(), Duration::ZERO))),
        ..Default::default()
    };
    Env {
        app: app(Arc::new(opts)),
        path,
        cookie: None,
        h,
        _dir: dir,
    }
}

impl Env {
    async fn send(&self, method: &str, target: &str, body: &str, hdr: &[(&str, &str)]) -> Resp {
        let mut b = axum::http::Request::builder()
            .method(method)
            .uri(target)
            .header("host", "ui.test");
        for (k, v) in hdr {
            b = b.header(*k, *v);
        }
        if let Some(c) = &self.cookie {
            b = b.header("cookie", c);
        }
        let resp = self
            .app
            .clone()
            .oneshot(b.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        Resp {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    async fn login(&mut self) {
        let form = format!(
            "password={}",
            url::form_urlencoded::byte_serialize(TEST_PASSWORD.as_bytes()).collect::<String>()
        );
        let w = self
            .send(
                "POST",
                "/login",
                &form,
                &[("content-type", "application/x-www-form-urlencoded")],
            )
            .await;
        assert_eq!(w.status, 303, "login");
        let sc = w.h("set-cookie").to_owned();
        assert!(
            sc.contains("HttpOnly") && sc.contains("SameSite=Strict"),
            "cookie flags: {sc}"
        );
        self.cookie = Some(sc.split(';').next().unwrap().to_owned());
    }

    async fn post(&self, path: &str, v: Value) -> Resp {
        self.send(
            "POST",
            path,
            &v.to_string(),
            &[
                ("content-type", "application/json"),
                ("x-tiamat-csrf", "1"),
                ("origin", "http://ui.test"),
            ],
        )
        .await
    }
}

#[test]
fn from_env() {
    let vars = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    };
    let o = Options::from_vars(vars(&[("TIAMAT_WEBUI", "")])).unwrap();
    assert!(!o.enabled && o.listen == ":8081");
    assert!(
        Options::from_vars(vars(&[
            ("TIAMAT_WEBUI", "1"),
            ("TIAMAT_WEBUI_PASSWORD", "short")
        ]))
        .is_err()
    );
    let o = Options::from_vars(vars(&[
        ("TIAMAT_WEBUI", "1"),
        ("TIAMAT_WEBUI_PASSWORD", TEST_PASSWORD),
        ("TIAMAT_WEBUI_LISTEN", "127.0.0.1:9000"),
    ]))
    .unwrap();
    assert!(o.enabled && o.listen == "127.0.0.1:9000");
    assert!(Options::from_vars(vars(&[("TIAMAT_WEBUI", "maybe")])).is_err());
}

#[tokio::test]
async fn auth() {
    let mut e = new_env().await;
    let w = e.send("GET", "/", "", &[]).await;
    assert_eq!((w.status, w.h("location")), (303, "/login"));
    assert_eq!(e.send("GET", "/api/config", "", &[]).await.status, 401);
    e.cookie = Some(format!("{SESSION_COOKIE}=9999999999.forged"));
    assert_eq!(
        e.send("GET", "/api/config", "", &[]).await.status,
        401,
        "forged cookie"
    );
    e.cookie = None;

    let form = [("content-type", "application/x-www-form-urlencoded")];
    for i in 0..MAX_FAILURES {
        assert_eq!(
            e.send("POST", "/login", "password=nope", &form)
                .await
                .status,
            401,
            "attempt {i}"
        );
    }
    let good = format!(
        "password={}",
        url::form_urlencoded::byte_serialize(TEST_PASSWORD.as_bytes()).collect::<String>()
    );
    assert_eq!(
        e.send("POST", "/login", &good, &form).await.status,
        429,
        "rate limit"
    );

    let mut e2 = new_env().await;
    e2.login().await;
    assert_eq!(e2.send("GET", "/api/config", "", &[]).await.status, 200);
    assert_eq!(
        e2.send("POST", "/api/draft", r#"{"yaml":""}"#, &[])
            .await
            .status,
        403,
        "missing CSRF header"
    );
    let w = e2
        .send(
            "POST",
            "/api/draft",
            r#"{"yaml":""}"#,
            &[("x-tiamat-csrf", "1"), ("origin", "https://evil.test")],
        )
        .await;
    assert_eq!(w.status, 403, "cross origin");
    let w = e2.send("GET", "/", "", &[]).await;
    assert!(w.h("content-security-policy").contains("script-src 'self'"));
    assert!(w.body.contains(&e2.path), "page shows the config path");
    let w = e2.send("GET", "/static/app.js", "", &[]).await;
    assert_eq!(w.status, 200);
    assert!(w.h("content-type").starts_with("text/javascript"));
}

#[tokio::test]
async fn config_masks_secrets() {
    let mut e = new_env().await;
    e.login().await;
    let w = e.send("GET", "/api/config", "", &[]).await;
    assert!(
        !w.body.contains("\"abcd\"") && w.body.contains("${UI_KEY}") && w.body.contains(MASK),
        "{}",
        w.body
    );
    let v: Value = serde_json::from_str(&w.body).unwrap();
    assert!(
        v["schema"]["options"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    assert_eq!(v["builtin"]["server"]["timeout"], "20s");
}

#[tokio::test]
async fn draft_and_save() {
    let mut e = new_env().await;
    e.login().await;
    let orig = std::fs::read_to_string(&e.path).unwrap();
    let base = hash_of(orig.as_bytes());

    let w = e
        .post("/api/draft", json!({"yaml": orig, "ops": [{"op": "set", "path": ["sites", 0, "options", "quality"], "value": 101}]}))
        .await;
    let st: Value = serde_json::from_str(&w.body).unwrap();
    assert_eq!(w.status, 200);
    assert!(
        st["errors"][0]
            .as_str()
            .unwrap_or_default()
            .contains("quality"),
        "{st}"
    );
    let yaml = st["yaml"].as_str().unwrap().to_owned();
    assert!(yaml.contains("# main port"), "comment lost: {yaml}");

    assert_eq!(
        e.post("/api/save", json!({"yaml": yaml, "base_hash": base}))
            .await
            .status,
        422,
        "invalid save"
    );
    let good = yaml.replacen("quality: 101", "quality: 70", 1);
    assert_eq!(
        e.post("/api/save", json!({"yaml": good, "base_hash": "stale"}))
            .await
            .status,
        409
    );
    let w = e
        .post("/api/save", json!({"yaml": good, "base_hash": base}))
        .await;
    assert_eq!(w.status, 200, "{}", w.body);
    assert_eq!(std::fs::read_to_string(&e.path).unwrap(), good);
    assert_eq!(
        std::fs::read_to_string(format!("{}.bak", e.path)).unwrap(),
        orig
    );
    let r = e.h.router();
    assert_eq!(r.sites.len(), 1);
    assert_eq!(r.sites[0].opts.quality, 70, "config not applied");
}

#[tokio::test]
async fn sign_check_and_preview() {
    let mut e = new_env().await;
    e.login().await;
    let yml = std::fs::read_to_string(&e.path).unwrap();
    let w = e
        .post(
            "/api/sign",
            json!({"yaml": yml, "site": "local", "spec": "rs:fill:10:10/a.jpg"}),
        )
        .await;
    assert!(
        w.status == 200 && w.body.contains("https://img.test/"),
        "{}",
        w.body
    );
    let w = e.post("/api/check", json!({"yaml": yml})).await;
    assert!(
        w.status == 200 && w.body.contains(r#""ok":true"#),
        "{}",
        w.body
    );
    let dir = std::path::Path::new(&e.path)
        .parent()
        .unwrap()
        .display()
        .to_string();
    let bad = yml.replacen(&format!("root: {dir}"), "root: /nonexistent/dir", 1);
    let w = e.post("/api/check", json!({"yaml": bad})).await;
    assert!(w.body.contains(r#""ok":false"#), "{}", w.body);

    // Preview runs the draft config in-process.
    crate::vips::init().unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/site-local/samples/example.jpg"
        ),
        format!("{dir}/a.jpg"),
    )
    .unwrap();
    let w = e
        .post(
            "/api/preview",
            json!({"yaml": yml, "site": "local", "spec": "rs:fill:10:10/a.jpg@png"}),
        )
        .await;
    let v: Value = serde_json::from_str(&w.body).unwrap();
    assert_eq!(
        (v["status"].as_u64(), v["type"].as_str()),
        (Some(200), Some("image/png")),
        "{v}"
    );
    assert_eq!(v["headers"]["Content-Type"], "image/png");
    let id = v["id"].as_str().unwrap();
    let img = e.send("GET", &format!("/api/preview/{id}"), "", &[]).await;
    assert_eq!((img.status, img.h("content-type")), (200, "image/png"));
    let part = e
        .send(
            "GET",
            &format!("/api/preview/{id}"),
            "",
            &[("range", "bytes=0-3")],
        )
        .await;
    assert_eq!(part.status, 206);
    assert!(
        part.h("content-range").starts_with("bytes 0-3/"),
        "{}",
        part.h("content-range")
    );
    assert_eq!(
        e.send("GET", "/api/preview/nope", "", &[]).await.status,
        404
    );
}

/// schema.json is kept by hand; this keeps its keys in step with the config structs.
#[test]
fn schema_matches_config() {
    fn keys(fields: &Value, prefix: &str, out: &mut Vec<String>) {
        for f in fields.as_array().unwrap() {
            let k = format!("{prefix}{}", f["key"].as_str().unwrap());
            if matches!(f["type"].as_str(), Some("group")) {
                keys(&f["fields"], &format!("{k}."), out);
            } else {
                out.push(k);
            }
        }
    }
    fn value_keys(v: &Value, prefix: &str, groups: &[&str], out: &mut Vec<String>) {
        for (k, c) in v.as_object().unwrap() {
            let full = format!("{prefix}{k}");
            if c.is_object() && groups.contains(&full.as_str()) {
                value_keys(c, &format!("{full}."), groups, out);
            } else {
                out.push(full);
            }
        }
    }
    let skip = [
        "cache.s3.type",
        "cache.s3.root",
        "cache.s3.base_url",
        "cache.s3.allow_private_networks",
        "cache.s3.timeout",
        "cache.s3.user_agent",
        "cache.s3.max_redirects",
    ];
    for (section, value, groups) in [
        (
            "server",
            serde_json::to_value(config::ServerConfig::default()).unwrap(),
            vec![],
        ),
        (
            "options",
            serde_json::to_value(config::Options::default()).unwrap(),
            vec!["watermark"],
        ),
        (
            "site",
            serde_json::to_value(config::Site::default()).unwrap(),
            vec!["source", "signing", "encryption", "cache", "cache.s3"],
        ),
    ] {
        let mut a = Vec::new();
        keys(&SCHEMA[section], "", &mut a);
        let mut b = Vec::new();
        value_keys(&value, "", &groups, &mut b);
        b.retain(|k| !skip.contains(&k.as_str()));
        a.sort();
        b.sort();
        assert_eq!(
            a, b,
            "schema.json {section} differs from the config structs"
        );
    }
}
