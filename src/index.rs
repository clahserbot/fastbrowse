//! Persistent SQLite index (WAL) + live filesystem watcher.
//!
//! The index stores one row per path with the cheap `stat` metadata plus the
//! expensive probe results (dimensions, duration, codecs) and cached recursive
//! folder sizes. It is *never* on the critical path of a listing: `/api/list`
//! reads the directory directly and only consults the index to enrich entries
//! with already known probe data.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{AppError, AppResult};
use crate::types::Entry;
use crate::util::{self, MediaKind};

#[derive(Debug, Clone)]
pub struct Row {
    pub path: String,
    pub parent: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ns: i64,
    pub kind: MediaKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<i64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub pix_fmt: Option<String>,
    pub recursive_size: Option<u64>,
    pub recursive_count: Option<u64>,
}

impl Row {
    /// Build a row from `stat` metadata alone (no probing).
    pub fn from_meta(rel: &str, meta: &std::fs::Metadata) -> Row {
        let is_dir = meta.is_dir();
        let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
        let parent = util::parent_rel(rel).unwrap_or_default();
        Row {
            path: rel.to_string(),
            parent,
            name,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            mtime_ns: util::mtime_ns_of(meta),
            kind: if is_dir {
                MediaKind::Other
            } else {
                MediaKind::from_path(Path::new(rel))
            },
            width: None,
            height: None,
            duration_ms: None,
            video_codec: None,
            audio_codec: None,
            pix_fmt: None,
            recursive_size: None,
            recursive_count: None,
        }
    }

    pub fn to_entry(&self) -> Entry {
        Entry {
            name: self.name.clone(),
            path: self.path.clone(),
            parent: self.parent.clone(),
            is_dir: self.is_dir,
            size: self.size,
            mtime: self.mtime_ns.div_euclid(1_000_000),
            mtime_ns: self.mtime_ns,
            kind: self.kind,
            ver: format!("{}_{}", self.mtime_ns, self.size),
            width: self.width,
            height: self.height,
            duration_ms: self.duration_ms,
            video_codec: self.video_codec.clone(),
            audio_codec: self.audio_codec.clone(),
            pix_fmt: self.pix_fmt.clone(),
            recursive_size: self.recursive_size,
            recursive_count: self.recursive_count,
            live: None,
        }
    }
}

/// A filesystem change reported by the watcher.
#[derive(Debug, Clone)]
pub struct FsChange {
    pub path: PathBuf,
    pub removed: bool,
    /// Only permissions / timestamps changed (inotify `IN_ATTRIB`). Those still
    /// matter when `touch` moves a file's mtime — which changes its thumbnail
    /// cache key — so they are forwarded, but compared against the index first.
    pub metadata_only: bool,
}

