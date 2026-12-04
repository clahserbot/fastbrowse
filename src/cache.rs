//! Multi-tier cache: L1 in-memory LRU (`moka`), L2 sharded disk cache with
//! atomic writes and background LRU eviction, and singleflight coalescing so N
//! concurrent requests for the same uncached variant execute exactly one job.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use dashmap::mapref::entry::Entry;
use dashmap::DashMap;
use parking_lot::Mutex;
use tokio::sync::broadcast;

use crate::error::{AppError, AppResult};
use crate::lanes::{CancelToken, Lane, Lanes};

/// Thumbnails larger than this stay on disk only (they would evict many hot
/// small thumbnails from RAM).
pub const L1_MAX_BLOB_BYTES: usize = 64 * 1024;

/// Identity of a cached derivative: path + stat + variant parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub path: String,
    pub mtime_ns: i64,
    pub size: u64,
    pub variant: String,
    /// File extension used to pick the on-disk suffix (`.webp`).
    pub ext: &'static str,
}

impl CacheKey {
    pub fn new(path: String, mtime_ns: i64, size: u64, variant: impl Into<String>) -> Self {
        CacheKey {
            path,
            mtime_ns,
            size,
            variant: variant.into(),
            ext: "webp",
        }
    }

    pub fn raw(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.path, self.mtime_ns, self.size, self.variant
        )
    }

    /// blake3(canonical_path | mtime_ns | size | variant_params) as hex.
    pub fn hash(&self) -> String {
        blake3::hash(self.raw().as_bytes()).to_hex().to_string()
    }

    /// `<cache-dir>/ab/cd/<hash>.webp`
    pub fn disk_path(&self, root: &std::path::Path) -> PathBuf {
        let h = self.hash();
        root.join(&h[0..2]).join(&h[2..4]).join(format!("{}.{}", h, self.ext))
    }
}

#[derive(Default)]
pub struct CacheCounters {
    pub l1_hits: AtomicU64,
    pub l1_misses: AtomicU64,
    pub l2_hits: AtomicU64,
    pub l2_misses: AtomicU64,
    pub l2_writes: AtomicU64,
    pub l2_evictions: AtomicU64,
    pub l2_write_errors: AtomicU64,
    pub coalesced: AtomicU64,
    pub jobs: AtomicU64,
    pub negative_hits: AtomicU64,
}

impl CacheCounters {
    pub fn inc(&self, c: &AtomicU64) {
        c.fetch_add(1, Ordering::Relaxed);
    }
}

/// Generic L1 cache for structured metadata (listings, probes, folder stats).
/// Hits and misses are reported through the shared [`CacheCounters`] so
/// `/api/stats` shows one unified L1 hit ratio.
pub struct MetaCache<T> {
    inner: moka::future::Cache<String, Arc<T>>,
    counters: Arc<CacheCounters>,
}

impl<T: Send + Sync + 'static> MetaCache<T> {
    pub fn new(max_entries: u64, ttl: Duration, counters: Arc<CacheCounters>) -> Self {
        MetaCache {
            inner: moka::future::Cache::builder()
                .max_capacity(max_entries)
                .time_to_live(ttl)
                .build(),
            counters,
        }
    }

    pub async fn get(&self, key: &str) -> Option<Arc<T>> {
        let v = self.inner.get(key).await;
        if v.is_some() {
            self.counters.inc(&self.counters.l1_hits);
        } else {
            self.counters.inc(&self.counters.l1_misses);
        }
        v
    }

    pub async fn insert(&self, key: String, value: Arc<T>) {
        self.inner.insert(key, value).await;
    }

    pub async fn invalidate(&self, key: &str) {
        self.inner.invalidate(key).await;
    }

    pub async fn invalidate_prefix(&self, prefix: &str) {
        let keys: Vec<String> = self
            .inner
            .iter()
            .map(|(k, _)| k.as_ref().clone())
            .filter(|k| k.starts_with(prefix))
            .collect();
        if !keys.is_empty() {
            tracing::debug!(prefix, dropped = keys.len(), "meta cache invalidation");
        }
        for k in keys {
            self.inner.invalidate(&k).await;
        }
    }

    pub fn len(&self) -> u64 {
        self.inner.entry_count()
    }
}

