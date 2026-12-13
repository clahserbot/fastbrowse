//! Directory listing, tree, search, folder statistics, SSE events, telemetry and
//! the background indexer / filesystem-watcher glue.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use serde_json::json;
use tokio_stream::wrappers::BroadcastStream;

use crate::api::{json_response, query_get, query_u64, target};
use crate::error::{AppError, AppResult};
use crate::index::{self, FsChange, Row};
use crate::lanes::{CancelToken, Lane};
use crate::security::Security;
use crate::state::AppState;
use crate::types::{Entry, FolderStats, ListResponse, SearchHit, SearchResponse, ServerEvent, TreeNode};
use crate::util::{self, MediaKind};

const DEFAULT_LIMIT: usize = 20_000;
const MAX_LIMIT: usize = 100_000;

// ---------------------------------------------------------------------------
// /api/list
// ---------------------------------------------------------------------------

pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let started = Instant::now();
    state.requests.fetch_add(1, Ordering::Relaxed);
    let rel = query_get(&q, "path");
    let sort = match query_get(&q, "sort").as_str() {
        "size" | "mtime" | "type" | "duration" => query_get(&q, "sort"),
        _ => "name".to_string(),
    };
    let order = if query_get(&q, "order") == "desc" {
        "desc"
    } else {
        "asc"
    };
    let filter = query_get(&q, "filter");
    let limit = (query_u64(&q, "limit", DEFAULT_LIMIT as u64) as usize).clamp(1, MAX_LIMIT);
    let offset = query_u64(&q, "offset", 0) as usize;

    let t = target(&state, &rel).await?;
    if !t.is_dir {
        return Err(AppError::bad("not a directory"));
    }

    let key = format!(
        "{}|{}|{}|{}|{}|{}",
        t.rel, sort, order, filter, limit, offset
    );
    // Cheap freshness verification: a directory whose mtime did not move cannot
    // have gained or lost entries, so the cached listing is still exact.
    if let Some(cached) = state.listings.get(&key).await {
        if cached.dir_mtime_ns == t.mtime_ns {
            let mut hit = (*cached).clone();
            hit.cached = true;
            hit.generated_ms = started.elapsed().as_millis() as u64;
            return Ok(json_response(&hit));
        }
        state.listings.invalidate(&key).await;
    }

    let state2 = state.clone();
    let abs = t.abs.clone();
    let rel2 = t.rel.clone();
    let filter2 = filter.clone();
    let sort2 = sort.clone();
    let descending = order == "desc";
    let mut listing = tokio::task::spawn_blocking(move || -> AppResult<ListResponse> {
        let t0 = Instant::now();
        let mut entries = read_dir_entries(&state2.security, &abs, &rel2)?;
        let t_read = t0.elapsed();
        // Index enrichment (codecs, dimensions, recursive sizes) is only needed
        // for the rows we return — or for every row when sorting by duration —
        // so a 50 000-entry directory no longer pays for a 50 000-row merge.
        let enrich_all = sort2 == "duration";
        if enrich_all {
            enrich_from_index(&state2, &rel2, &mut entries);
        }
        let t_enrich = t0.elapsed();
        let (dirs, files, total_size) = summarise(&entries);
        sort_entries(&mut entries, &sort2, descending);
        let t_sort = t0.elapsed();
        let matched = apply_filter(entries, &filter2);
        let count = matched.len();
        let mut page: Vec<Entry> = matched.into_iter().skip(offset).take(limit).collect();
        if !enrich_all {
            enrich_from_index(&state2, &rel2, &mut page);
        }
        if count > 2_000 {
            tracing::debug!(
                rel = %rel2,
                count,
                read_ms = t_read.as_millis(),
                enrich_ms = (t_enrich - t_read).as_millis(),
                sort_ms = (t_sort - t_enrich).as_millis(),
                total_ms = t_sort.as_millis(),
                "listing phases"
            );
        }
        Ok(ListResponse {
            path: rel2.clone(),
            parent: util::parent_rel(&rel2),
            name: if rel2.is_empty() {
                state2
                    .root
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "/".into())
            } else {
                rel2.rsplit('/').next().unwrap_or("").to_string()
            },
            dir_mtime_ns: 0, // filled in below from the stat result
            dir_ver: String::new(),
            count,
            dirs,
            files,
            total_size,
            entries: page,
            truncated: false,
            cached: false,
            generated_ms: 0,
        })
    })
    .await
    .map_err(AppError::from)??;

    listing.dir_mtime_ns = t.mtime_ns;
    listing.dir_ver = t.ver.clone();
    listing.truncated = listing.count > offset + listing.entries.len();
    listing.generated_ms = started.elapsed().as_millis() as u64;

    state
        .listings
        .insert(key, Arc::new(listing.clone()))
        .await;
    Ok(json_response(&listing))
}

