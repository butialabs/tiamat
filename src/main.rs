//! tiamat: a multi-site, on-the-fly image processor.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tiamat::app::{Applier, free_memory};
use tiamat::config::{self, parse_duration};
use tiamat::handler::{self, BuildOpts, Handler};
use tiamat::media::FFmpeg;
use tiamat::security::Workers;
use tiamat::tenant::Router;
use tiamat::{VERSION, log, server, vips, webui};
use tokio_util::sync::CancellationToken;

/// Flags: -name value, -name=value, --name, and booleans without a value.
struct Flags {
    values: Vec<(String, String)>,
    args: Vec<String>,
}

impl Flags {
    fn parse(
        cmd: &str,
        args: &[String],
        bools: &[&str],
        strings: &[&str],
    ) -> Result<Flags, String> {
        let mut f = Flags {
            values: Vec::new(),
            args: Vec::new(),
        };
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            i += 1;
            if a == "--" {
                f.args.extend(args[i..].iter().cloned());
                break;
            }
            let Some(name) = a
                .strip_prefix("--")
                .or_else(|| a.strip_prefix('-'))
                .filter(|n| !n.is_empty())
            else {
                f.args.push(a.clone());
                f.args.extend(args[i..].iter().cloned());
                break;
            };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (name, None),
            };
            if bools.contains(&name) {
                let v = inline.unwrap_or_else(|| "true".into());
                if !matches!(v.as_str(), "true" | "false" | "1" | "0") {
                    return Err(format!("invalid boolean value {v:?} for -{name}"));
                }
                f.values.push((name.into(), v));
            } else if strings.contains(&name) {
                let v = match inline {
                    Some(v) => v,
                    None if i < args.len() => {
                        i += 1;
                        args[i - 1].clone()
                    }
                    None => return Err(format!("flag needs an argument: -{name}")),
                };
                f.values.push((name.into(), v));
            } else {
                return Err(format!("{cmd}: flag provided but not defined: -{name}"));
            }
        }
        Ok(f)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn bool(&self, name: &str) -> bool {
        matches!(self.get(name), Some("true" | "1"))
    }

    /// -config, else TIAMAT_CONFIG, else tiamat.yaml.
    fn config(&self) -> String {
        if let Some(c) = self.get("config") {
            return c.to_owned();
        }
        std::env::var("TIAMAT_CONFIG")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "tiamat.yaml".into())
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut cmd = "serve".to_string();
    if args.first().is_some_and(|a| !a.starts_with('-')) {
        cmd = args.remove(0);
    }
    let r = match cmd.as_str() {
        "serve" => runtime().block_on(serve(&args)),
        "check" => runtime().block_on(check(&args)),
        "sign" => sign(&args),
        "genkey" => {
            genkey();
            Ok(())
        }
        "healthcheck" => runtime().block_on(healthcheck(&args)),
        "version" => {
            println!("tiamat {VERSION}");
            Ok(())
        }
        _ => Err(format!(
            "unknown command {cmd:?} (serve, check, sign, genkey, healthcheck, version)"
        )),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        // spawn_blocking threads run libvips; the workers semaphore bounds how many are busy.
        .max_blocking_threads(512)
        .build()
        .expect("tokio runtime")
}