// ---------------------------------------------------------------------------
// Singleflight
// ---------------------------------------------------------------------------

type Shared<T> = Result<Arc<T>, String>;

struct Slot<T> {
    tx: broadcast::Sender<Shared<T>>,
    token: CancelToken,
    waiters: Arc<AtomicUsize>,
}

/// Coalesces concurrent identical jobs. The first caller starts a *detached*
/// job; every caller (including the first) waits on a broadcast. The job is
/// only cancelled when the *last* waiter goes away — so one client aborting
/// does not destroy work other clients are still waiting for, while a tab
/// being closed with no other subscribers cancels the job immediately.
pub struct Singleflight<T> {
    map: Arc<DashMap<String, Arc<Slot<T>>>>,
}

impl<T: Send + Sync + 'static> Default for Singleflight<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Send + Sync + 'static> Singleflight<T> {
    pub fn new() -> Self {
        Singleflight {
            map: Arc::new(DashMap::new()),
        }
    }

    pub fn inflight(&self) -> usize {
        self.map.len()
    }

    /// Execute `job` at most once for `key` while there is at least one waiter.
    pub async fn do_once<F, Fut>(
        &self,
        key: String,
        cancel: CancelToken,
        counters: Arc<CacheCounters>,
        job: F,
    ) -> AppResult<Arc<T>>
    where
        F: FnOnce(CancelToken) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = AppResult<T>> + Send + 'static,
    {
        let mut job = Some(job);
        for attempt in 0..4 {
            let (slot, is_leader) = match self.map.entry(key.clone()) {
                Entry::Occupied(o) => (o.get().clone(), false),
                Entry::Vacant(v) => {
                    let (tx, _rx) = broadcast::channel(1);
                    let slot = Arc::new(Slot {
                        tx,
                        token: CancelToken::new(),
                        waiters: Arc::new(AtomicUsize::new(0)),
                    });
                    v.insert(slot.clone());
                    (slot, true)
                }
            };

            slot.waiters.fetch_add(1, Ordering::AcqRel);
            // Owns one waiter reference; cancels the job when it is the last one.
            let guard = WaiterGuard {
                map: self.map.clone(),
                key: key.clone(),
                slot: slot.clone(),
            };
            let mut rx = slot.tx.subscribe();

            if is_leader {
                let Some(job) = job.take() else {
                    // The job closure is consumed by the first leader; a later
                    // retry can only ever observe a cancelled/closed slot.
                    drop(guard);
                    return Err(AppError::Cancelled);
                };
                counters.inc(&counters.jobs);
                let map = self.map.clone();
                let k = key.clone();
                let s = slot.clone();
                let outer = cancel.clone();
                tokio::spawn(async move {
                    let job_token = s.token.child();
                    let res = tokio::select! {
                        biased;
                        _ = outer.cancelled() => Err(AppError::Cancelled),
                        r = job(job_token) => r,
                    };
                    // A cancelled job sends nothing: subscribers observe a closed
                    // channel and retry as the new leader.
                    if !matches!(res, Err(AppError::Cancelled)) {
                        let _ = s.tx.send(res.map(Arc::new).map_err(|e| e.to_string()));
                    }
                    map.remove(&k);
                });
            } else {
                counters.inc(&counters.coalesced);
            }

            match rx.recv().await {
                Ok(Ok(v)) => {
                    drop(guard);
                    return Ok(v);
                }
                Ok(Err(msg)) => {
                    drop(guard);
                    return Err(AppError::Internal(msg));
                }
                Err(broadcast::error::RecvError::Closed) => {
                    drop(guard);
                    if attempt + 1 == 4 {
                        return Err(AppError::Cancelled);
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
            }
        }
        Err(AppError::Cancelled)
    }
}

struct WaiterGuard<T> {
    map: Arc<DashMap<String, Arc<Slot<T>>>>,
    key: String,
    slot: Arc<Slot<T>>,
}

impl<T> Drop for WaiterGuard<T> {
    fn drop(&mut self) {
        if self.slot.waiters.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.slot.token.cancel();
            self.map.remove(&self.key);
        }
    }
}

// ---------------------------------------------------------------------------
// L2 disk cache (sharded, atomic writes, LRU eviction)
// ---------------------------------------------------------------------------

struct LruIndex {
    /// hash -> (size, last_used tick)
    files: HashMap<String, (u64, u64)>,
    /// (last_used tick, hash) -> size, ordered for eviction.
    order: BTreeMap<(u64, String), u64>,
    total: u64,
}

pub struct DiskCache {
    root: PathBuf,
    quota: u64,
    tick: AtomicU64,
    index: Mutex<LruIndex>,
}

impl DiskCache {
    /// Open (and create) the cache directory, rebuilding the in-memory LRU index
    /// from what is already on disk so restarts keep the cache warm.
    pub fn open(root: PathBuf, quota: u64) -> std::io::Result<Self> {
        std::fs::create_dir_all(&root)?;
        let mut files = HashMap::new();
        let mut order = BTreeMap::new();
        let mut total = 0u64;
        let mut max_mtime = 1u64;
        for shard1 in std::fs::read_dir(&root)? {
            let shard1 = match shard1 {
                Ok(e) => e,
                Err(_) => continue,
            };
            if !shard1.path().is_dir() {
                continue;
            }
            for shard2 in std::fs::read_dir(shard1.path())? {
                let shard2 = match shard2 {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                if !shard2.path().is_dir() {
                    continue;
                }
                for f in std::fs::read_dir(shard2.path())? {
                    let f = match f {
                        Ok(e) => e,
                        Err(_) => continue,
                    };
                    let name = f.file_name().to_string_lossy().to_string();
                    if name.contains(".tmp.") {
                        // Leftover from a crash: never trusted, never served.
                        let _ = std::fs::remove_file(f.path());
                        continue;
                    }
                    let md = match f.metadata() {
                        Ok(m) if m.is_file() => m,
                        _ => continue,
                    };
                    let hash = match name.rsplit_once('.') {
                        Some((h, _)) => h.to_string(),
                        None => name.clone(),
                    };
                    let used = md
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(1);
                    max_mtime = max_mtime.max(used);
                    let size = md.len();
                    files.insert(hash.clone(), (size, used));
                    order.insert((used, hash), size);
                    total += size;
                }
            }
        }
        let dc = DiskCache {
            root,
            quota,
            tick: AtomicU64::new(max_mtime + 1),
            index: Mutex::new(LruIndex {
                files,
                order,
                total,
            }),
        };
        dc.evict_if_needed();
        Ok(dc)
    }

    fn touch(&self, hash: &str) {
        let mut idx = self.index.lock();
        if let Some((size, old)) = idx.files.get(hash).copied() {
            let tick = self.tick.fetch_add(1, Ordering::Relaxed);
            idx.order.remove(&(old, hash.to_string()));
            idx.order.insert((tick, hash.to_string()), size);
            idx.files.insert(hash.to_string(), (size, tick));
        }
    }

    fn note_write(&self, hash: &str, size: u64) {
        let mut idx = self.index.lock();
        let tick = self.tick.fetch_add(1, Ordering::Relaxed);
        if let Some((old_size, old_tick)) = idx.files.insert(hash.to_string(), (size, tick)) {
            idx.order.remove(&(old_tick, hash.to_string()));
            idx.total = idx.total.saturating_sub(old_size);
        }
        idx.order.insert((tick, hash.to_string()), size);
        idx.total += size;
    }

    fn remove(&self, hash: &str) {
        let mut idx = self.index.lock();
        if let Some((size, tick)) = idx.files.remove(hash) {
            idx.order.remove(&(tick, hash.to_string()));
            idx.total = idx.total.saturating_sub(size);
        }
    }

    fn total(&self) -> u64 {
        self.index.lock().total
    }

    fn file_count(&self) -> u64 {
        self.index.lock().files.len() as u64
    }

    /// Synchronous eviction used at startup (before the runtime is busy).
    fn evict_if_needed(&self) {
        for victim in self.evict_locked() {
            let _ = std::fs::remove_file(victim);
        }
    }

    /// Evict least-recently-used entries until the cache is below 90% of quota.
    /// Returns the number of evicted files. The caller runs this off the async
    /// runtime because unlinking is blocking.
    fn evict_locked(&self) -> Vec<PathBuf> {
        let mut idx = self.index.lock();
        if idx.total <= self.quota {
            return Vec::new();
        }
        let target = self.quota / 10 * 9;
        let mut victims = Vec::new();
        while idx.total > target {
            let Some(((tick, hash), size)) = idx.order.iter().next().map(|(k, v)| (k.clone(), *v))
            else {
                break;
            };
            idx.order.remove(&(tick, hash.clone()));
            idx.files.remove(&hash);
            idx.total = idx.total.saturating_sub(size);
            victims.push(self.path_for(&hash));
        }
        victims
    }

    pub fn path_for(&self, hash: &str) -> PathBuf {
        self.root
            .join(&hash[0..2])
            .join(&hash[2..4])
            .join(format!("{}.webp", hash))
    }
}

// ---------------------------------------------------------------------------
// The combined cache
// ---------------------------------------------------------------------------

pub struct Cache {
    l1: moka::future::Cache<String, Bytes>,
    disk: DiskCache,
    flight: Singleflight<Bytes>,
    /// Short-lived negative cache so a broken / unsupported file is not retried
    /// hundreds of times while it scrolls through the viewport.
    negative: DashMap<String, (Instant, String)>,
    pub counters: Arc<CacheCounters>,
    evictions: AtomicU64,
}

const NEGATIVE_TTL: Duration = Duration::from_secs(60);

/// Upper bound for a single cache job. Nothing legitimate takes this long, so
/// hitting it means the job is wedged (bad file on a stalled mount, a decoder
/// that never returns).
const JOB_TIMEOUT: Duration = Duration::from_secs(60);

impl Cache {
    pub fn open(dir: PathBuf, disk_quota: u64, ram_bytes: u64) -> std::io::Result<Arc<Self>> {
        let disk = DiskCache::open(dir, disk_quota)?;
        let l1_budget = std::cmp::max(8 * 1024 * 1024, ram_bytes / 10 * 7);
        let l1 = moka::future::Cache::builder()
            .max_capacity(l1_budget)
            .weigher(|k: &String, v: &Bytes| -> u32 {
                (v.len() + k.len() + 96).min(u32::MAX as usize) as u32
            })
            .time_to_idle(Duration::from_secs(900))
            .build();
        Ok(Arc::new(Cache {
            l1,
            disk,
            flight: Singleflight::new(),
            negative: DashMap::new(),
            counters: Arc::new(CacheCounters::default()),
            evictions: AtomicU64::new(0),
        }))
    }