/// Read one directory on the blocking pool.
///
/// `stat()` dominates a cold listing (50 000 entries: ~260 ms of `lstat` on
/// ext4, ~540 ms on overlayfs) so it is deliberately kept *sequential*: on
/// overlayfs / network filesystems a parallel stat storm measured 20x slower
/// than the sequential loop because every call takes the same inode lock.
pub fn read_dir_entries(security: &Security, abs: &Path, rel: &str) -> AppResult<Vec<Entry>> {
    let rd = std::fs::read_dir(abs)?;
    let mut names: Vec<String> = Vec::with_capacity(256);
    let mut mov_stems: HashSet<String> = HashSet::new();

    // Pass 1: readdir only, no syscalls beyond getdents.
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if security.is_ignored(&e.path()) {
            continue; // our own cache directory, never listed
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() && !security.is_inside(&e.path()) {
            // A symlink escaping the served root is never exposed.
            continue;
        }
        if ft.is_file() && util::extension_of(&e.path()).as_deref() == Some("mov") {
            mov_stems.insert(util::stem_of(&e.path()).to_ascii_lowercase());
        }
        names.push(name);
    }

    // Pass 2: one stat per entry (`symlink_metadata` keeps lstat semantics, so
    // a symlink is listed as a symlink and only exposed when it stays inside
    // the root).
    let stats: Vec<Option<std::fs::Metadata>> = names
        .iter()
        .map(|n| std::fs::symlink_metadata(abs.join(n)).ok())
        .collect();

    let mut out: Vec<Entry> = Vec::with_capacity(names.len());
    for (name, meta) in names.into_iter().zip(stats) {
        let Some(meta) = meta else { continue };
        let child_rel = util::join_rel(rel, &name);
        let kind = if meta.is_dir() {
            MediaKind::Other
        } else {
            MediaKind::from_path(Path::new(&name))
        };
        let mtime_ns = util::mtime_ns_of(&meta);
        let size = if meta.is_dir() { 0 } else { meta.len() };
        let live = if matches!(kind, MediaKind::Image | MediaKind::Heic) {
            let stem = util::stem_of(Path::new(&name)).to_ascii_lowercase();
            if mov_stems.contains(&stem) {
                Some(util::join_rel(rel, &format!("{stem}.mov")))
            } else {
                None
            }
        } else {
            None
        };
        out.push(Entry {
            name,
            path: child_rel,
            parent: rel.to_string(),
            is_dir: meta.is_dir(),
            size,
            mtime: mtime_ns.div_euclid(1_000_000),
            mtime_ns,
            kind,
            ver: format!("{mtime_ns}_{size}"),
            width: None,
            height: None,
            duration_ms: None,
            video_codec: None,
            audio_codec: None,
            pix_fmt: None,
            recursive_size: None,
            recursive_count: None,
            live,
        });
    }
    Ok(out)
}

/// Merge already-known probe data / recursive sizes from the SQLite index.
fn enrich_from_index(state: &AppState, rel: &str, entries: &mut [Entry]) {
    let Ok(rows) = state.index.children(rel) else {
        return;
    };
    let mut by_path: HashMap<&str, &Row> = HashMap::with_capacity(rows.len());
    for r in &rows {
        by_path.insert(r.path.as_str(), r);
    }
    for e in entries.iter_mut() {
        let Some(r) = by_path.get(e.path.as_str()) else {
            continue;
        };
        if r.mtime_ns != e.mtime_ns || r.is_dir != e.is_dir {
            continue; // stale row: the watcher has not caught up yet
        }
        e.width = r.width;
        e.height = r.height;
        e.duration_ms = r.duration_ms;
        e.video_codec = r.video_codec.clone();
        e.audio_codec = r.audio_codec.clone();
        e.pix_fmt = r.pix_fmt.clone();
        e.recursive_size = r.recursive_size;
        e.recursive_count = r.recursive_count;
    }
}

