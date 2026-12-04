//! Shared application state: the single handle every handler and background
//! task receives.

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashSet;
use tokio::sync::broadcast;

use crate::cache::{Cache, CacheCounters, MetaCache};
use crate::cli::Cli;
use crate::index::Index;
use crate::lanes::Lanes;
use crate::media::video::HwAccel;
use crate::security::Security;
use crate::types::{FolderStats, ListResponse, ProbeInfo, ServerEvent};

pub struct AppState {
    pub cli: Cli,
    pub security: Arc<Security>,
    pub root: PathBuf,
    pub cache: Arc<Cache>,
    pub lanes: Arc<Lanes>,
    pub index: Arc<Index>,
    pub hw: Arc<HwAccel>,
    /// Hot directory listings (key: `<path>|<sort>|<order>|<filter>|<limit>|<offset>`).
    pub listings: MetaCache<ListResponse>,
    /// Cached ffprobe / EXIF results.
    pub probes: MetaCache<ProbeInfo>,
    /// Recursive folder sizes, keyed by relative path.
    pub folder_stats: MetaCache<FolderStats>,
    pub events: broadcast::Sender<ServerEvent>,
    /// Paths whose recursive size is currently being computed.
    pub stats_inflight: DashSet<String>,
    /// Scratch directory for the rare HEIC CLI fallback.
    pub tmp_dir: PathBuf,
    pub started: Instant,
    pub requests: AtomicU64,
    /// Set once the background indexer has finished a full pass.
    pub index_done: std::sync::atomic::AtomicBool,
}

impl AppState {
    pub fn new(
        cli: Cli,
        security: Arc<Security>,
        cache: Arc<Cache>,
        lanes: Arc<Lanes>,
        index: Arc<Index>,
        hw: Arc<HwAccel>,
        events: broadcast::Sender<ServerEvent>,
    ) -> Arc<Self> {
        let tmp_dir = cli.cache_dir.join("tmp");
        let ram = cli.ram_cache_bytes();
        let root = security.root().to_path_buf();
        let counters = cache.counters().clone();
        let listings = MetaCache::new(4_096, Duration::from_secs(30), counters.clone());
        let probes = MetaCache::new(
            std::cmp::max(4_096, ram / 8192),
            Duration::from_secs(3600),
            counters.clone(),
        );
        let folder_stats = MetaCache::new(16_384, Duration::from_secs(900), counters);
        Arc::new(AppState {
            cli,
            security,
            root,
            cache,
            lanes,
            index,
            hw,
            listings,
            probes,
            folder_stats,
            events,
            started: Instant::now(),
            requests: AtomicU64::new(0),
            index_done: std::sync::atomic::AtomicBool::new(false),
            stats_inflight: DashSet::new(),
            tmp_dir,
        })
    }

    pub fn counters(&self) -> &Arc<CacheCounters> {
        self.cache.counters()
    }

    pub fn broadcast(&self, ev: ServerEvent) {
        let _ = self.events.send(ev);
    }

    /// Drop every cached artefact that depends on `rel` (and, for directories,
    /// everything below it).
    pub async fn invalidate(&self, rel: &str) {
        if rel.is_empty() {
            // Root keys start with the `|` separator; an empty prefix would
            // match *every* cached listing.
            self.listings.invalidate_prefix("|").await;
        } else {
            self.listings.invalidate_prefix(&format!("{rel}|")).await;
            self.listings.invalidate_prefix(&format!("{rel}/")).await;
            self.probes.invalidate(rel).await;
            self.folder_stats.invalidate(rel).await;
        }
        // Ancestors cached their own (stale) recursive stats.
        let mut p = crate::util::parent_rel(rel);
        while let Some(anc) = p {
            self.folder_stats.invalidate(&anc).await;
            self.listings.invalidate_prefix(&format!("{anc}|")).await;
            if anc.is_empty() {
                break;
            }
            p = crate::util::parent_rel(&anc);
        }
    }
}