    pub fn counters(&self) -> &Arc<CacheCounters> {
        &self.counters
    }

    pub fn disk_bytes(&self) -> u64 {
        self.disk.total()
    }

    pub fn disk_files(&self) -> u64 {
        self.disk.file_count()
    }

    pub fn l1_entries(&self) -> u64 {
        self.l1.entry_count()
    }

    pub fn inflight(&self) -> usize {
        self.flight.inflight()
    }

    /// L1 lookup only (hot path used by the viewer to paint the cached thumbnail first).
    pub async fn l1_get(&self, key: &CacheKey) -> Option<Bytes> {
        let h = key.hash();
        match self.l1.get(&h).await {
            Some(b) => {
                self.counters.inc(&self.counters.l1_hits);
                Some(b)
            }
            None => {
                self.counters.inc(&self.counters.l1_misses);
                None
            }
        }
    }

    async fn l1_insert(&self, key: &CacheKey, bytes: Bytes) {
        if bytes.len() <= L1_MAX_BLOB_BYTES {
            self.l1.insert(key.hash(), bytes).await;
        }
    }

    async fn disk_get(&self, key: &CacheKey) -> Option<Bytes> {
        let path = key.disk_path(&self.disk.root);
        match tokio::fs::read(&path).await {
            Ok(buf) => {
                self.counters.inc(&self.counters.l2_hits);
                self.disk.touch(&key.hash());
                Some(Bytes::from(buf))
            }
            Err(_) => {
                self.counters.inc(&self.counters.l2_misses);
                self.disk.remove(&key.hash());
                None
            }
        }
    }

