//! A password-protected UI to edit, test and apply tiamat.yaml. Off unless
//! TIAMAT_WEBUI is set; it listens apart from the image server, so it never
//! sits behind the CDN.

mod auth;
pub mod yamledit;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::Applier;
use crate::config::{self, Config, parse_duration};
use crate::handler::{self, BuildOpts, BuiltUrl, Handler};
use crate::media::FFmpeg;
use crate::security::Workers;
use crate::tenant::{Router as SiteRouter, hex_lower};
use crate::{VERSION, log};
use auth::{Auth, CSRF_HEADER, FAILURE_WINDOW};
use yamledit::{Op, apply_ops, model};

const MIN_PASSWORD_LEN: usize = 12;

static APP_HTML: &str = include_str!("../../webui/templates/app.html");
static LOGIN_HTML: &str = include_str!("../../webui/templates/login.html");
static APP_CSS: &[u8] = include_bytes!("../../webui/static/app.css");
static APP_JS: &[u8] = include_bytes!("../../webui/static/app.js");
static SCHEMA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("schema.json")).expect("schema.json"));

#[derive(Default, Clone)]
pub struct Options {
    pub enabled: bool,
    pub listen: String,
    pub password: String,
    pub config_path: String,
    /// Builds and activates a validated config (the SIGHUP path).
    pub applier: Option<Arc<Applier>>,
    /// Shared with the image server so previews respect the worker limits.
    pub workers: Option<Arc<Workers>>,
    pub ffmpeg: Option<Arc<FFmpeg>>,
    pub timeout: Duration,
    pub temp_dir: String,
}

impl Options {
    /// Reads TIAMAT_WEBUI, TIAMAT_WEBUI_PASSWORD and TIAMAT_WEBUI_LISTEN.
    pub fn from_env() -> Result<Options, String> {
        Self::from_vars(|k| std::env::var(k).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Options, String> {
        let mut o = Options {
            listen: get("TIAMAT_WEBUI_LISTEN").unwrap_or_default(),
            password: get("TIAMAT_WEBUI_PASSWORD").unwrap_or_default(),
            ..Default::default()
        };
        if let Some(v) = get("TIAMAT_WEBUI").filter(|v| !v.is_empty()) {
            o.enabled = match v.as_str() {
                "1" | "t" | "T" | "true" | "TRUE" | "True" => true,
                "0" | "f" | "F" | "false" | "FALSE" | "False" => false,
                _ => return Err(format!("TIAMAT_WEBUI: invalid boolean {v:?}")),
            };
        }
        if o.listen.is_empty() {
            o.listen = ":8081".into();
        }
        if o.enabled && o.password.chars().count() < MIN_PASSWORD_LEN {
            return Err(format!(
                "TIAMAT_WEBUI is on: TIAMAT_WEBUI_PASSWORD must have at least {MIN_PASSWORD_LEN} characters"
            ));
        }
        Ok(o)
    }
}

struct Ui {
    opts: Arc<Options>,
    auth: Auth,
    save_mu: tokio::sync::Mutex<()>,
    drafts: DraftCache,
    previews: PreviewStore,
}

/// The WebUI application. opts.password must already be validated.
pub fn app(opts: Arc<Options>) -> Router {
    let mut o = opts;
    if o.timeout.is_zero() {
        let mut copy = (*o).clone();
        copy.timeout = Duration::from_secs(20);
        o = Arc::new(copy);
    }
    let u = Arc::new(Ui {
        auth: Auth::new(&o.password),
        drafts: DraftCache::new(o.clone()),
        opts: o,
        save_mu: tokio::sync::Mutex::new(()),
        previews: PreviewStore::default(),
    });
    let api = Router::new()
        .route("/api/config", get(get_config))
        .route("/api/draft", post(post_draft))
        .route("/api/check", post(post_check))
        .route("/api/sign", post(post_sign))
        .route("/api/preview", post(post_preview))
        .route("/api/preview/{id}", get(get_preview))
        .route("/api/save", post(post_save))
        .route("/api/genkey", get(get_genkey))
        .layer(middleware::from_fn_with_state(u.clone(), api_guard))
        .layer(DefaultBodyLimit::max(4 << 20));
    Router::new()
        .route("/static/{file}", get(static_file))
        .route(
            "/login",
            get(login_page)
                .post(login)
                .layer(DefaultBodyLimit::max(4 << 10)),
        )
        .route("/logout", post(logout))
        .route("/", get(app_page))
        .merge(api)
        .fallback(|| async { text(StatusCode::NOT_FOUND, "404 page not found") })
        .with_state(u)
        .layer(middleware::from_fn(security_headers))
}

fn text(status: StatusCode, msg: &str) -> Response {
    let mut r = (status, format!("{msg}\n")).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; script-src 'self'; \
             style-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // same-origin, not no-referrer: no-referrer makes browsers send "Origin: null" on form posts.
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    r
}

fn client_ip(req_ext: &axum::http::Extensions) -> String {
    req_ext
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default()
}

/// Accepts a missing Origin: writes also need the CSRF header, which browsers
/// never send cross-site without a preflight.
fn same_origin(h: &HeaderMap) -> bool {
    let Some(o) = h.get(header::ORIGIN) else {
        return true;
    };
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    o.to_str()
        .ok()
        .and_then(|o| url::Url::parse(o).ok())
        .is_some_and(|u| {
            let mut uh = u.host_str().unwrap_or_default().to_owned();
            if let Some(p) = u.port() {
                uh = format!("{uh}:{p}");
            }
            uh == host
        })
}

fn json_response(status: StatusCode, v: &impl Serialize) -> Response {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    let mut r = (status, b).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        json_response(self.0, &json!({"error": self.1}))
    }
}

fn err(status: u16, msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::from_u16(status).unwrap(), msg.into())
}

