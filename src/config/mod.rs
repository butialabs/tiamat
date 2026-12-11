//! The tiamat.yaml schema, defaults and validation.

mod types;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_norway::Value;

pub use types::*;

pub type Map = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub server: ServerConfig,
    pub defaults: Options,
    pub sites: Vec<Site>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub listen: String,
    pub workers: i32,
    pub queue: i32,
    pub ffmpeg_workers: i32,
    pub timeout: Duration,
    pub read_timeout: Duration,
    pub max_clients: i32,
    pub free_memory_interval: Duration,
    pub log_level: String,
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
    /// Empty turns gifsicle off; GIF to GIF then goes through libvips.
    pub gifsicle_path: String,
    pub temp_dir: String,
}

pub fn num_cpu() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as i32)
        .unwrap_or(1)
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            listen: ":8080".into(),
            workers: num_cpu(),
            queue: 200,
            ffmpeg_workers: (num_cpu() / 2).max(1),
            timeout: Duration::secs(20),
            read_timeout: Duration::secs(10),
            max_clients: 2048,
            free_memory_interval: Duration::secs(10),
            log_level: "info".into(),
            ffmpeg_path: "ffmpeg".into(),
            ffprobe_path: "ffprobe".into(),
            gifsicle_path: "gifsicle".into(),
            temp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
        }
    }
}

/// Maps hostnames (plus optional path prefix) to one source.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Site {
    pub name: String,
    pub hosts: Vec<String>,
    pub path_prefix: String,
    pub source: Source,
    pub signing: Signing,
    pub encryption: Encryption,
    pub cache: Cache,
    #[serde(skip)]
    pub options: Options,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Source {
    /// local | s3 | http
    #[serde(rename = "type")]
    pub kind: String,

    pub root: String,

    pub bucket: String,
    pub prefix: String,
    pub region: String,
    pub endpoint: String,
    pub path_style: bool,
    pub access_key_id: String,
    pub secret_access_key: String,

    pub base_url: String,
    #[serde(rename = "allow_private_networks")]
    pub allow_private: bool,
    pub timeout: Duration,
    pub user_agent: String,
    pub max_redirects: i32,
}