    /// Write to `<hash>.tmp.<pid>` and atomically rename, so a crash can never
    /// leave a partially written thumbnail under the final name.
    async fn disk_put(&self, key: &CacheKey, bytes: &Bytes) {
        let hash = key.hash();
        let final_path = self.disk.path_for(&hash);
        let tmp = final_path.with_extension(format!("webp.tmp.{}", std::process::id()));
        if let Some(parent) = final_path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                tracing::warn!("cache: mkdir failed: {e}");
                self.counters.inc(&self.counters.l2_write_errors);
                return;
            }
        }
        let write = async {
            let mut f = tokio::fs::File::create(&tmp).await?;
            f.write_all(bytes).await?;
            f.flush().await?;
            drop(f);
            tokio::fs::rename(&tmp, &final_path).await
        }
        .await;
        match write {
            Ok(()) => {
                self.counters.inc(&self.counters.l2_writes);
                self.disk.note_write(&hash, bytes.len() as u64);
                self.evict_if_needed();
            }
            Err(e) => {
                self.counters.inc(&self.counters.l2_write_errors);
                tracing::warn!("cache: write failed: {e}");
                let _ = tokio::fs::remove_file(&tmp).await;
            }
        }
    }

    fn evict_if_needed(&self) {
        if self.disk.total() <= self.disk.quota {
            return;
        }
        let victims = self.disk.evict_locked();
        if victims.is_empty() {
            return;
        }
        let n = victims.len() as u64;
        self.evictions.fetch_add(n, Ordering::Relaxed);
        self.counters.l2_evictions.fetch_add(n, Ordering::Relaxed);
        tokio::task::spawn_blocking(move || {
            for v in victims {
                let _ = std::fs::remove_file(v);
            }
        });
    }