type ApiResult = Result<Response, ApiError>;

/// A session, plus the CSRF header and same origin on writes.
async fn api_guard(State(u): State<Arc<Ui>>, req: Request, next: Next) -> Response {
    if !u.auth.valid(req.headers()) {
        return err(401, "session expired, sign in again").into_response();
    }
    if req.method() != Method::GET
        && (req.headers().get(CSRF_HEADER).and_then(|v| v.to_str().ok()) != Some("1")
            || !same_origin(req.headers()))
    {
        return err(403, "cross-site request refused").into_response();
    }
    next.run(req).await
}

fn read_json<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| err(400, format!("invalid request: {e}")))
}

fn render(status: StatusCode, page: &str, vars: &[(&str, &str)]) -> Response {
    let mut html = page.to_owned();
    if page == LOGIN_HTML {
        let error = vars
            .iter()
            .find(|(k, _)| *k == "Error")
            .map(|(_, v)| *v)
            .unwrap_or_default();
        let start = html.find("{{if .Error}}").unwrap();
        let end = html.find("{{end}}").unwrap() + "{{end}}".len();
        let block = if error.is_empty() {
            String::new()
        } else {
            html[start + "{{if .Error}}".len()..end - "{{end}}".len()]
                .replace("{{.Error}}", &escape(error))
        };
        html.replace_range(start..end, &block);
    }
    for (k, v) in vars {
        html = html.replace(&format!("{{{{.{k}}}}}"), &escape(v));
    }
    let mut r = (status, html).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    r
}

/// html/template escaping for text and attribute values.
fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&#34;"),
            '\'' => o.push_str("&#39;"),
            '+' => o.push_str("&#43;"),
            c => o.push(c),
        }
    }
    o
}

fn redirect(to: &'static str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    r.headers_mut()
        .insert(header::LOCATION, HeaderValue::from_static(to));
    r
}

async fn static_file(Path(file): Path<String>) -> Response {
    let (body, ctype) = match file.as_str() {
        "app.css" => (APP_CSS, "text/css; charset=utf-8"),
        "app.js" => (APP_JS, "text/javascript; charset=utf-8"),
        _ => return text(StatusCode::NOT_FOUND, "404 page not found"),
    };
    let mut r = Response::new(Body::from(body));
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    r
}

async fn login_page(State(u): State<Arc<Ui>>, headers: HeaderMap) -> Response {
    if u.auth.valid(&headers) {
        return redirect("/");
    }
    render(StatusCode::OK, LOGIN_HTML, &[])
}

