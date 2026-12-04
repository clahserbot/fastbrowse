//! Priority work lanes.
//!
//! Lane 0 (interactive) requests — listings, search, metadata, raw streaming,
//! active photo previews and active video streams — never queue behind
//! thumbnail work. They run unthrottled on the async runtime, with photo
//! previews using their own small interactive budget.
//!
//! Lane 1 is the bounded high-priority pool used by visible viewport
//! thumbnails; Lane 2 is the low-priority background pool used by folder
//! collages, hover sprites, recursive sizing and the pre-warmer. Lanes 1 and 2
//! are *independent* pools, so background work can never occupy every slot that
//! viewport thumbnails need, and neither of them can touch lane 0's budget.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

/// Which lane a job belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Interactive preview work (active photo lightbox). Never blocked by thumbnails.
    Interactive,
    /// Visible viewport thumbnails.
    High,
    /// Background: folder collages, sprites, prewarm, folder sizing.
    Low,
    /// Live video transcoding processes.
    Stream,
}

impl Lane {
    pub fn as_str(self) -> &'static str {
        match self {
            Lane::Interactive => "interactive",
            Lane::High => "high",
            Lane::Low => "low",
            Lane::Stream => "stream",
        }
    }
}

#[derive(Default)]
struct LaneCounters {
    active: AtomicUsize,
    queued: AtomicUsize,
    done: AtomicU64,
    cancelled: AtomicU64,
}

