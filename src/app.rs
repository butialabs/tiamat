//! Swaps sites atomically (SIGHUP and the WebUI); server settings need a restart.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::config::{self, Config};
use crate::handler::Handler;
use crate::log;
use crate::tenant::Router;

pub struct Applier {
    mu: tokio::sync::Mutex<()>,
    pub h: Arc<Handler>,
    pub grace: Duration,
}

impl Applier {
    pub fn new(h: Arc<Handler>, grace: Duration) -> Self {
        Applier {
            mu: tokio::sync::Mutex::new(()),
            h,
            grace,
        }
    }

    pub async fn apply(&self, cfg: &Config) -> Result<(), String> {
        let _g = self.mu.lock().await;
        let router = Router::build(cfg).await?;
        let n = router.sites.len();
        let old = self.h.set_router(router);
        old.close(self.grace + Duration::from_secs(30));
        log::info("config reloaded", &[("sites", json!(n))]);
        Ok(())
    }

    pub async fn reload(&self, path: &str) {
        let r = match config::load(path) {
            Ok(cfg) => self.apply(&cfg).await,
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            log::error(
                "reload failed, keeping current config",
                &[("err", json!(e))],
            );
        }
    }
}

/// Returns memory freed by libvips to the OS (glibc only).
pub fn free_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}