async fn login(State(u): State<Arc<Ui>>, req: Request) -> Response {
    let ip = client_ip(req.extensions());
    let headers = req.headers().clone();
    if !same_origin(&headers) {
        return render(
            StatusCode::FORBIDDEN,
            LOGIN_HTML,
            &[("Error", "Cross-site sign-in refused.")],
        );
    }
    if u.auth.blocked(&ip) {
        let mut r = render(
            StatusCode::TOO_MANY_REQUESTS,
            LOGIN_HTML,
            &[("Error", "Too many attempts. Wait a minute and try again.")],
        );
        r.headers_mut().insert(
            header::RETRY_AFTER,
            HeaderValue::from(FAILURE_WINDOW.as_secs()),
        );
        return r;
    }
    let body = axum::body::to_bytes(req.into_body(), 4 << 10)
        .await
        .unwrap_or_default();
    let password = url::form_urlencoded::parse(&body)
        .find(|(k, _)| k == "password")
        .map(|(_, v)| v.into_owned());
    if !u
        .auth
        .check_password(password.as_deref().unwrap_or_default())
    {
        u.auth.fail(&ip);
        log::warn("webui login failed", &[("ip", json!(ip))]);
        return render(
            StatusCode::UNAUTHORIZED,
            LOGIN_HTML,
            &[("Error", "Wrong password.")],
        );
    }
    u.auth.succeed(&ip);
    let mut r = redirect("/");
    r.headers_mut()
        .insert(header::SET_COOKIE, u.auth.issue(&headers));
    log::info("webui login", &[("ip", json!(ip))]);
    r
}

async fn logout(State(u): State<Arc<Ui>>, headers: HeaderMap) -> Response {
    let mut r = redirect("/login");
    if same_origin(&headers) {
        r.headers_mut()
            .insert(header::SET_COOKIE, u.auth.clear(&headers));
    }
    r
}

async fn app_page(State(u): State<Arc<Ui>>, headers: HeaderMap) -> Response {
    if !u.auth.valid(&headers) {
        return redirect("/login");
    }
    render(
        StatusCode::OK,
        APP_HTML,
        &[("Version", VERSION), ("Path", &u.opts.config_path)],
    )
}

// ---------------------------------------------------------------- api

fn hash_of(b: &[u8]) -> String {
    hex_lower(&Sha256::digest(b))
}

const MASK: &str = "••••••";

const SECRETS: &[&str] = &[
    "source.access_key_id",
    "source.secret_access_key",
    "cache.s3.access_key_id",
    "cache.s3.secret_access_key",
    "signing.keys.key",
    "signing.keys.salt",
    "encryption.key",
    "source_headers",
];

fn is_secret(path: &str) -> bool {
    SECRETS.contains(&path) || path.starts_with("source_headers")
}