impl Source {
    /// A short location, e.g. "s3://bucket/prefix".
    pub fn describe(&self) -> String {
        match self.kind.as_str() {
            "local" => format!("local:{}", self.root),
            "s3" => format!("s3://{}/{}", self.bucket, self.prefix.trim_matches('/')),
            _ => self.base_url.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Signing {
    pub keys: Vec<SignKey>,
    pub allow_unsigned: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SignKey {
    pub key: String,
    pub salt: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Encryption {
    /// hex, 32 bytes (AES-256)
    pub key: String,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cache {
    /// none | disk | s3
    #[serde(rename = "type")]
    pub kind: String,
    pub ttl: Duration,
    pub dir: String,
    pub max_size: ByteSize,
    /// The s3 cache reuses the Source s3 fields.
    pub s3: Source,
}

/// Set under `defaults:` and overridden per site under `options:`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub quality: i32,
    pub format_quality: BTreeMap<String, i32>,
    pub auto_formats: Vec<String>,
    pub jpeg_progressive: bool,
    pub png_quantize: bool,
    pub webp_effort: i32,
    #[serde(rename = "webp_smart_subsample")]
    pub webp_subsample: bool,
    pub avif_speed: i32,
    pub gif_effort: i32,
    pub gif_dither: bool,

    pub max_src_megapixels: f64,
    pub max_src_bytes: ByteSize,
    pub max_frames: i32,
    #[serde(rename = "max_animation_megapixels")]
    pub max_animation_mp: f64,
    pub max_result_dim: i32,
    #[serde(rename = "max_pdf_pages")]
    pub max_pdf_pages: i32,

    #[serde(rename = "video")]
    pub video_enabled: bool,
    pub max_video_bytes: ByteSize,
    pub max_video_duration: Duration,
    pub gif_to_mp4: bool,

    /// CDN lifetime (CDN-Cache-Control).
    pub ttl: Duration,
    /// 0 = same as ttl.
    pub browser_ttl: Duration,
    pub ttl_fallback: Duration,
    pub ttl_error: Duration,
    pub stale_while_revalidate: Duration,
    pub stale_if_error: Duration,
    pub immutable: bool,
    /// "" disables.
    pub cache_tag_header: String,
    /// Accept ?fmt= from the CDN.
    pub format_query: bool,
    /// Reject unknown query params.
    pub strict_query: bool,

    pub strip_metadata: bool,
    pub keep_copyright: bool,
    #[serde(rename = "strip_color_profile")]
    pub strip_icc: bool,
    pub auto_rotate: bool,
    /// keep | strip
    pub ai_label: String,

    pub default_gravity: String,
    pub presets: Map,
    pub only_presets: bool,
    pub allowed_options: Vec<String>,
    pub allowed_sizes: Vec<String>,
    pub allow_raw: bool,

    pub fallback: String,
    pub fallback_status: i32,

    pub watermark: Watermark,

    pub cors_origin: String,
    pub source_headers: Map,
    pub forward_request_headers: Vec<String>,
    pub forward_cookies: bool,
    pub forward_cookie_names: Vec<String>,
    #[serde(rename = "cookies_public_cache")]
    pub cookies_public: bool,
    pub response_headers: Map,
    pub forward_response_headers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Watermark {
    /// Path inside the site source.
    pub image: String,
    pub text: String,
    /// Pango font description, e.g. "sans bold 24".
    pub font: String,
    pub color: String,
    pub opacity: f64,
    pub position: String,
    pub offset_x: i32,
    pub offset_y: i32,
    /// Fraction of the result width, 0 = natural size.
    pub scale: f64,
    pub enabled: bool,
}

impl Default for Options {
    fn default() -> Self {
        let h = |n: u64| Duration::secs(n * 3600);
        Options {
            quality: 80,
            format_quality: [("avif", 60), ("webp", 79), ("jxl", 77)]
                .map(|(k, v)| (k.to_string(), v))
                .into(),
            auto_formats: vec!["avif".into(), "webp".into()],
            jpeg_progressive: true,
            png_quantize: true,
            webp_effort: 4,
            webp_subsample: false,
            avif_speed: 8,
            gif_effort: 1,
            gif_dither: false,
            max_src_megapixels: 50.0,
            max_src_bytes: ByteSize(30 << 20),
            max_frames: 200,
            max_animation_mp: 200.0,
            max_result_dim: 4096,
            max_pdf_pages: 2000,
            video_enabled: true,
            max_video_bytes: ByteSize(500 << 20),
            max_video_duration: h(4),
            gif_to_mp4: false,
            ttl: h(365 * 24),
            browser_ttl: Duration::ZERO,
            ttl_fallback: Duration::secs(300),
            ttl_error: Duration::secs(60),
            stale_while_revalidate: h(24),
            stale_if_error: h(7 * 24),
            immutable: false,
            cache_tag_header: "Cache-Tag".into(),
            format_query: true,
            strict_query: true,
            strip_metadata: true,
            keep_copyright: true,
            strip_icc: true,
            auto_rotate: true,
            ai_label: "keep".into(),
            default_gravity: "ce".into(),
            presets: Map::new(),
            only_presets: false,
            allowed_options: vec![],
            allowed_sizes: vec![],
            allow_raw: false,
            fallback: String::new(),
            fallback_status: 200,
            watermark: Watermark {
                opacity: 0.5,
                position: "soea".into(),
                color: "ffffff".into(),
                font: "sans bold 24".into(),
                ..Default::default()
            },
            cors_origin: String::new(),
            source_headers: Map::new(),
            forward_request_headers: vec![],
            forward_cookies: false,
            forward_cookie_names: vec![],
            cookies_public: false,
            response_headers: Map::new(),
            forward_response_headers: vec![],
        }
    }
}

/// Replaces ${VAR} outside comment lines; a missing variable is an error.
pub fn expand_env(data: &str) -> Result<String, String> {
    expand_env_with(data, |n| std::env::var(n).ok())
}

pub fn expand_env_with(
    data: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut missing: Vec<String> = Vec::new();
    let mut out = String::with_capacity(data.len());
    for line in data.split_inclusive('\n') {
        if line.trim_start().starts_with('#') {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(i) = rest.find("${") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 2..];
            let name_len = after
                .char_indices()
                .take_while(|&(k, c)| {
                    c == '_' || c.is_ascii_alphabetic() || (k > 0 && c.is_ascii_digit())
                })
                .count();
            if name_len > 0 && after[name_len..].starts_with('}') {
                let name = &after[..name_len];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => missing.push(name.to_owned()),
                }
                rest = &after[name_len + 1..];
            } else {
                out.push_str("${");
                rest = after;
            }
        }
        out.push_str(rest);
    }
    if !missing.is_empty() {
        return Err(format!(
            "undefined environment variables: {}",
            missing.join(", ")
        ));
    }
    Ok(out)
}

pub fn load(path: &str) -> Result<Config, String> {
    let data = std::fs::read_to_string(path).map_err(|e| format!("open {path}: {e}"))?;
    parse(&data)
}

/// Overlays YAML values on serialized defaults: mappings merge key by key, like decoding
/// into a filled struct; everything else is replaced.
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Mapping(b), Value::Mapping(o)) => {
            for (k, v) in o {
                if v.is_null() {
                    continue;
                }
                match b.get_mut(&k) {
                    Some(slot) if slot.is_mapping() && v.is_mapping() => merge(slot, v),
                    _ => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

fn decode_options(base: &Options, over: Option<Value>) -> Result<Options, String> {
    let Some(over) = over.filter(|v| !v.is_null()) else {
        return Ok(base.clone());
    };
    if !over.is_mapping() {
        return Err("options must be a mapping".into());
    }
    let mut v = serde_norway::to_value(base).map_err(|e| e.to_string())?;
    merge(&mut v, over);
    serde_norway::from_value(v).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    server: ServerConfig,
    #[serde(default)]
    defaults: Option<Value>,
    #[serde(default)]
    sites: Vec<Value>,
}

pub fn parse(data: &str) -> Result<Config, String> {
    let data = expand_env(data)?;
    let raw: RawConfig = if data.trim().is_empty() {
        RawConfig {
            server: ServerConfig::default(),
            defaults: None,
            sites: vec![],
        }
    } else {
        serde_norway::from_str(&data).map_err(|e| format!("parse config: {e}"))?
    };
    let defaults =
        decode_options(&Options::default(), raw.defaults).map_err(|e| format!("defaults: {e}"))?;
    let mut cfg = Config {
        server: raw.server,
        defaults,
        sites: Vec::new(),
    };
    for (i, rs) in raw.sites.into_iter().enumerate() {
        let Value::Mapping(mut m) = rs else {
            return Err(format!("parse config: site #{} must be a mapping", i + 1));
        };
        let opts = m.remove("options");
        let name = m
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut site: Site = serde_norway::from_value(Value::Mapping(m))
            .map_err(|e| format!("parse config: site {name:?}: {e}"))?;
        site.options = decode_options(&cfg.defaults, opts)
            .map_err(|e| format!("site {:?} options: {e}", site.name))?;
        cfg.sites.push(site);
    }
    cfg.validate()?;
    Ok(cfg)
}

fn is_hex(s: &str) -> bool {
    s.len().is_multiple_of(2) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Config {
    pub fn validate(&mut self) -> Result<(), String> {
        let mut errs: Vec<String> = Vec::new();
        if self.server.workers < 1 {
            self.server.workers = num_cpu();
        }
        if self.server.ffmpeg_workers < 1 {
            self.server.ffmpeg_workers = 1;
        }
        if self.sites.is_empty() {
            errs.push("no sites configured".into());
        }
        let mut names = HashMap::new();
        let mut routes: HashMap<String, String> = HashMap::new();
        for (i, s) in self.sites.iter_mut().enumerate() {
            if s.name.is_empty() {
                errs.push(format!("site #{}: name is required", i + 1));
                continue;
            }
            if names.insert(s.name.clone(), ()).is_some() {
                errs.push(format!("site {:?}: duplicated name", s.name));
            }
            if s.hosts.is_empty() {
                errs.push(format!("site {:?}: at least one host is required", s.name));
            }
            s.path_prefix = format!("/{}", s.path_prefix.trim_matches('/'));
            if s.path_prefix == "/" {
                s.path_prefix.clear();
            }
            for h in s.hosts.iter_mut() {
                *h = h.trim().to_lowercase();
                let key = format!("{h}{}", s.path_prefix);
                if let Some(other) = routes.get(&key) {
                    errs.push(format!(
                        "site {:?}: host {:?}{} already used by site {:?}",
                        s.name, h, s.path_prefix, other
                    ));
                }
                routes.insert(key, s.name.clone());
            }
            errs.extend(s.validate());
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("\n"))
        }
    }
}

impl Site {
    fn validate(&mut self) -> Vec<String> {
        let mut errs = Vec::new();
        let name = self.name.clone();
        let mut e = |m: String| errs.push(format!("site {name:?}: {m}"));

        match self.source.kind.as_str() {
            "local" if self.source.root.is_empty() => {
                e("source.root is required for local sources".into())
            }
            "s3" if self.source.bucket.is_empty() => {
                e("source.bucket is required for s3 sources".into())
            }
            "http"
                if !(self.source.base_url.starts_with("http://")
                    || self.source.base_url.starts_with("https://")) =>
            {
                e("source.base_url must start with http:// or https://".into())
            }
            "local" | "s3" | "http" => {}
            other => e(format!(
                "source.type must be local, s3 or http (got {other:?})"
            )),
        }

        if self.signing.keys.is_empty() && !self.signing.allow_unsigned {
            e("signing.keys is empty; set signing.allow_unsigned: true to accept unsigned URLs explicitly".into());
        }
        for (i, k) in self.signing.keys.iter().enumerate() {
            if k.key.is_empty() || !is_hex(&k.key) {
                e(format!(
                    "signing.keys[{i}].key must be a non-empty hex string"
                ));
            }
            if !is_hex(&k.salt) {
                e(format!("signing.keys[{i}].salt must be hex"));
            }
        }
        if !self.encryption.key.is_empty() {
            if !is_hex(&self.encryption.key) || self.encryption.key.len() != 64 {
                e("encryption.key must be 64 hex chars (32 bytes)".into());
            }
        } else if self.encryption.required {
            e("encryption.required is set but encryption.key is empty".into());
        }

        match self.cache.kind.as_str() {
            "" | "none" => self.cache.kind = "none".into(),
            "disk" if self.cache.dir.is_empty() => e("cache.dir is required for disk cache".into()),
            "s3" if self.cache.s3.bucket.is_empty() => {
                e("cache.s3.bucket is required for s3 cache".into())
            }
            "disk" | "s3" => {}
            _ => e("cache.type must be none, disk or s3".into()),
        }

        let o = &self.options;
        if !(1..=100).contains(&o.quality) {
            e("quality must be between 1 and 100".into());
        }
        for f in &o.auto_formats {
            if !matches!(f.as_str(), "avif" | "webp" | "jxl") {
                e(format!("auto_formats accepts avif, webp, jxl (got {f:?})"));
            }
        }
        if o.ai_label != "keep" && o.ai_label != "strip" {
            e(format!(
                "ai_label must be keep or strip (got {:?})",
                o.ai_label
            ));
        }
        if o.watermark.enabled && o.watermark.image.is_empty() && o.watermark.text.is_empty() {
            e("watermark.enabled requires watermark.image or watermark.text".into());
        }
        errs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example_env(name: &str) -> Option<String> {
        Some(match name {
            "SITE_S3_KEY" | "SITE_S3_SECRET" | "LEGADO_API_KEY" => "x".into(),
            "SITE_KEY" | "SITE_SALT" | "TESTE_KEY" | "TESTE_SALT" => "abcd".into(),
            "SITE_ENC_KEY" => "ab".repeat(32),
            _ => return None,
        })
    }

    pub(crate) fn example() -> Config {
        let data =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tiamat.example.yaml"))
                .unwrap();
        let data = expand_env_with(&data, example_env).unwrap();
        parse(&data).unwrap()
    }

    #[test]
    fn example_config() {
        let cfg = example();
        assert_eq!(cfg.sites.len(), 3);
        let teste = &cfg.sites[1];
        assert_eq!(teste.options.quality, 75);
        assert_eq!(cfg.sites[0].options.quality, 80, "per-site override leaked");
        assert!(
            !teste.options.presets["thumb"].is_empty(),
            "defaults not inherited"
        );
        assert_eq!(
            teste.options.ttl.d(),
            std::time::Duration::from_secs(8760 * 3600)
        );
        assert_eq!(teste.path_prefix, "/i");
        assert_eq!(teste.cache.max_size.0, 10 << 30);
        // Nested structs and maps merge key by key.
        let site = &cfg.sites[0];
        assert!(site.options.watermark.enabled);
        assert_eq!(site.options.watermark.font, "sans bold 24");
        assert_eq!(site.options.format_quality["avif"], 60);
        assert_eq!(cfg.server.temp_dir, "/tmp");
        assert_eq!(cfg.server.timeout.d(), std::time::Duration::from_secs(20));
    }

    #[test]
    fn validation() {
        let bad = [
            (
                "missing env",
                "sites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {keys: [{key: '${NOPE_UNSET_TIAMAT}'}]}}]",
            ),
            (
                "no signing",
                "sites: [{name: a, hosts: [x], source: {type: local, root: /x}}]",
            ),
            (
                "bad source",
                "sites: [{name: a, hosts: [x], source: {type: ftp}, signing: {allow_unsigned: true}}]",
            ),
            (
                "duplicate route",
                "sites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {allow_unsigned: true}}, {name: b, hosts: [X], source: {type: local, root: /y}, signing: {allow_unsigned: true}}]",
            ),
            (
                "typo option",
                "sites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {allow_unsigned: true}, options: {qualty: 5}}]",
            ),
            (
                "bad enc key",
                "sites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {allow_unsigned: true}, encryption: {key: abc}}]",
            ),
            (
                "typo site",
                "sites: [{name: a, hosts: [x], sorce: {type: local, root: /x}, signing: {allow_unsigned: true}}]",
            ),
            (
                "typo server",
                "server: {listn: x}\nsites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {allow_unsigned: true}}]",
            ),
        ];
        for (name, y) in bad {
            assert!(parse(y).is_err(), "{name}: expected validation error");
        }
        let ok = parse("sites: [{name: a, hosts: [x], source: {type: local, root: /x}, signing: {allow_unsigned: true}, options: {quality: 50, max_src_bytes: 1MB, ttl: 60}}]").unwrap();
        assert_eq!(ok.sites[0].options.quality, 50);
        assert_eq!(ok.sites[0].options.max_src_bytes.0, 1 << 20);
        assert_eq!(ok.sites[0].options.ttl.d().as_secs(), 60);
        assert_eq!(ok.sites[0].cache.kind, "none");
    }

    #[test]
    fn env_expansion() {
        let got = expand_env_with("a: ${X}\n# ${MISSING}\nb: $${X}x ${Y_1}\n", |n| match n {
            "X" => Some("1".into()),
            "Y_1" => Some("2".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(got, "a: 1\n# ${MISSING}\nb: $1x 2\n");
        assert!(expand_env_with("a: ${NOPE}", |_| None).is_err());
    }
}