pub struct Index {
    conn: Mutex<Connection>,
    upsert_sql: String,
    pub indexed: AtomicU64,
    pub done: AtomicBool,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS files(
    path            TEXT PRIMARY KEY,
    parent          TEXT NOT NULL,
    name            TEXT NOT NULL,
    is_dir          INTEGER NOT NULL,
    size            INTEGER NOT NULL,
    mtime_ns        INTEGER NOT NULL,
    kind            TEXT NOT NULL,
    width           INTEGER,
    height          INTEGER,
    duration_ms     INTEGER,
    video_codec     TEXT,
    audio_codec     TEXT,
    pix_fmt         TEXT,
    recursive_size  INTEGER,
    recursive_count INTEGER
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_files_parent ON files(parent);
CREATE INDEX IF NOT EXISTS idx_files_name ON files(name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_files_kind ON files(kind);
CREATE TABLE IF NOT EXISTS hashes(
  path      TEXT PRIMARY KEY,
  size      INTEGER NOT NULL,
  mtime_ns  INTEGER NOT NULL,
  hash      TEXT NOT NULL
) WITHOUT ROWID;
"#;

/// Columns that must survive a cheap re-stat when the file itself did not change.
const PROBE_COLS: [&str; 6] = [
    "width",
    "height",
    "duration_ms",
    "video_codec",
    "audio_codec",
    "pix_fmt",
];

impl Index {
    pub fn open(dir: &Path) -> AppResult<Arc<Self>> {
        std::fs::create_dir_all(dir)?;
        let db = dir.join("index.db");
        let conn = Connection::open(&db)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA mmap_size=268435456;
             PRAGMA cache_size=-32000;
             PRAGMA temp_store=MEMORY;
             PRAGMA foreign_keys=OFF;",
        )?;
        conn.execute_batch(SCHEMA)?;

        // Probe columns are kept when the file is unchanged, and reset when the
        // mtime moved (the cached ffprobe/EXIF data is then stale).
        let keep = |c: &str| {
            format!(
                "{c} = CASE WHEN files.mtime_ns = excluded.mtime_ns \
                 THEN COALESCE(excluded.{c}, files.{c}) ELSE excluded.{c} END"
            )
        };
        let mut sets = vec![
            "parent = excluded.parent".to_string(),
            "name = excluded.name".to_string(),
            "is_dir = excluded.is_dir".to_string(),
            "size = excluded.size".to_string(),
            "mtime_ns = excluded.mtime_ns".to_string(),
            "kind = excluded.kind".to_string(),
        ];
        for c in PROBE_COLS {
            sets.push(keep(c));
        }
        for c in ["recursive_size", "recursive_count"] {
            sets.push(format!(
                "{c} = CASE WHEN files.mtime_ns = excluded.mtime_ns \
                 THEN COALESCE(excluded.{c}, files.{c}) ELSE NULL END"
            ));
        }
        let upsert_sql = format!(
            "INSERT INTO files (path,parent,name,is_dir,size,mtime_ns,kind,width,height,\
             duration_ms,video_codec,audio_codec,pix_fmt,recursive_size,recursive_count) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15) \
             ON CONFLICT(path) DO UPDATE SET {}",
            sets.join(", ")
        );

        Ok(Arc::new(Index {
            conn: Mutex::new(conn),
            upsert_sql,
            indexed: AtomicU64::new(0),
            done: AtomicBool::new(false),
        }))
    }

    pub fn upsert_many(&self, rows: &[Row]) -> AppResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(&self.upsert_sql)?;
            for r in rows {
                stmt.execute(params![
                    r.path,
                    r.parent,
                    r.name,
                    r.is_dir as i64,
                    r.size as i64,
                    r.mtime_ns,
                    r.kind.as_str(),
                    r.width.map(|v| v as i64),
                    r.height.map(|v| v as i64),
                    r.duration_ms,
                    r.video_codec,
                    r.audio_codec,
                    r.pix_fmt,
                    r.recursive_size.map(|v| v as i64),
                    r.recursive_count.map(|v| v as i64),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Store the expensive probe results for one file.
    pub fn set_probe(
        &self,
        rel: &str,
        width: Option<u32>,
        height: Option<u32>,
        duration_ms: Option<i64>,
        video_codec: Option<&str>,
        audio_codec: Option<&str>,
        pix_fmt: Option<&str>,
    ) -> AppResult<()> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE files SET width=?2, height=?3, duration_ms=?4, video_codec=?5, \
             audio_codec=?6, pix_fmt=?7 WHERE path=?1",
        )?;
        stmt.execute(params![
            rel,
            width.map(|v| v as i64),
            height.map(|v| v as i64),
            duration_ms,
            video_codec,
            audio_codec,
            pix_fmt
        ])?;
        Ok(())
    }

    pub fn set_folder_stats(&self, rel: &str, size: u64, count: u64) -> AppResult<()> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE files SET recursive_size=?2, recursive_count=?3 WHERE path=?1",
        )?;
        stmt.execute(params![rel, size as i64, count as i64])?;
        Ok(())
    }

    pub fn get(&self, rel: &str) -> AppResult<Option<Row>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&format!("SELECT {SELECT_COLS} FROM files WHERE path=?1"))?;
        let row = stmt.query_row(params![rel], map_row).optional()?;
        Ok(row)
    }

    pub fn children(&self, parent: &str) -> AppResult<Vec<Row>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SELECT_COLS} FROM files WHERE parent=?1"
        ))?;
        let rows = stmt
            .query_map(params![parent], map_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Remove a path and, for directories, everything below it.
    pub fn delete_path(&self, rel: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        let rel = rel.trim_end_matches('/');
        // Escape LIKE metacharacters in the literal prefix; the trailing `%` is
        // the only real wildcard and must stay unescaped.
        let literal = rel
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let prefix = format!("{literal}/%");
        let mut stmt =
            conn.prepare_cached("DELETE FROM files WHERE path=?1 OR path LIKE ?2 ESCAPE '\\'")?;
        stmt.execute(params![rel, prefix])?;
        Ok(())
    }

    /// Fuzzy search over indexed names inside `scope` ("" = whole root).
    pub fn search(
        &self,
        query: &str,
        scope: &str,
        type_filter: &str,
        limit: usize,
    ) -> AppResult<Vec<(Row, i32)>> {
        let kinds: &[&str] = match type_filter {
            "image" => &["image", "heic", "raw"],
            "video" => &["video"],
            "audio" => &["audio"],
            "doc" => &["pdf", "markdown", "text", "code"],
            _ => &[],
        };
        let scope = scope.trim_matches('/');
        let conn = self.conn.lock();
        let mut sql = format!("SELECT {SELECT_COLS} FROM files WHERE path <> ''");
        let mut args: Vec<String> = Vec::new();
        if !scope.is_empty() {
            args.push(scope.to_string());
            sql.push_str(&format!(" AND path LIKE ?{} ESCAPE '\\'", args.len()));
            args.push(format!("{}/%", scope.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
            sql.push_str(&format!(" AND path <> ?{}", args.len() - 1));
        }
        if !kinds.is_empty() {
            let list = kinds
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(",");
            sql.push_str(&format!(" AND kind IN ({list})"));
        }
        // Narrow with a cheap SQL prefilter when the query is a plain substring;
        // otherwise fall back to a bounded full scan and score in Rust.
        let needle = query.trim().to_lowercase();
        let plain = !needle.is_empty()
            && needle
                .chars()
                .all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' || c == '.');
        if plain && !needle.is_empty() {
            args.push(format!("%{}%", needle.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
            sql.push_str(&format!(" AND name LIKE ?{} ESCAPE '\\'", args.len()));
        }
        sql.push_str(" LIMIT 200000");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_row)?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        drop(conn);

        let mut scored: Vec<(Row, i32)> = Vec::new();
        for r in rows {
            let mut score = match util::fuzzy_score(&r.name, &needle) {
                Some(s) => s,
                None => continue,
            };
            // Prefer shallow paths and files over directories for equal names.
            score -= (r.path.matches('/').count() as i32) * 2;
            if !r.is_dir {
                score += 2;
            }
            scored.push((r, score));
        }
        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.path.cmp(&b.0.path)));
        scored.truncate(limit);
        Ok(scored)
    }

    /// The cached content hash of a file, valid while size and mtime match.
    pub fn cached_hash(&self, rel: &str, size: u64, mtime_ns: i64) -> Option<String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare_cached("SELECT hash FROM hashes WHERE path=?1 AND size=?2 AND mtime_ns=?3")
            .ok()?;
        stmt.query_row(params![rel, size as i64, mtime_ns], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
    }

    /// Remember the content hash of a file.
    pub fn put_hash(&self, rel: &str, size: u64, mtime_ns: i64, hash: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO hashes (path,size,mtime_ns,hash) VALUES (?1,?2,?3,?4) \
             ON CONFLICT(path) DO UPDATE SET size=excluded.size, \
             mtime_ns=excluded.mtime_ns, hash=excluded.hash",
        )?;
        stmt.execute(params![rel, size as i64, mtime_ns, hash])?;
        Ok(())
    }

    pub fn file_count(&self) -> u64 {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM files WHERE is_dir=0", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0) as u64
    }

    pub fn dir_count(&self) -> u64 {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM files WHERE is_dir=1", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0) as u64
    }

    /// Remove index rows whose files no longer exist (used after a watcher gap).
    pub fn prune_missing(&self, root: &Path) -> AppResult<u64> {
        let rows = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached("SELECT path FROM files")?;
            let v = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        let mut gone = Vec::new();
        for p in rows {
            if !util::path_buf_from_rel(root, &p).exists() {
                gone.push(p);
            }
        }
        for p in &gone {
            self.delete_path(p)?;
        }
        Ok(gone.len() as u64)
    }
}