/// Drops the section prefix so secret paths match the schema keys.
fn join(path: &str, key: &str) -> String {
    if matches!(path, "" | "sites" | "defaults" | "options" | "server") {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn mask(v: &mut Value, path: &str) {
    match v {
        Value::Object(m) => {
            for (k, c) in m.iter_mut() {
                mask(c, &join(path, k));
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|c| mask(c, path)),
        Value::String(s) if !s.is_empty() && is_secret(path) => *s = MASK.into(),
        _ => {}
    }
}

/// Parsed values with YAML keys, secrets masked.
fn effective(v: Value) -> Value {
    let mut v = v;
    mask(&mut v, "");
    v
}

fn config_value(cfg: &Config) -> Value {
    let sites: Vec<Value> = cfg
        .sites
        .iter()
        .map(|s| {
            let mut v = serde_json::to_value(s).unwrap_or_default();
            if let Value::Object(m) = &mut v {
                m.insert(
                    "options".into(),
                    serde_json::to_value(&s.options).unwrap_or_default(),
                );
            }
            v
        })
        .collect();
    json!({
        "server": serde_json::to_value(&cfg.server).unwrap_or_default(),
        "defaults": serde_json::to_value(&cfg.defaults).unwrap_or_default(),
        "sites": sites,
    })
}

/// What the client needs to render a YAML text.
#[derive(Serialize)]
struct DraftState {
    yaml: String,
    /// Unexpanded values; null on a syntax error.
    model: Option<serde_json::Map<String, Value>>,
    /// Parsed, secrets masked; absent when invalid.
    #[serde(skip_serializing_if = "Option::is_none")]
    effective: Option<Value>,
    errors: Vec<String>,
}

fn state(text: &str) -> DraftState {
    let mut s = DraftState {
        yaml: text.to_owned(),
        model: None,
        effective: None,
        errors: Vec::new(),
    };
    match model(text) {
        Err(e) => {
            s.errors.push(e);
            return s;
        }
        Ok(m) => s.model = Some(m),
    }
    match config::parse(text) {
        Err(e) => s.errors.extend(split_errors(&e)),
        Ok(cfg) => s.effective = Some(effective(config_value(&cfg))),
    }
    s
}

fn split_errors(e: &str) -> Vec<String> {
    e.split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

impl Ui {
    fn read_file(&self) -> Result<Vec<u8>, ApiError> {
        std::fs::read(&self.opts.config_path)
            .map_err(|e| err(500, format!("read {}: {e}", self.opts.config_path)))
    }
}

fn writable(path: &str) -> bool {
    std::fs::OpenOptions::new().write(true).open(path).is_ok()
}

async fn get_config(State(u): State<Arc<Ui>>) -> ApiResult {
    let b = u.read_file()?;
    let text = String::from_utf8_lossy(&b);
    Ok(json_response(
        StatusCode::OK,
        &json!({
            "state": state(&text),
            "hash": hash_of(&b),
            "path": u.opts.config_path,
            "schema": *SCHEMA,
            "builtin": {
                "server": effective(serde_json::to_value(config::ServerConfig::default()).unwrap_or_default()),
                "options": effective(serde_json::to_value(config::Options::default()).unwrap_or_default()),
            },
            "writable": writable(&u.opts.config_path),
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftReq {
    #[serde(default)]
    yaml: String,
    #[serde(default)]
    ops: Vec<Op>,
}

async fn post_draft(body: Bytes) -> ApiResult {
    let req: DraftReq = read_json(&body)?;
    let text = apply_ops(&req.yaml, &req.ops).map_err(|e| err(400, e))?;
    Ok(json_response(StatusCode::OK, &state(&text)))
}

fn parse_draft(text: &str) -> Result<Config, ApiError> {
    config::parse(text).map_err(|e| err(422, format!("the config is invalid: {e}")))
}

#[derive(Serialize)]
struct CheckResult {
    site: String,
    hosts: String,
    source: String,
    ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
    ms: u64,
}

/// Opens every source and cache, like `tiamat check`.
async fn post_check(State(u): State<Arc<Ui>>, body: Bytes) -> ApiResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Req {
        #[serde(default)]
        yaml: String,
    }
    let req: Req = read_json(&body)?;
    let cfg = parse_draft(&req.yaml)?;
    let mut out = Vec::with_capacity(cfg.sites.len());
    for s in &cfg.sites {
        let start = Instant::now();
        let one = Config {
            server: cfg.server.clone(),
            defaults: cfg.defaults.clone(),
            sites: vec![s.clone()],
        };
        let mut res = CheckResult {
            site: s.name.clone(),
            hosts: s.hosts.join(", ") + &s.path_prefix,
            source: s.source.describe(),
            ok: false,
            error: String::new(),
            ms: 0,
        };
        match tokio::time::timeout(u.opts.timeout, SiteRouter::build(&one)).await {
            Ok(Ok(r)) => {
                res.ok = true;
                r.close(Duration::ZERO);
            }
            Ok(Err(e)) => res.error = e,
            Err(_) => res.error = "timeout".into(),
        }
        res.ms = start.elapsed().as_millis() as u64;
        out.push(res);
    }
    Ok(json_response(StatusCode::OK, &out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignRequest {
    #[serde(default)]
    yaml: String,
    #[serde(default)]
    site: String,
    #[serde(default)]
    spec: String,
    #[serde(default)]
    encrypt: bool,
    #[serde(default)]
    expires: String,
    #[serde(default)]
    info: bool,
    #[serde(default)]
    accept: String,
}

impl SignRequest {
    fn build(&self) -> Result<(Config, usize, BuiltUrl), ApiError> {
        let cfg = parse_draft(&self.yaml)?;
        let Some(i) = cfg.sites.iter().position(|s| s.name == self.site) else {
            return Err(err(404, format!("site {:?} not found", self.site)));
        };
        let mut exp = Duration::ZERO;
        if !self.expires.is_empty() {
            exp = parse_duration(&self.expires)
                .ok_or_else(|| err(400, format!("expires: invalid duration {:?}", self.expires)))?;
        }
        let b = handler::build_url(
            &cfg.sites[i],
            &self.spec,
            BuildOpts {
                encrypt: self.encrypt,
                expires: exp,
                info: self.info,
            },
        )
        .map_err(|e| err(400, e))?;
        Ok((cfg, i, b))
    }
}

async fn post_sign(body: Bytes) -> ApiResult {
    let req: SignRequest = read_json(&body)?;
    let (_, _, b) = req.build()?;
    Ok(json_response(StatusCode::OK, &b))
}

async fn get_genkey() -> ApiResult {
    Ok(json_response(StatusCode::OK, &handler::generate_keys()))
}

async fn post_save(State(u): State<Arc<Ui>>, req: Request) -> ApiResult {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Req {
        #[serde(default)]
        yaml: String,
        #[serde(default)]
        base_hash: String,
    }
    let ip = client_ip(req.extensions());
    let body = axum::body::to_bytes(req.into_body(), 4 << 20)
        .await
        .map_err(|e| err(400, e.to_string()))?;
    let req: Req = read_json(&body)?;
    let _g = u.save_mu.lock().await;
    let path = &u.opts.config_path;

    let old = u.read_file()?;
    if hash_of(&old) != req.base_hash {
        return Err(err(
            409,
            format!("{path} changed on disk since it was loaded; reload to get the new version"),
        ));
    }
    let cfg = parse_draft(&req.yaml)?;
    match tokio::time::timeout(u.opts.timeout, SiteRouter::build(&cfg)).await {
        Ok(Ok(r)) => r.close(Duration::ZERO),
        Ok(Err(e)) => return Err(err(422, format!("cannot open the sites: {e}"))),
        Err(_) => return Err(err(422, "cannot open the sites: timeout")),
    }
    let restart =
        config::parse(&String::from_utf8_lossy(&old)).is_ok_and(|prev| prev.server != cfg.server);
    let perm = std::fs::metadata(path)
        .map_err(|e| err(500, e.to_string()))?
        .permissions();
    // Best effort: the directory of a single-file bind mount is often read-only.
    let bak = format!("{path}.bak");
    if let Err(e) =
        std::fs::write(&bak, &old).and_then(|_| std::fs::set_permissions(&bak, perm.clone()))
    {
        log::warn("webui backup", &[("err", json!(e.to_string()))]);
    }
    // Written in place (not renamed) so single-file bind mounts keep working.
    std::fs::write(path, req.yaml.as_bytes())
        .map_err(|e| err(500, format!("write {path}: {e} (is it mounted read-only?)")))?;
    if let Some(ap) = &u.opts.applier {
        let r = match config::parse(&req.yaml) {
            Ok(fresh) => ap.apply(&fresh).await,
            Err(e) => Err(e),
        };
        if let Err(mut e) = r {
            if let Err(re) = std::fs::write(path, &old) {
                e = format!("{e}\nrestore previous file: {re}");
            }
            return Err(err(
                422,
                format!("reload failed, previous config kept: {e}"),
            ));
        }
    }
    u.drafts.purge().await;
    log::info(
        "webui saved config",
        &[
            ("path", json!(path)),
            ("ip", json!(ip)),
            ("sites", json!(cfg.sites.len())),
        ],
    );
    Ok(json_response(
        StatusCode::OK,
        &json!({"hash": hash_of(req.yaml.as_bytes()), "restart_required": restart, "applied": u.opts.applier.is_some()}),
    ))
}

// ---------------------------------------------------------------- preview

const DRAFT_TTL: Duration = Duration::from_secs(120);
const MAX_DRAFTS: usize = 4;
const PREVIEW_TTL: Duration = Duration::from_secs(600);
const MAX_PREVIEW_BODY: usize = 32 << 20;
const MAX_PREVIEW_SUM: usize = 128 << 20;

struct Draft {
    h: Arc<Handler>,
    expires: Instant,
}

/// Reuses handlers for recent drafts so previews do not reopen the sources.
struct DraftCache {
    opts: Arc<Options>,
    entries: tokio::sync::Mutex<HashMap<String, Draft>>,
}

impl DraftCache {
    fn new(opts: Arc<Options>) -> Self {
        DraftCache {
            opts,
            entries: Default::default(),
        }
    }

    fn new_handler(&self, r: SiteRouter) -> Arc<Handler> {
        let o = &self.opts;
        let tmp = if o.temp_dir.is_empty() {
            std::env::temp_dir().display().to_string()
        } else {
            o.temp_dir.clone()
        };
        let workers = o
            .workers
            .clone()
            .unwrap_or_else(|| Arc::new(Workers::new(2, 8)));
        let ff = o
            .ffmpeg
            .clone()
            .unwrap_or_else(|| Arc::new(FFmpeg::new("ffmpeg", "ffprobe", &tmp, 1)));
        Arc::new(Handler::new(r, workers, Some(ff), o.timeout, &tmp))
    }

    async fn get(&self, text: &str, cfg: &Config) -> Result<Arc<Handler>, String> {
        let key = hash_of(text.as_bytes());
        let mut e = self.entries.lock().await;
        let now = Instant::now();
        e.retain(|_, d| {
            let keep = now < d.expires;
            if !keep {
                d.h.router().close(Duration::from_secs(60));
            }
            keep
        });
        if let Some(d) = e.get_mut(&key) {
            d.expires = now + DRAFT_TTL;
            return Ok(d.h.clone());
        }
        if e.len() >= MAX_DRAFTS
            && let Some(oldest) = e
                .iter()
                .min_by_key(|(_, d)| d.expires)
                .map(|(k, _)| k.clone())
            && let Some(d) = e.remove(&oldest)
        {
            d.h.router().close(Duration::from_secs(60));
        }
        let r = SiteRouter::build(cfg).await?;
        let h = self.new_handler(r);
        e.insert(
            key,
            Draft {
                h: h.clone(),
                expires: now + DRAFT_TTL,
            },
        );
        Ok(h)
    }

    async fn purge(&self) {
        let mut e = self.entries.lock().await;
        for (_, d) in e.drain() {
            d.h.router().close(Duration::from_secs(60));
        }
    }
}

struct Stored {
    body: Bytes,
    ctype: String,
    expires: Instant,
}

#[derive(Default)]
struct PreviewStore(Mutex<(HashMap<String, Stored>, VecDeque<String>, usize)>);

impl PreviewStore {
    fn put(&self, body: Bytes, ctype: &str) -> String {
        let mut b = [0u8; 12];
        let _ = getrandom::fill(&mut b);
        let id = hex_lower(&b);
        let mut g = self.0.lock().unwrap();
        let (items, order, size) = &mut *g;
        let now = Instant::now();
        while let Some(first) = order.front() {
            let f = &items[first];
            if *size + body.len() <= MAX_PREVIEW_SUM && now < f.expires {
                break;
            }
            *size -= f.body.len();
            let k = order.pop_front().unwrap();
            items.remove(&k);
        }
        *size += body.len();
        items.insert(
            id.clone(),
            Stored {
                body,
                ctype: ctype.into(),
                expires: now + PREVIEW_TTL,
            },
        );
        order.push_back(id.clone());
        id
    }

    fn get(&self, id: &str) -> Option<(Bytes, String)> {
        let g = self.0.lock().unwrap();
        g.0.get(id)
            .filter(|s| Instant::now() < s.expires)
            .map(|s| (s.body.clone(), s.ctype.clone()))
    }
}

/// Canonical header key: "content-type" -> "Content-Type".
fn canonical_header(k: &str) -> String {
    let mut up = true;
    k.chars()
        .map(|c| {
            let o = if up {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            };
            up = c == '-';
            o
        })
        .collect()
}

#[derive(Serialize)]
struct PreviewResult {
    #[serde(flatten)]
    url: BuiltUrl,
    status: u16,
    headers: BTreeMap<String, String>,
    #[serde(rename = "type")]
    kind: String,
    bytes: usize,
    ms: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    text: String,
}

/// Answers the signed URL in-process with the draft config.
async fn post_preview(State(u): State<Arc<Ui>>, req: Request) -> ApiResult {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().cloned();
    let body = axum::body::to_bytes(req.into_body(), 4 << 20)
        .await
        .map_err(|e| err(400, e.to_string()))?;
    let sr: SignRequest = read_json(&body)?;
    let (cfg, i, b) = sr.build()?;
    let h = u
        .drafts
        .get(&sr.yaml, &cfg)
        .await
        .map_err(|e| err(422, format!("cannot open the sites: {e}")))?;
    let site = &cfg.sites[i];
    let mut host = b.host.clone();
    if host.is_empty()
        && let Some(h0) = site.hosts.first()
    {
        host = format!("preview.{}", h0.strip_prefix("*.").unwrap_or(h0));
    }
    let accept = if sr.accept.is_empty() {
        "image/avif,image/webp,image/*,*/*;q=0.8"
    } else {
        &sr.accept
    };
    let mut pr = axum::http::Request::builder()
        .uri(&b.path)
        .header(header::HOST, &host)
        .header(header::ACCEPT, accept);
    if let Some(p) = peer {
        pr = pr.extension(p);
    }
    let pr = pr.body(()).map_err(|e| err(400, e.to_string()))?;
    let start = Instant::now();
    let resp = h.serve(pr).await;
    let status = resp.status().as_u16();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for k in resp.headers().keys() {
        let vals: Vec<&str> = resp
            .headers()
            .get_all(k)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        headers.insert(canonical_header(k.as_str()), vals.join(", "));
    }
    let kind = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let data = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    let mut res = PreviewResult {
        url: b,
        status,
        headers,
        kind: kind.clone(),
        bytes: data.len(),
        ms: start.elapsed().as_millis() as u64,
        id: String::new(),
        text: String::new(),
    };
    if kind.starts_with("image/") || kind.starts_with("video/") {
        if data.len() <= MAX_PREVIEW_BODY {
            res.id = u.previews.put(data, &kind);
        }
    } else if data.len() <= 64 << 10
        && let Ok(t) = std::str::from_utf8(&data)
    {
        res.text = t.to_owned();
    }
    Ok(json_response(StatusCode::OK, &res))
}

/// Serves a stored preview, with single byte ranges for video players.
async fn get_preview(
    State(u): State<Arc<Ui>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    let Some((body, ctype)) = u.previews.get(&id) else {
        return Err(err(404, "preview expired"));
    };
    let len = body.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .filter(|r| !r.contains(','))
        .and_then(|r| {
            let (a, b) = r.split_once('-')?;
            match (a.trim(), b.trim()) {
                ("", n) => {
                    let n: usize = n.parse().ok()?;
                    (n > 0).then(|| (len.saturating_sub(n), len - 1))
                }
                (a, "") => Some((a.parse().ok()?, len.checked_sub(1)?)),
                (a, b) => Some((
                    a.parse().ok()?,
                    b.parse::<usize>().ok()?.min(len.checked_sub(1)?),
                )),
            }
        });
    let mut r = match range {
        Some((a, b)) if a <= b && b < len => {
            let mut r = Response::new(Body::from(body.slice(a..=b)));
            *r.status_mut() = StatusCode::PARTIAL_CONTENT;
            r.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes {a}-{b}/{len}")).unwrap(),
            );
            r
        }
        Some(_) if headers.contains_key(header::RANGE) && len > 0 => {
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            r.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{len}")).unwrap(),
            );
            return Ok(r);
        }
        _ => Response::new(Body::from(body)),
    };
    r.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&ctype).unwrap_or(HeaderValue::from_static("")),
    );
    Ok(r)
}

#[cfg(test)]
mod tests;