    /// Full lookup: L1 → L2 → singleflight(`make`) → L2 + L1.
    ///
    /// `make` runs inside the lane permit, under the cancellation token. If the
    /// last interested client aborts while the job is queued, the job is
    /// dropped before it starts; if it is running, the token is cancelled and
    /// the inner future is dropped (killing any `ffmpeg` child process).
    pub async fn get_or_make<F, Fut>(
        self: &Arc<Self>,
        key: &CacheKey,
        lanes: &Arc<Lanes>,
        lane: Lane,
        cancel: CancelToken,
        make: F,
    ) -> AppResult<Bytes>
    where
        F: Fn(CancelToken) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = AppResult<Bytes>> + Send + 'static,
    {
        self.get_or_make_inner(key, lanes, Some(lane), cancel, make)
            .await
    }

    /// Same lookup chain, but the job does **not** hold a lane permit for its
    /// whole lifetime. Jobs that fan out into child jobs (a folder mosaic waits
    /// for the thumbnails of the files inside it) must use this: holding a
    /// permit while waiting for children that need the very same pool is a
    /// deadlock once the pool is saturated — every worker would be blocked on a
    /// child that can never be scheduled. Such a job acquires its permit around
    /// its own CPU work instead.
    pub async fn get_or_make_unthrottled<F, Fut>(
        self: &Arc<Self>,
        key: &CacheKey,
        lanes: &Arc<Lanes>,
        cancel: CancelToken,
        make: F,
    ) -> AppResult<Bytes>
    where
        F: Fn(CancelToken) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = AppResult<Bytes>> + Send + 'static,
    {
        self.get_or_make_inner(key, lanes, None, cancel, make).await
    }