const SELECT_COLS: &str = "path,parent,name,is_dir,size,mtime_ns,kind,width,height,duration_ms,\
                           video_codec,audio_codec,pix_fmt,recursive_size,recursive_count";

fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        path: r.get(0)?,
        parent: r.get(1)?,
        name: r.get(2)?,
        is_dir: r.get::<_, i64>(3)? != 0,
        size: r.get::<_, i64>(4)?.max(0) as u64,
        mtime_ns: r.get(5)?,
        kind: MediaKind::parse(&r.get::<_, String>(6)?),
        width: r.get::<_, Option<i64>>(7)?.map(|v| v as u32),
        height: r.get::<_, Option<i64>>(8)?.map(|v| v as u32),
        duration_ms: r.get(9)?,
        video_codec: r.get(10)?,
        audio_codec: r.get(11)?,
        pix_fmt: r.get(12)?,
        recursive_size: r.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
        recursive_count: r.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u64),
    })
}

/// Start an inotify (Linux) watcher on `root`. Changes are forwarded on `tx`.
/// The watcher thread owns the `notify` handle for the lifetime of the process.
pub fn spawn_watcher(
    root: PathBuf,
    tx: tokio::sync::mpsc::UnboundedSender<FsChange>,
) -> AppResult<()> {
    use notify::event::ModifyKind;
    use notify::{EventKind, RecursiveMode, Watcher};

    let (raw_tx, raw_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = raw_tx.send(res);
    })
    .map_err(|e| AppError::internal(format!("watcher: {e}")))?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| AppError::internal(format!("watch {}: {e}", root.display())))?;

    std::thread::Builder::new()
        .name("fb-watcher".into())
        .spawn(move || {
            // Keep the watcher alive; it is dropped only when the process exits.
            let _keep = watcher;
            for res in raw_rx {
                let Ok(event) = res else { continue };
                // Reading a directory updates its atime (IN_ATTRIB) and every
                // file the server opens for a thumbnail or a stream emits
                // IN_OPEN/IN_ACCESS. Access events can never change what a
                // listing or a probe returns, so they are dropped; metadata
                // events are forwarded but compared against the index before
                // anything is invalidated.
                let metadata_only =
                    matches!(event.kind, EventKind::Modify(ModifyKind::Metadata(_)));
                if !metadata_only && !is_content_event(&event.kind) {
                    tracing::trace!(kind = ?event.kind, "fs event ignored");
                    continue;
                }
                let removed = matches!(event.kind, EventKind::Remove(_));
                for path in event.paths {
                    if !path.starts_with(&root) {
                        continue;
                    }
                    let gone = removed || !path.exists();
                    tracing::debug!(kind = ?event.kind, path = %path.display(), removed = gone, "fs event");
                    let _ = tx.send(FsChange {
                        path,
                        removed: gone,
                        metadata_only,
                    });
                }
            }
        })
        .map_err(|e| AppError::internal(format!("watcher thread: {e}")))?;
    Ok(())
}

