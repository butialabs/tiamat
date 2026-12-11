//! The worker queue and SVG sanitization.

mod svg;

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub use svg::sanitize_svg;

use crate::ctx::Ctx;
use crate::error::Error;

/// Limits concurrent processing; beyond workers+queue requests get 429.
///
/// Admission and CPU work are separate: a request is admitted first (bounding how many
/// originals are held in memory), fetches its source, and takes a work slot only for the
/// CPU-bound part. Slow sources then never idle a CPU.
#[derive(Clone)]
pub struct Workers {
    queue: Arc<Semaphore>,
    work: Arc<Semaphore>,
}

pub struct Permit(#[allow(dead_code)] OwnedSemaphorePermit);

impl Workers {
    pub fn new(workers: usize, queue: usize) -> Self {
        Workers {
            queue: Arc::new(Semaphore::new(workers + queue)),
            work: Arc::new(Semaphore::new(workers.max(1))),
        }
    }

    /// Takes a queue slot or fails with QueueFull.
    pub fn admit(&self) -> Result<Permit, Error> {
        self.queue
            .clone()
            .try_acquire_owned()
            .map(Permit)
            .map_err(|_| Error::QueueFull)
    }

    /// Waits for a CPU slot. Call it only while admitted.
    pub async fn work(&self, ctx: &Ctx) -> Result<Permit, Error> {
        ctx.err()?;
        tokio::select! {
            p = self.work.clone().acquire_owned() => p.map(Permit).map_err(Error::internal),
            _ = ctx.done() => Err(ctx.err().err().unwrap_or(Error::Canceled)),
        }
    }

    /// Admits and waits for a CPU slot in one step.
    pub async fn acquire(&self, ctx: &Ctx) -> Result<(Permit, Permit), Error> {
        let leave = self.admit()?;
        let done = self.work(ctx).await?;
        Ok((done, leave))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn admit_and_work() {
        let w = Workers::new(1, 1); // one CPU slot, two admitted requests
        let l1 = w.admit().unwrap();
        let l2 = w.admit().unwrap();
        assert_eq!(w.admit().err(), Some(Error::QueueFull));

        let bg = Ctx::background();
        let d1 = w.work(&bg).await.unwrap();
        // The second admitted request waits for the CPU slot.
        let ctx = Ctx::new(Some(Duration::from_millis(20)));
        let timer = ctx.spawn_deadline();
        assert_eq!(w.work(&ctx).await.err(), Some(Error::Timeout));
        drop(timer);
        drop(d1);
        drop(w.work(&bg).await.unwrap());
        drop((l1, l2));
        drop(w.acquire(&bg).await.unwrap());
    }
}
