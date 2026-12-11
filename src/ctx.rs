//! Per-request cancellation: a deadline or a closed client stops work, including
//! libvips evaluation in progress on another thread.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::error::Error;
use crate::vips::{Image, KillHandle};

const LIVE: u8 = 0;
const TIMEOUT: u8 = 1;
const CANCELED: u8 = 2;

#[derive(Clone)]
pub struct Ctx(Arc<Inner>);

struct Inner {
    token: CancellationToken,
    reason: AtomicU8,
    deadline: Option<Instant>,
    kill: Mutex<Option<KillHandle>>,
}

impl Ctx {
    pub fn new(timeout: Option<Duration>) -> Ctx {
        Ctx(Arc::new(Inner {
            token: CancellationToken::new(),
            reason: AtomicU8::new(LIVE),
            deadline: timeout.map(|t| Instant::now() + t),
            kill: Mutex::new(None),
        }))
    }

    /// Never cancelled (background work).
    pub fn background() -> Ctx {
        Ctx::new(None)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.0.deadline
    }

    fn cancel_with(&self, reason: u8) {
        if self
            .0
            .reason
            .compare_exchange(LIVE, reason, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Some(k) = self.0.kill.lock().unwrap().as_ref() {
                k.kill();
            }
            self.0.token.cancel();
        }
    }

    pub fn cancel(&self) {
        self.cancel_with(CANCELED);
    }

    pub fn time_out(&self) {
        self.cancel_with(TIMEOUT);
    }

    /// The error that ended this context, if any.
    pub fn err(&self) -> Result<(), Error> {
        match self.0.reason.load(Ordering::Acquire) {
            TIMEOUT => Err(Error::Timeout),
            CANCELED => Err(Error::Canceled),
            _ => match self.0.deadline {
                Some(d) if Instant::now() >= d => {
                    self.time_out();
                    Err(Error::Timeout)
                }
                _ => Ok(()),
            },
        }
    }

    /// Resolves when the context ends (cancel, or the deadline when a timer drives it).
    pub async fn done(&self) {
        self.0.token.cancelled().await
    }

    /// Drives the deadline: call once per request on the runtime.
    pub fn spawn_deadline(&self) -> Option<tokio::task::JoinHandle<()>> {
        let d = self.0.deadline?;
        let me = self.clone();
        Some(tokio::spawn(async move {
            tokio::time::sleep_until(d.into()).await;
            me.time_out();
        }))
    }

    /// Aborts evaluation of img when the context ends, until the guard drops.
    pub fn watch(&self, img: &Image) -> WatchGuard<'_> {
        // Store first, then check: either cancel_with sees the handle or we see the reason.
        *self.0.kill.lock().unwrap() = Some(img.kill_handle());
        if self.err().is_err()
            && let Some(h) = self.0.kill.lock().unwrap().as_ref()
        {
            h.kill();
        }
        WatchGuard(self)
    }
}

pub struct WatchGuard<'a>(&'a Ctx);

impl Drop for WatchGuard<'_> {
    fn drop(&mut self) {
        self.0.0.kill.lock().unwrap().take();
    }
}

/// Cancels the context when dropped unless disarmed: a dropped request future means the client left.
pub struct CancelOnDrop(pub Option<Ctx>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.cancel();
        }
    }
}