fn summarise(entries: &[Entry]) -> (usize, usize, u64) {
    let mut dirs = 0usize;
    let mut files = 0usize;
    let mut total = 0u64;
    for e in entries {
        if e.is_dir {
            dirs += 1;
        } else {
            files += 1;
            total = total.saturating_add(e.size);
        }
    }
    (dirs, files, total)
}

fn kind_rank(k: MediaKind) -> u8 {
    match k {
        MediaKind::Image | MediaKind::Heic | MediaKind::Raw => 0,
        MediaKind::Video => 1,
        MediaKind::Audio => 2,
        MediaKind::Pdf | MediaKind::Markdown => 3,
        MediaKind::Text | MediaKind::Code => 4,
        MediaKind::Archive => 5,
        MediaKind::Other => 6,
    }
}

fn sort_entries(entries: &mut Vec<Entry>, sort: &str, descending: bool) {
    use std::cmp::Ordering;
    // Tokenise every name once: natural comparison used to re-walk both names
    // on each of the ~800 000 comparisons a 50 000-entry sort performs.
    let keys: Vec<Vec<util::NaturalToken>> = entries
        .iter()
        .map(|e| util::natural_tokens(&e.name))
        .collect();
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&ia, &ib| {
        let (a, b) = (&entries[ia], &entries[ib]);
        // Directories always lead, like every desktop file manager.
        let dirs = b.is_dir.cmp(&a.is_dir);
        if dirs != Ordering::Equal {
            return dirs;
        }
        let natural = || util::natural_tokens_cmp(&keys[ia], &a.name, &keys[ib], &b.name);
        let ord = match sort {
            "size" => a.size.cmp(&b.size).then_with(natural),
            "mtime" => a.mtime_ns.cmp(&b.mtime_ns).then_with(natural),
            "type" => kind_rank(a.kind).cmp(&kind_rank(b.kind)).then_with(natural),
            "duration" => a
                .duration_ms
                .unwrap_or(-1)
                .cmp(&b.duration_ms.unwrap_or(-1))
                .then_with(natural),
            _ => natural(),
        };
        if descending {
            ord.reverse()
        } else {
            ord
        }
    });
    // Permute by index: every slot is taken exactly once, no clones.
    let mut slots: Vec<Option<Entry>> = entries.drain(..).map(Some).collect();
    *entries = order
        .into_iter()
        .map(|i| slots[i].take().expect("each index is used once"))
        .collect();
}

fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    util::natural_cmp(a, b)
}
fn apply_filter(entries: Vec<Entry>, filter: &str) -> Vec<Entry> {
    let f = filter.trim();
    if f.is_empty() {
        return entries;
    }
    if let Some(kind) = f.strip_prefix("type:") {
        return entries
            .into_iter()
            .filter(|e| match kind {
                "image" => matches!(e.kind, MediaKind::Image | MediaKind::Heic | MediaKind::Raw),
                "video" => e.kind == MediaKind::Video,
                "audio" => e.kind == MediaKind::Audio,
                "doc" => matches!(
                    e.kind,
                    MediaKind::Pdf | MediaKind::Markdown | MediaKind::Text | MediaKind::Code
                ),
                "folder" => e.is_dir,
                _ => true,
            })
            .collect();
    }
    let needle = f.to_lowercase();
    entries
        .into_iter()
        .filter(|e| util::contains_ci(&e.name, &needle))
        .collect()
}