    async fn get_or_make_inner<F, Fut>(
        self: &Arc<Self>,
        key: &CacheKey,
        lanes: &Arc<Lanes>,
        lane: Option<Lane>,
        cancel: CancelToken,
        make: F,
    ) -> AppResult<Bytes>
    where
        F: Fn(CancelToken) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = AppResult<Bytes>> + Send + 'static,
    {
        if let Some(b) = self.l1_get(key).await {
            return Ok(b);
        }
        let cache = self.clone();
        let key = key.clone();
        let lanes = lanes.clone();
        let bytes = self
            .flight
            .do_once(key.hash(), cancel, self.counters.clone(), move |token| {
                let cache = cache.clone();
                let key = key.clone();
                let lanes = lanes.clone();
                async move {
                    // Someone may have finished the job while we were queued.
                    if let Some(b) = cache.l1_get(&key).await {
                        return Ok(b);
                    }
                    if let Some(b) = cache.disk_get(&key).await {
                        cache.l1_insert(&key, b.clone()).await;
                        return Ok(b);
                    }
                    if let Some(msg) = cache.negative_get(&key.hash()) {
                        cache.counters.inc(&cache.counters.negative_hits);
                        return Err(AppError::Internal(msg));
                    }
                    let _permit = match lane {
                        Some(lane) => match token.run(lanes.acquire(lane)).await {
                            Ok(p) => Some(p),
                            Err(_) => {
                                // Dropped while queued: the job never started.
                                lanes.note_cancelled(lane);
                                return Err(AppError::Cancelled);
                            }
                        },
                        None => None,
                    };
                    // Hard ceiling: a job that hangs (a stuck decoder, an
                    // unreachable network share) must fail instead of pinning a
                    // slot and leaving every client spinning forever.
                    let job = tokio::time::timeout(JOB_TIMEOUT, token.run(make(token.clone())));
                    let outcome = match job.await {
                        Ok(r) => r,
                        Err(_) => {
                            if let Some(lane) = lane {
                                lanes.note_cancelled(lane);
                            }
                            return Err(AppError::internal("thumbnail job timed out"));
                        }
                    };
                    let bytes = match outcome {
                        Ok(Ok(b)) => b,
                        Ok(Err(e)) => {
                            if matches!(e, AppError::Cancelled) {
                                if let Some(lane) = lane {
                                    lanes.note_cancelled(lane);
                                }
                            }
                            return Err(e);
                        }
                        Err(_) => {
                            // Dropped while running: ffmpeg children are killed.
                            if let Some(lane) = lane {
                                lanes.note_cancelled(lane);
                            }
                            return Err(AppError::Cancelled);
                        }
                    };
                    if let Some(lane) = lane {
                        lanes.note_done(lane);
                    }
                    cache.disk_put(&key, &bytes).await;
                    cache.l1_insert(&key, bytes.clone()).await;
                    Ok(bytes)
                }
            })
            .await?;
        Ok((*bytes).clone())
    }

    fn negative_get(&self, hash: &str) -> Option<String> {
        if let Some(entry) = self.negative.get(hash) {
            if entry.0.elapsed() < NEGATIVE_TTL {
                return Some(entry.1.clone());
            }
            drop(entry);
            self.negative.remove(hash);
        }
        None
    }

    pub fn note_failure(&self, key: &CacheKey, msg: &str) {
        if self.negative.len() > 20_000 {
            self.negative
                .retain(|_, v| v.0.elapsed() < NEGATIVE_TTL);
        }
        self.negative
            .insert(key.hash(), (Instant::now(), msg.to_string()));
    }
}