async fn serve(args: &[String]) -> Result<(), String> {
    let f = Flags::parse("serve", args, &[], &["config"])?;
    let cfg_path = f.config();
    let mut ui = webui::Options::from_env()?;
    let cfg = config::load(&cfg_path)?;
    log::set_level(log::Level::parse(&cfg.server.log_level));
    vips::init().map_err(|e| e.to_string())?;

    let router = Router::build(&cfg).await?;
    let sc = cfg.server.clone();
    let ff = Arc::new(
        FFmpeg::new(
            &sc.ffmpeg_path,
            &sc.ffprobe_path,
            &sc.temp_dir,
            sc.ffmpeg_workers.max(1) as usize,
        )
        .with_gifsicle(&sc.gifsicle_path),
    );
    if ff.gifsicle.is_none() && !sc.gifsicle_path.is_empty() {
        log::warn(
            "gifsicle not found; GIF to GIF uses libvips",
            &[("path", sc.gifsicle_path.clone().into())],
        );
    }
    let workers = Arc::new(Workers::new(
        sc.workers.max(1) as usize,
        sc.queue.max(0) as usize,
    ));
    let names: Vec<String> = router.sites.iter().map(|s| s.name.clone()).collect();
    let h = Arc::new(Handler::new(
        router,
        workers.clone(),
        Some(ff.clone()),
        sc.timeout.d(),
        &sc.temp_dir,
    ));
    let ap = Arc::new(Applier::new(h.clone(), sc.timeout.d()));
    let shutdown = CancellationToken::new();
    let grace = sc.timeout.d() + Duration::from_secs(5);

    let mut ui_task = None;
    if ui.enabled {
        ui.config_path = cfg_path.clone();
        ui.applier = Some(ap.clone());
        ui.workers = Some(workers.clone());
        ui.ffmpeg = Some(ff.clone());
        ui.timeout = sc.timeout.d();
        ui.temp_dir = sc.temp_dir.clone();
        let listen = ui.listen.clone();
        let listener = server::bind(&listen)
            .await
            .map_err(|e| format!("webui listen {listen}: {e}"))?;
        let app = webui::app(Arc::new(ui));
        let (sd, rt) = (shutdown.clone(), sc.read_timeout.d());
        log::info("webui started", &[("listen", json!(listen))]);
        ui_task = Some(tokio::spawn(async move {
            if let Err(e) = server::serve(listener, app, rt, sd, grace).await {
                log::error("webui stopped", &[("err", json!(e.to_string()))]);
            }
        }));
    }

    let iv = sc.free_memory_interval.d();
    if !iv.is_zero() {
        tokio::spawn(async move {
            let mut t = tokio::time::interval(iv);
            loop {
                t.tick().await;
                free_memory();
            }
        });
    }

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (ap, path, sd) = (ap.clone(), cfg_path.clone(), shutdown.clone());
        let mut hup = signal(SignalKind::hangup()).map_err(|e| e.to_string())?;
        let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
        let mut int = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = hup.recv() => ap.reload(&path).await,
                    _ = term.recv() => break,
                    _ = int.recv() => break,
                }
            }
            log::info("shutting down", &[]);
            sd.cancel();
        });
    }

    let listener = server::bind(&sc.listen)
        .await
        .map_err(|e| format!("listen {}: {e}", sc.listen))?;
    log::info(
        "tiamat started",
        &[
            ("version", json!(VERSION)),
            ("vips", json!(vips::version())),
            ("listen", json!(sc.listen)),
            ("workers", json!(sc.workers)),
            ("sites", json!(names)),
        ],
    );
    let app = server::app(&sc, h);
    let r = server::serve(listener, app, sc.read_timeout.d(), shutdown, grace).await;
    if let Some(t) = ui_task {
        let _ = t.await;
    }
    r.map_err(|e| e.to_string())
}

async fn check(args: &[String]) -> Result<(), String> {
    let f = Flags::parse("check", args, &[], &["config"])?;
    let cfg = config::load(&f.config())?;
    let router = Router::build(&cfg).await?;
    router.close(Duration::ZERO);
    for s in &cfg.sites {
        println!(
            "ok  {:<20} {}{} -> {}",
            s.name,
            s.hosts.join(","),
            s.path_prefix,
            s.source.describe()
        );
    }
    Ok(())
}

fn sign(args: &[String]) -> Result<(), String> {
    let usage = r#"usage: tiamat sign -site NAME [-encrypt] [-expires 1h] "rs:fill:300:200/path/photo.jpg""#;
    let f = Flags::parse(
        "sign",
        args,
        &["encrypt", "info"],
        &["config", "site", "expires"],
    )?;
    let site_name = f.get("site").unwrap_or_default();
    if f.args.len() != 1 || site_name.is_empty() {
        return Err(usage.into());
    }
    let expires = match f.get("expires") {
        Some(v) => {
            parse_duration(v).ok_or_else(|| format!("invalid value {v:?} for flag -expires"))?
        }
        None => Duration::ZERO,
    };
    let cfg = config::load(&f.config())?;
    let site = cfg
        .sites
        .iter()
        .find(|s| s.name == site_name)
        .ok_or_else(|| format!("site {site_name:?} not found"))?;
    let b = handler::build_url(
        site,
        &f.args[0],
        BuildOpts {
            encrypt: f.bool("encrypt"),
            expires,
            info: f.bool("info"),
        },
    )?;
    println!("{}", b.path);
    if !b.url.is_empty() {
        println!("{}", b.url);
    }
    if !b.cache_tag.is_empty() {
        println!("cache tag: {}", b.cache_tag);
    }
    Ok(())
}

/// Queries /health (the runtime image has no curl).
async fn healthcheck(args: &[String]) -> Result<(), String> {
    let f = Flags::parse("healthcheck", args, &[], &["config"])?;
    let mut listen = config::load(&f.config())
        .map(|c| c.server.listen)
        .unwrap_or_else(|_| ":8080".into());
    if listen.starts_with(':') {
        listen = format!("127.0.0.1{listen}");
    }
    let c = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = c
        .get(format!("http://{listen}/health"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != 200 {
        return Err(format!("health status {}", resp.status().as_u16()));
    }
    Ok(())
}

fn genkey() {
    let k = handler::generate_keys();
    print!(
        "signing:\n  keys:\n    - key: {}\n      salt: {}\nencryption:\n  key: {}\n",
        k.key, k.salt, k.encryption_key
    );
}