/// Collect the subfolders of a directory for the sidebar tree.
///
/// Hidden entries (a leading dot) belong to the library and are listed like
/// every other folder — they are simply sorted in front of the visible ones.
fn tree_nodes(abs: &Path, rel: &str) -> Vec<TreeNode> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(abs) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() && !ft.is_symlink() {
            continue;
        }
        let path = e.path();
        if ft.is_symlink() && !path.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let has_children = std::fs::read_dir(&path)
            .map(|rd| {
                rd.flatten().any(|c| {
                    c.file_type()
                        .map(|t| t.is_dir() || t.is_symlink())
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        let child = util::join_rel(rel, &name);
        out.push(TreeNode {
            name,
            path: child,
            is_dir: true,
            has_children,
        });
        if out.len() >= 5_000 {
            break;
        }
    }
    out.sort_by(|a, b| natural(&a.name, &b.name));
    out
}

// ---------------------------------------------------------------------------
// /api/tree
// ---------------------------------------------------------------------------

pub async fn tree(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if !t.is_dir {
        return Err(AppError::bad("not a directory"));
    }
    let abs = t.abs.clone();
    let rel2 = t.rel.clone();
    let nodes = tokio::task::spawn_blocking(move || tree_nodes(&abs, &rel2)).await?;

    Ok(json_response(&json!({
        "path": t.rel,
        "parent": util::parent_rel(&t.rel),
        "children": nodes,
    })))
}

// ---------------------------------------------------------------------------
// /api/search
// ---------------------------------------------------------------------------

pub async fn search(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let started = Instant::now();
    let query = query_get(&q, "q");
    let scope = query_get(&q, "scope");
    let kind = query_get(&q, "type");
    let limit = query_u64(&q, "limit", 300).clamp(1, 5_000) as usize;
    if query.trim().is_empty() {
        return Ok(json_response(&SearchResponse {
            query,
            total: 0,
            truncated: false,
            hits: Vec::new(),
            took_ms: 0,
        }));
    }
    let idx = state.index.clone();
    let (query2, scope2, kind2) = (query.clone(), scope.clone(), kind.clone());
    let rows = tokio::task::spawn_blocking(move || idx.search(&query2, &scope2, &kind2, limit + 1))
        .await
        .map_err(AppError::from)??;
    let truncated = rows.len() > limit;
    let hits: Vec<SearchHit> = rows
        .into_iter()
        .take(limit)
        .map(|(r, score)| SearchHit {
            entry: r.to_entry(),
            score,
        })
        .collect();
    Ok(json_response(&SearchResponse {
        query,
        total: hits.len(),
        truncated,
        hits,
        took_ms: started.elapsed().as_millis() as u64,
    }))
}

// ---------------------------------------------------------------------------
// /api/folder-stats
// ---------------------------------------------------------------------------

pub async fn folder_stats(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let wait = query_get(&q, "wait") == "1";
    let t = target(&state, &rel).await?;
    if !t.is_dir {
        return Err(AppError::bad("not a directory"));
    }
    if let Some(s) = state.folder_stats.get(&t.rel).await {
        return Ok(json_response(&*s));
    }
    if let Ok(Some(row)) = state.index.get(&t.rel) {
        if let (Some(size), Some(count)) = (row.recursive_size, row.recursive_count) {
            let stats = Arc::new(FolderStats {
                path: t.rel.clone(),
                size,
                files: count,
                dirs: 0,
                pending: false,
                computed_ms: util::now_ms() as i64,
            });
            state.folder_stats.insert(t.rel.clone(), stats.clone()).await;
            return Ok(json_response(&*stats));
        }
    }

    let pending = Arc::new(FolderStats {
        path: t.rel.clone(),
        pending: true,
        ..Default::default()
    });
    if !wait {
        // Never block navigation on recursive sizing: answer immediately and
        // compute in the background, then push the result over SSE.
        spawn_stats_job(state.clone(), t.rel.clone(), t.abs.clone());
        return Ok(json_response(&*pending));
    }

    let abs = t.abs.clone();
    let rel2 = t.rel.clone();
    let (size, files, dirs) = tokio::task::spawn_blocking(move || walk_size(&abs))
        .await
        .map_err(AppError::from)?;
    let stats = Arc::new(FolderStats {
        path: rel2.clone(),
        size,
        files,
        dirs,
        pending: false,
        computed_ms: util::now_ms() as i64,
    });
    let _ = state.index.set_folder_stats(&rel2, size, files);
    state.folder_stats.insert(rel2, stats.clone()).await;
    Ok(json_response(&*stats))
}

fn spawn_stats_job(state: Arc<AppState>, rel: String, abs: PathBuf) {
    if !state.stats_inflight.insert(rel.clone()) {
        return; // already running for this path
    }
    tokio::spawn(async move {
        let permit = state.lanes.acquire(Lane::Low).await;
        let abs2 = abs.clone();
        let res = tokio::task::spawn_blocking(move || walk_size(&abs2)).await;
        drop(permit);
        state.stats_inflight.remove(&rel);
        if let Ok((size, files, dirs)) = res {
            let stats = Arc::new(FolderStats {
                path: rel.clone(),
                size,
                files,
                dirs,
                pending: false,
                computed_ms: util::now_ms() as i64,
            });
            let _ = state.index.set_folder_stats(&rel, size, files);
            state.folder_stats.insert(rel.clone(), stats.clone()).await;
            state.broadcast(ServerEvent::Stats {
                path: rel,
                size,
                files,
                dirs,
            });
        }
    });
}

/// Recursive size / counts. Bounded so a pathological tree cannot hang a worker.
fn walk_size(root: &Path) -> (u64, u64, u64) {
    let mut size = 0u64;
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut stack = vec![root.to_path_buf()];
    let started = Instant::now();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                dirs += 1;
                stack.push(e.path());
            } else if ft.is_file() {
                files += 1;
                if let Ok(m) = e.metadata() {
                    size = size.saturating_add(m.len());
                }
            }
            if (files + dirs) % 4096 == 0 && started.elapsed() > Duration::from_secs(120) {
                return (size, files, dirs);
            }
        }
    }
    (size, files, dirs)
}