/// Whether an inotify/FSEvents event can change what a listing or a probe
/// returns. Metadata-only (chmod, atime) and access events cannot.
fn is_content_event(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode, ModifyKind};
    use notify::EventKind;
    match kind {
        EventKind::Create(_) | EventKind::Remove(_) => true,
        EventKind::Modify(m) => !matches!(m, ModifyKind::Metadata(_)),
        EventKind::Access(a) => !matches!(
            a,
            AccessKind::Open(_) | AccessKind::Read | AccessKind::Close(AccessMode::Read)
        ),
        // Anything we cannot classify is treated as a change (fail safe).
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_idx_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn upsert_keeps_probe_columns_until_mtime_changes() {
        let dir = tmp("probe");
        let idx = Index::open(&dir).unwrap();
        let mut row = Row {
            path: "a/IMG_1.jpg".into(),
            parent: "a".into(),
            name: "IMG_1.jpg".into(),
            is_dir: false,
            size: 10,
            mtime_ns: 100,
            kind: MediaKind::Image,
            width: None,
            height: None,
            duration_ms: None,
            video_codec: None,
            audio_codec: None,
            pix_fmt: None,
            recursive_size: None,
            recursive_count: None,
        };
        idx.upsert_many(&[row.clone()]).unwrap();
        idx.set_probe("a/IMG_1.jpg", Some(4000), Some(3000), None, None, None, None)
            .unwrap();
        // Cheap re-stat with the same mtime keeps the dimensions.
        idx.upsert_many(&[row.clone()]).unwrap();
        assert_eq!(idx.get("a/IMG_1.jpg").unwrap().unwrap().width, Some(4000));
        // A new mtime invalidates them.
        row.mtime_ns = 200;
        idx.upsert_many(&[row]).unwrap();
        assert_eq!(idx.get("a/IMG_1.jpg").unwrap().unwrap().width, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_is_fuzzy_and_scoped() {
        let dir = tmp("search");
        let idx = Index::open(&dir).unwrap();
        let mk = |path: &str, kind: MediaKind| Row {
            path: path.into(),
            parent: util::parent_rel(path).unwrap_or_default(),
            name: path.rsplit('/').next().unwrap().into(),
            is_dir: false,
            size: 1,
            mtime_ns: 1,
            kind,
            width: None,
            height: None,
            duration_ms: None,
            video_codec: None,
            audio_codec: None,
            pix_fmt: None,
            recursive_size: None,
            recursive_count: None,
        };
        idx.upsert_many(&[
            mk("holiday/IMG_2.jpg", MediaKind::Image),
            mk("holiday/IMG_10.jpg", MediaKind::Image),
            mk("work/report.pdf", MediaKind::Pdf),
        ])
        .unwrap();
        let hits = idx.search("img", "", "image", 10).unwrap();
        assert_eq!(hits.len(), 2);
        let hits = idx.search("img", "work", "all", 10).unwrap();
        assert!(hits.is_empty());
        let hits = idx.search("rep", "", "doc", 10).unwrap();
        assert_eq!(hits.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_subtree() {
        let dir = tmp("del");
        let idx = Index::open(&dir).unwrap();
        let mut a = Row {
            path: "a".into(),
            parent: "".into(),
            name: "a".into(),
            is_dir: true,
            size: 0,
            mtime_ns: 1,
            kind: MediaKind::Other,
            width: None,
            height: None,
            duration_ms: None,
            video_codec: None,
            audio_codec: None,
            pix_fmt: None,
            recursive_size: None,
            recursive_count: None,
        };
        idx.upsert_many(&[a.clone()]).unwrap();
        a.path = "a/b.txt".into();
        a.parent = "a".into();
        a.name = "b.txt".into();
        a.is_dir = false;
        idx.upsert_many(&[a]).unwrap();
        assert_eq!(idx.children("a").unwrap().len(), 1);
        idx.delete_path("a").unwrap();
        assert!(idx.get("a/b.txt").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