use tokio::io::AsyncWriteExt;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_cache_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[tokio::test]
    async fn singleflight_runs_one_job_for_many_waiters() {
        let sf: Arc<Singleflight<Bytes>> = Arc::new(Singleflight::new());
        let runs = Arc::new(AtomicU32::new(0));
        let mut handles = Vec::new();
        for _ in 0..16 {
            let sf = sf.clone();
            let runs = runs.clone();
            handles.push(tokio::spawn(async move {
                sf.do_once(
                    "k".into(),
                    CancelToken::new(),
                    Arc::new(CacheCounters::default()),
                    move |_t| {
                        let runs = runs.clone();
                        async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(60)).await;
                            Ok(Bytes::from_static(b"payload"))
                        }
                    },
                )
                .await
                .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(&h.await.unwrap()[..], b"payload");
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(sf.inflight(), 0);
    }

    #[tokio::test]
    async fn singleflight_cancels_when_last_waiter_aborts() {
        let sf: Arc<Singleflight<Bytes>> = Arc::new(Singleflight::new());
        let started = Arc::new(AtomicU32::new(0));
        let s2 = sf.clone();
        let started2 = started.clone();
        let jh = tokio::spawn(async move {
            s2.do_once(
                "abort".into(),
                CancelToken::new(),
                Arc::new(CacheCounters::default()),
                move |t| {
                    let started = started2.clone();
                    async move {
                        started.fetch_add(1, Ordering::SeqCst);
                        // Never completes unless cancelled.
                        t.cancelled().await;
                        Err(AppError::Cancelled)
                    }
                },
            )
            .await
        });
        // Wait until the job is running, then drop the only waiter.
        while started.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        jh.abort();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(sf.inflight(), 0);
    }

    #[tokio::test]
    async fn l2_roundtrip_and_atomic_write() {
        let dir = tmp("l2");
        let cache = Cache::open(dir.clone(), 64 * 1024 * 1024, 32 * 1024 * 1024).unwrap();
        let key = CacheKey::new("a/b.jpg".into(), 1, 2, "sm");
        let lanes = Arc::new(Lanes::new(2, 4));
        let calls = Arc::new(AtomicU32::new(0));
        let c2 = calls.clone();
        let b1 = cache
            .get_or_make(&key, &lanes, Lane::High, CancelToken::new(), move |_| {
                let c2 = c2.clone();
                async move {
                    c2.fetch_add(1, Ordering::SeqCst);
                    Ok(Bytes::from_static(b"webp-bytes"))
                }
            })
            .await
            .unwrap();
        assert_eq!(&b1[..], b"webp-bytes");
        // Second call must be served from L1 without running the job again.
        let b2 = cache
            .get_or_make(&key, &lanes, Lane::High, CancelToken::new(), move |_| async move {
                Ok(Bytes::from_static(b"should-not-run"))
            })
            .await
            .unwrap();
        assert_eq!(&b2[..], b"webp-bytes");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(key.disk_path(&dir).exists());
        // No temp files must remain.
        let leftovers: Vec<_> = std::fs::read_dir(dir.join(&key.hash()[0..2]))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder mosaic waits for child thumbnails. If the parent held a lane
    /// permit while doing so, a saturated pool would deadlock: every worker
    /// would be blocked on a child that can never be scheduled.
    #[tokio::test]
    async fn unthrottled_parent_never_deadlocks_on_child_jobs() {
        let dir = tmp("nested");
        let cache = Cache::open(dir.clone(), 64 * 1024 * 1024, 32 * 1024 * 1024).unwrap();
        let lanes = Arc::new(Lanes::new(2, 4));
        let mut handles = Vec::new();
        for i in 0..6 {
            let cache = cache.clone();
            let lanes = lanes.clone();
            handles.push(tokio::spawn(async move {
                let parent = CacheKey::new(format!("dir{i}"), 1, 2, "folder");
                let child = CacheKey::new(format!("dir{i}/f.jpg"), 1, 2, "thumb:md");
                let c2 = cache.clone();
                let l2 = lanes.clone();
                cache
                    .get_or_make_unthrottled(&parent, &lanes, CancelToken::new(), move |tok| {
                        let c2 = c2.clone();
                        let l2 = l2.clone();
                        let child = child.clone();
                        async move {
                            c2.get_or_make(&child, &l2, Lane::High, tok, |_| async {
                                Ok(Bytes::from_static(b"tile"))
                            })
                            .await
                        }
                    })
                    .await
                    .unwrap()
            }));
        }
        for h in handles {
            let b = tokio::time::timeout(Duration::from_secs(5), h)
                .await
                .expect("parent job deadlocked waiting for its children")
                .unwrap();
            assert_eq!(&b[..], b"tile");
        }
        assert!(lanes.stats().iter().all(|l| l.active == 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn eviction_respects_quota() {
        let dir = tmp("evict");
        let cache = Cache::open(dir.clone(), 4096, 16 * 1024 * 1024).unwrap();
        let lanes = Arc::new(Lanes::new(2, 4));
        for i in 0..8u64 {
            let key = CacheKey::new(format!("f{i}.jpg"), 1, 2, "sm");
            let payload = Bytes::from(vec![7u8; 2048]);
            cache
                .get_or_make(&key, &lanes, Lane::Low, CancelToken::new(), move |_| {
                    let payload = payload.clone();
                    async move { Ok(payload) }
                })
                .await
                .unwrap();
            // Give the background unlinker a moment.
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(cache.disk_bytes() <= 4096, "disk bytes {}", cache.disk_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