// ---------------------------------------------------------------------------
// /api/events (SSE)
// ---------------------------------------------------------------------------

pub async fn events(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let rx = state.events.subscribe();
    // Every new connection is told where the indexer stands right now: a browser
    // that opens after the scan finished (or that lost its SSE stream) would
    // otherwise wait forever for a progress event that already happened.
    let indexed = state.index.indexed.load(Ordering::Relaxed);
    let done = state.index.done.load(Ordering::Relaxed);
    let initial = futures::stream::iter(vec![
        Ok::<_, std::convert::Infallible>(
            Event::default()
                .event("hello")
                .data(json!({"t": util::now_ms()}).to_string()),
        ),
        Ok(Event::default().event("index").data(
            json!({"indexed": indexed, "total": indexed, "done": done}).to_string(),
        )),
    ]);
    let live = BroadcastStream::new(rx).filter_map(|msg| async move {
        match msg {
            Ok(ev) => {
                let name = match &ev {
                    ServerEvent::Fs { .. } => "fs",
                    ServerEvent::Index { .. } => "index",
                    ServerEvent::Stats { .. } => "stats",
                };
                Some(Ok::<_, std::convert::Infallible>(
                    Event::default()
                        .event(name)
                        .data(serde_json::to_string(&ev).unwrap_or_default()),
                ))
            }
            Err(_) => None, // lagged: the next event carries the full state
        }
    });
    let _ = headers;
    Sse::new(initial.chain(live))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response()
}

// ---------------------------------------------------------------------------
// /api/stats
// ---------------------------------------------------------------------------