impl LaneCounters {
    fn inc_active(&self) {
        self.active.fetch_add(1, Ordering::Relaxed);
    }
    fn dec_active(&self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
    fn inc_queued(&self) {
        self.queued.fetch_add(1, Ordering::Relaxed);
    }
    fn dec_queued(&self) {
        self.queued.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Snapshot of one lane's utilisation, exposed through `/api/stats`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LaneStat {
    pub lane: &'static str,
    pub active: usize,
    pub queued: usize,
    pub permits: usize,
    pub completed: u64,
    pub cancelled: u64,
}

pub struct Lanes {
    interactive: Arc<Semaphore>,
    high: Arc<Semaphore>,
    low: Arc<Semaphore>,
    stream: Arc<Semaphore>,
    c_interactive: LaneCounters,
    c_high: LaneCounters,
    c_low: LaneCounters,
    c_stream: LaneCounters,
}

impl Lanes {
    pub fn new(thumb_workers: usize, cpus: usize) -> Self {
        let high = thumb_workers.max(1);
        // Background work gets at most half the thumbnail budget, and at least one slot.
        let low = std::cmp::max(1, high / 2);
        // Active photo previews get a dedicated interactive budget so a wall of
        // thumbnail jobs can never delay opening the photo the user clicked.
        let interactive = std::cmp::max(2, cpus / 4);
        // Live transcodes are long running; cap them so they cannot saturate the box.
        let stream = std::cmp::max(2, cpus / 2);
        Lanes {
            interactive: Arc::new(Semaphore::new(interactive)),
            high: Arc::new(Semaphore::new(high)),
            low: Arc::new(Semaphore::new(low)),
            stream: Arc::new(Semaphore::new(stream)),
            c_interactive: LaneCounters::default(),
            c_high: LaneCounters::default(),
            c_low: LaneCounters::default(),
            c_stream: LaneCounters::default(),
        }
    }

    fn parts(&self, lane: Lane) -> (&Arc<Semaphore>, &LaneCounters) {
        match lane {
            Lane::Interactive => (&self.interactive, &self.c_interactive),
            Lane::High => (&self.high, &self.c_high),
            Lane::Low => (&self.low, &self.c_low),
            Lane::Stream => (&self.stream, &self.c_stream),
        }
    }

    fn sem(&self, lane: Lane) -> Arc<Semaphore> {
        self.parts(lane).0.clone()
    }

    /// Acquire a permit that can be moved into a `'static` task (used by the
    /// long-running video stream pump).
    pub async fn acquire_owned(self: &Arc<Self>, lane: Lane) -> OwnedLanePermit {
        let sem = self.sem(lane);
        self.parts(lane).1.inc_queued();
        let permit = sem
            .acquire_owned()
            .await
            .expect("lane semaphore closed");
        self.parts(lane).1.dec_queued();
        self.parts(lane).1.inc_active();
        OwnedLanePermit {
            _permit: permit,
            lanes: self.clone(),
            lane,
        }
    }

    /// Acquire a permit for `lane`. The returned guard releases the permit and
    /// updates the live counters when dropped — including when the caller's
    /// future is dropped because the client aborted the request, which is what
    /// makes queued jobs vanish before they ever start.
    pub async fn acquire(&self, lane: Lane) -> LanePermit<'_> {
        let (sem, counters) = self.parts(lane);
        counters.inc_queued();
        let permit = sem.clone().acquire_owned().await;
        counters.dec_queued();
        // `acquire_owned` only fails if the semaphore is closed, which never happens.
        let permit = permit.expect("lane semaphore closed");
        counters.inc_active();
        LanePermit {
            _permit: permit,
            counters,
        }
    }

    pub fn note_done(&self, lane: Lane) {
        self.parts(lane).1.done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_cancelled(&self, lane: Lane) {
        self.parts(lane)
            .1
            .cancelled
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn stats(&self) -> Vec<LaneStat> {
        let one = |lane: Lane| {
            let (sem, c) = self.parts(lane);
            LaneStat {
                lane: lane.as_str(),
                active: c.active.load(Ordering::Relaxed),
                queued: c.queued.load(Ordering::Relaxed),
                permits: sem.available_permits() + c.active.load(Ordering::Relaxed),
                completed: c.done.load(Ordering::Relaxed),
                cancelled: c.cancelled.load(Ordering::Relaxed),
            }
        };
        vec![
            one(Lane::Interactive),
            one(Lane::High),
            one(Lane::Low),
            one(Lane::Stream),
        ]
    }
}

/// RAII permit for a lane. Dropping it frees the slot for the next job.
pub struct LanePermit<'a> {
    _permit: OwnedSemaphorePermit,
    counters: &'a LaneCounters,
}

impl Drop for LanePermit<'_> {
    fn drop(&mut self) {
        self.counters.dec_active();
    }
}

/// Lane permit that owns its counters, so it can live inside a spawned task.
pub struct OwnedLanePermit {
    _permit: OwnedSemaphorePermit,
    lanes: Arc<Lanes>,
    lane: Lane,
}

impl Drop for OwnedLanePermit {
    fn drop(&mut self) {
        self.lanes.parts(self.lane).1.dec_active();
    }
}

/// A cancellation-aware job context. Cloning shares the same token, so every
/// stage of a pipeline (decode → resize → encode, or spawn ffmpeg → read
/// stdout) observes the abort as soon as it is requested.
#[derive(Clone, Default)]
pub struct CancelToken {
    token: CancellationToken,
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            token: CancellationToken::new(),
        }
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub fn cancelled(&self) -> tokio_util::sync::WaitForCancellationFuture<'_> {
        self.token.cancelled()
    }

    /// Run `fut`, aborting as soon as the token is cancelled. The future is
    /// dropped on cancellation, which kills `kill_on_drop` child processes and
    /// releases any queued permits.
    pub async fn run<F, T>(&self, fut: F) -> Result<T, Cancelled>
    where
        F: std::future::Future<Output = T>,
    {
        tokio::select! {
            biased;
            _ = self.token.cancelled() => Err(Cancelled),
            v = fut => Ok(v),
        }
    }

    pub fn child(&self) -> CancelToken {
        self.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl From<Cancelled> for crate::error::AppError {
    fn from(_: Cancelled) -> Self {
        crate::error::AppError::Cancelled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_aborts_pending_future() {
        let tok = CancelToken::new();
        let t2 = tok.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            t2.cancel();
        });
        let res = tok
            .run(async {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                42
            })
            .await;
        assert_eq!(res, Err(Cancelled));
    }

    #[tokio::test]
    async fn lanes_are_independent() {
        let lanes = Lanes::new(2, 8);
        let p1 = lanes.acquire(Lane::High).await;
        let p2 = lanes.acquire(Lane::High).await;
        // High pool is exhausted, but the interactive lane is still free.
        let p3 = lanes.acquire(Lane::Interactive).await;
        let s = lanes.stats();
        assert_eq!(s[0].active, 1);
        assert_eq!(s[1].active, 2);
        drop((p1, p2, p3));
        assert!(lanes.stats().iter().all(|l| l.active == 0));
    }
}