pub async fn stats(State(state): State<Arc<AppState>>) -> AppResult<Response> {
    let c = state.counters().clone();
    let l1_hits = c.l1_hits.load(Ordering::Relaxed);
    let l1_misses = c.l1_misses.load(Ordering::Relaxed);
    let l2_hits = c.l2_hits.load(Ordering::Relaxed);
    let l2_misses = c.l2_misses.load(Ordering::Relaxed);
    let ratio = |h: u64, m: u64| -> f64 {
        let t = h + m;
        if t == 0 {
            0.0
        } else {
            (h as f64 / t as f64 * 1000.0).round() / 10.0
        }
    };
    Ok(json_response(&json!({
        "uptime_s": state.started.elapsed().as_secs(),
        "requests": state.requests.load(Ordering::Relaxed),
        "l1": {
            "hits": l1_hits,
            "misses": l1_misses,
            "hit_rate": ratio(l1_hits, l1_misses),
            "entries": state.cache.l1_entries(),
            "listings": state.listings.len(),
            "probes": state.probes.len(),
        },
        "l2": {
            "hits": l2_hits,
            "misses": l2_misses,
            "hit_rate": ratio(l2_hits, l2_misses),
            "bytes": state.cache.disk_bytes(),
            "files": state.cache.disk_files(),
            "quota_bytes": state.cli.disk_cache_bytes(),
            "evictions": c.l2_evictions.load(Ordering::Relaxed),
            "write_errors": c.l2_write_errors.load(Ordering::Relaxed),
        },
        "jobs": {
            "started": c.jobs.load(Ordering::Relaxed),
            "coalesced": c.coalesced.load(Ordering::Relaxed),
            "inflight": state.cache.inflight(),
            "negative_hits": c.negative_hits.load(Ordering::Relaxed),
        },
        "lanes": state.lanes.stats(),
        "index": {
            "files": state.index.file_count(),
            "dirs": state.index.dir_count(),
            "indexed_this_run": state.index.indexed.load(Ordering::Relaxed),
            "complete": state.index.done.load(Ordering::Relaxed),
        },
        "hwaccel": {
            "kind": state.hw.kind.as_str(),
            "label": state.hw.label,
            "device": state.hw.device,
            "encoder": state.hw.encoder,
        },
        "read_only": state.cli.read_only,
        "prewarm": state.cli.prewarm,
        "root": state.root.to_string_lossy(),
        "now_ms": util::now_ms(),
    })))
}

// ---------------------------------------------------------------------------
// Background: watcher consumer + indexer (+ optional prewarmer)
// ---------------------------------------------------------------------------

pub fn spawn_background(state: Arc<AppState>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<FsChange>();
    if let Err(e) = index::spawn_watcher(state.root.clone(), tx) {
        tracing::warn!("filesystem watcher unavailable: {e}");
    }

    // Watcher consumer: coalesce bursts, update the index, drop cached listings.
    let st = state.clone();
    tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            // 120ms debounce window.
            let deadline = tokio::time::Instant::now() + Duration::from_millis(120);
            while let Ok(Some(next)) = tokio::time::timeout_at(deadline, rx.recv()).await {
                batch.push(next);
            }
            apply_changes(&st, &batch).await;
        }
    });

    // Indexer: breadth-first scan, always on the low-priority lane.
    tokio::spawn(async move {
        index_all(state).await;
    });
}

async fn apply_changes(state: &Arc<AppState>, changes: &[FsChange]) {
    // A noisy writer (a log file inside the root, a sync client) can emit
    // hundreds of thousands of events for the same path; collapse them before
    // touching SQLite or the caches.
    let mut seen: HashMap<PathBuf, (bool, bool)> = HashMap::with_capacity(changes.len());
    for ch in changes {
        if state.security.is_ignored(&ch.path) {
            continue; // our own cache/index lives inside the served root
        }
        let rel = state.security.to_rel(&ch.path);
        if rel.is_empty() {
            continue;
        }
        let entry = seen.entry(ch.path.clone()).or_insert((false, false));
        entry.0 |= ch.removed;
        entry.1 &= ch.metadata_only;
    }
    if seen.len() > 64 {
        tracing::debug!(events = changes.len(), distinct = seen.len(), "fs change burst");
    }

    let mut rows = Vec::new();
    let mut removed = Vec::new();
    for (path, (gone, metadata_only)) in seen {
        let rel = state.security.to_rel(&path);
        if gone {
            removed.push(rel);
            continue;
        }
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            removed.push(rel);
            continue;
        };
        if metadata_only {
            // Reading a directory bumps its atime, which arrives here on every
            // listing. Only act when the stat really differs from what the
            // index holds (a `touch` moves mtime and therefore every cache key).
            let row = Row::from_meta(&rel, &meta);
            let idx = state.index.clone();
            let rel_c = rel.clone();
            let known = tokio::task::spawn_blocking(move || idx.get(&rel_c))
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten();
            if known.is_some_and(|k| {
                k.size == row.size && k.mtime_ns == row.mtime_ns && k.is_dir == row.is_dir
            }) {
                continue;
            }
        }
        rows.push(Row::from_meta(&rel, &meta));
    }
    if !rows.is_empty() {
        let idx = state.index.clone();
        let r = rows.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || idx.upsert_many(&r))
            .await
            .map_err(AppError::from)
            .and_then(|x| x)
        {
            tracing::warn!("index update failed: {e}");
        }
    }
    for rel in removed {
        let idx = state.index.clone();
        let r = rel.clone();
        let _ = tokio::task::spawn_blocking(move || idx.delete_path(&r)).await;
        state.invalidate(&rel).await;
        state.broadcast(ServerEvent::Fs {
            path: rel,
            action: "removed",
        });
    }
    for row in &rows {
        let parent = util::parent_rel(&row.path).unwrap_or_default();
        state.invalidate(&row.path).await;
        state.invalidate(&parent).await;
        state.broadcast(ServerEvent::Fs {
            path: row.path.clone(),
            action: "changed",
        });
    }
}

async fn index_all(state: Arc<AppState>) {
    state.index.done.store(false, Ordering::Relaxed);
    let mut queue: std::collections::VecDeque<(PathBuf, String)> = std::collections::VecDeque::new();
    queue.push_back((state.root.clone(), String::new()));
    let mut batch: Vec<Row> = Vec::with_capacity(512);
    let mut last_report = Instant::now();
    let prewarm = state.cli.prewarm;

    while let Some((abs, rel)) = queue.pop_front() {
        // Yield to live traffic: every directory costs one low-lane permit.
        let permit = state.lanes.acquire(Lane::Low).await;
        let rel_c = rel.clone();
        let read = tokio::task::spawn_blocking({
            let abs = abs.clone();
            let ignored = state.security.ignored_dir().map(|p| p.to_path_buf());
            move || read_dir_rows(&abs, &rel_c, ignored.as_deref())
        })
        .await;
        drop(permit);
        let Ok(Ok((rows, subdirs))) = read else {
            continue;
        };
        let media: Vec<Row> = rows
            .iter()
            .filter(|r| !r.is_dir && (r.kind.is_image() || r.kind.is_video()))
            .cloned()
            .collect();
        batch.extend(rows);
        for d in subdirs {
            queue.push_back(d);
        }

        if batch.len() >= 512 {
            flush_rows(&state, &mut batch).await;
        }
        if last_report.elapsed() > Duration::from_secs(2) {
            state.broadcast(ServerEvent::Index {
                indexed: state.index.indexed.load(Ordering::Relaxed),
                total: state.index.indexed.load(Ordering::Relaxed),
                done: false,
            });
            last_report = Instant::now();
        }

        if prewarm {
            prewarm_dir(&state, &abs, &rel, &media).await;
        }
    }
    flush_rows(&state, &mut batch).await;
    state.index.done.store(true, Ordering::Relaxed);
    state.index_done.store(true, Ordering::Relaxed);
    state.broadcast(ServerEvent::Index {
        indexed: state.index.indexed.load(Ordering::Relaxed),
        total: state.index.indexed.load(Ordering::Relaxed),
        done: true,
    });
    tracing::info!(
        "index complete: {} files, {} dirs",
        state.index.file_count(),
        state.index.dir_count()
    );
    // Reconcile the index with the filesystem once per full pass (covers any
    // watcher gap: unmounts, network filesystems, missed events).
    let _permit = state.lanes.acquire(Lane::Low).await;
    let idx = state.index.clone();
    let root = state.root.clone();
    match tokio::task::spawn_blocking(move || idx.prune_missing(&root)).await {
        Ok(Ok(n)) if n > 0 => tracing::info!("pruned {n} stale index rows"),
        Ok(Err(e)) => tracing::warn!("index prune failed: {e}"),
        _ => {}
    }
}

async fn flush_rows(state: &Arc<AppState>, batch: &mut Vec<Row>) {
    if batch.is_empty() {
        return;
    }
    let idx = state.index.clone();
    let rows = std::mem::take(batch);
    let n = rows.len() as u64;
    match tokio::task::spawn_blocking(move || idx.upsert_many(&rows))
        .await
        .map_err(AppError::from)
        .and_then(|x| x)
    {
        Ok(()) => {
            state.index.indexed.fetch_add(n, Ordering::Relaxed);
        }
        Err(e) => tracing::warn!("index upsert failed: {e}"),
    }
}

fn read_dir_rows(
    abs: &Path,
    rel: &str,
    ignored: Option<&Path>,
) -> AppResult<(Vec<Row>, Vec<(PathBuf, String)>)> {
    let mut rows = Vec::new();
    let mut subdirs = Vec::new();
    for e in std::fs::read_dir(abs)?.flatten() {
        if ignored.is_some_and(|ig| e.path().starts_with(ig)) {
            continue; // never index our own cache directory
        }
        let Ok(meta) = e.metadata() else { continue };
        let name = e.file_name().to_string_lossy().to_string();
        let child = util::join_rel(rel, &name);
        if meta.is_dir() {
            subdirs.push((e.path(), child.clone()));
        }
        rows.push(Row::from_meta(&child, &meta));
    }
    Ok((rows, subdirs))
}

/// Pre-generate thumbnails (and folder mosaics) at low priority. Every job goes
/// through the shared singleflight cache, so a live request for the same key
/// joins the in-flight job instead of racing it.
async fn prewarm_dir(state: &Arc<AppState>, abs: &Path, rel: &str, media: &[Row]) {
    let token = CancelToken::new();
    let paths: Vec<String> = media.iter().map(|r| r.path.clone()).collect();
    let mut jobs = futures::stream::iter(paths)
        .map(|path| {
            let state = state.clone();
            let token = token.clone();
            async move {
                let Ok(t) = target(&state, &path).await else {
                    return;
                };
                let _ = crate::api::media::thumb_bytes(&state, &t, "md", Lane::Low, token).await;
            }
        })
        .buffer_unordered(2);
    while jobs.next().await.is_some() {}

    let dir_token = CancelToken::new();
    if let Ok(t) = target(state, rel).await {
        let _ = crate::api::media::folder_mosaic(state, &t, Lane::Low, dir_token).await;
    }
    let _ = abs;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_fs_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn the_tree_lists_hidden_folders() {
        let root = tmpdir("tree");
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join(".hidden/inner")).unwrap();
        std::fs::create_dir_all(root.join("visible")).unwrap();
        std::fs::write(root.join("visible/file.txt"), b"x").unwrap();

        let names: Vec<String> = tree_nodes(&root, "").into_iter().map(|n| n.name).collect();
        assert!(names.contains(&".hidden".to_string()), "{names:?}");
        assert!(names.contains(&"visible".to_string()), "{names:?}");

        // The hidden folder is a node of its own and its children are found.
        let nodes = tree_nodes(&root, "");
        let hidden = nodes.iter().find(|n| n.name == ".hidden").unwrap();
        assert!(hidden.has_children);
        assert_eq!(hidden.path, ".hidden");
        assert!(tree_nodes(&root.join(".hidden"), ".hidden")
            .iter()
            .any(|n| n.name == "inner"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_listing_shows_hidden_entries_of_subfolders() {
        let root = tmpdir("hidden");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join(".hidden"), b"x").unwrap();
        std::fs::write(root.join("sub/.hidden"), b"x").unwrap();
        std::fs::write(root.join("sub/visible.txt"), b"x").unwrap();

        let security = Security::new(&root).unwrap();
        let root_names: Vec<String> = read_dir_entries(&security, &root, "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(root_names.contains(&".hidden".to_string()), "{root_names:?}");

        let names: Vec<String> = read_dir_entries(&security, &root.join("sub"), "sub")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&".hidden".to_string()), "{names:?}");
        assert!(names.contains(&"visible.txt".to_string()), "{names:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
