//! Duplicate finder: groups byte-identical files inside the served root.
//!
//! The scan runs in two steps: every candidate file is first grouped by its
//! size (a cheap `stat`), then only the files that share their size with
//! another file are hashed with BLAKE3. The hashes live in the SQLite index
//! and stay valid as long as the size and the mtime of a file do not change,
//! so a second scan of the same library costs almost nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::json_response;
use crate::error::{AppError, AppResult};
use crate::index::Index;
use crate::state::AppState;
use crate::util::{self, MediaKind};

/// How many files one scan may look at.
const MAX_SCAN_FILES: usize = 500_000;
/// How many groups one response may carry.
const MAX_GROUPS: usize = 500;

#[derive(Debug, Deserialize)]
pub struct DuplicateQuery {
    /// The folder to scan ("" = the whole root).
    pub path: Option<String>,
    /// `image` (the default) or `all`.
    pub kind: Option<String>,
    /// How many groups to return at most.
    pub limit: Option<usize>,
}

/// One file of a duplicate group.
#[derive(Debug)]
struct Cand {
    abs: PathBuf,
    rel: String,
    size: u64,
    mtime_ns: i64,
    kind: MediaKind,
}

/// Find the groups of identical files below a folder.
pub async fn find(
    State(state): State<Arc<AppState>>,
    Query(q): Query<DuplicateQuery>,
) -> AppResult<Response> {
    let scope_rel = q.path.unwrap_or_default().trim_end_matches('/').to_string();
    let scope = state.security.resolve(&scope_rel)?;
    if !scope.is_dir() {
        return Err(AppError::bad("the scope is not a directory"));
    }
    let kind = q.kind.unwrap_or_else(|| "image".to_string());
    let limit = q.limit.unwrap_or(MAX_GROUPS).clamp(1, MAX_GROUPS);
    let index = state.index.clone();
    let ignored = state.security.ignored_dir().map(|p| p.to_path_buf());
    let started = std::time::Instant::now();
    let scan_scope = scope_rel.clone();
    let scan_kind = kind.clone();

    let (scanned, groups) = tokio::task::spawn_blocking(move || {
        let (scanned, cands) = scan(&scope, &scan_scope, &scan_kind, ignored.as_deref())?;
        let groups = group(&index, cands, limit)?;
        Ok::<_, AppError>((scanned, groups))
    })
    .await??;

    tracing::info!(scanned, groups = groups.len(), "duplicate scan");
    Ok(json_response(&json!({
        "scope": scope_rel,
        "kind": kind,
        "scanned": scanned,
        "groups": groups,
        "took_ms": started.elapsed().as_millis() as u64,
    })))
}

/// Walk the scope and collect the files that may take part in a duplicate
/// group: everything but empty files, symlinks and (by default) everything
/// that is not an image.
fn scan(
    root: &Path,
    scope_rel: &str,
    kind: &str,
    ignored: Option<&Path>,
) -> AppResult<(usize, Vec<Cand>)> {
    let mut out: Vec<Cand> = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut scanned = 0usize;
    while let Some((dir, prefix)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if let Some(ig) = ignored {
                if path.starts_with(ig) {
                    continue;
                }
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if scope_rel.is_empty() {
                format!("{prefix}{name}")
            } else if prefix.is_empty() {
                format!("{scope_rel}/{name}")
            } else {
                format!("{scope_rel}/{prefix}{name}")
            };
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            // Symlinks are never followed: they could leave the root or point
            // back into it and would loop forever.
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push((path, format!("{prefix}{name}/")));
                continue;
            }
            scanned += 1;
            if scanned > MAX_SCAN_FILES {
                return Ok((scanned, out));
            }
            let size = meta.len();
            if size == 0 {
                continue;
            }
            let file_kind = MediaKind::from_path(&path);
            let wanted = kind == "all" || file_kind.is_image();
            if !wanted {
                continue;
            }
            out.push(Cand {
                abs: path,
                rel,
                size,
                mtime_ns: util::mtime_ns_of(&meta),
                kind: file_kind,
            });
        }
    }
    Ok((scanned, out))
}

/// Group the candidates by size and then by content hash.
fn group(index: &Index, cands: Vec<Cand>, limit: usize) -> AppResult<Vec<Value>> {
    let mut by_size: HashMap<u64, Vec<Cand>> = HashMap::new();
    for c in cands {
        by_size.entry(c.size).or_default().push(c);
    }
    // Only files that share their size with another file can be duplicates.
    let mut candidates: Vec<Cand> = Vec::new();
    for (_size, mut v) in by_size {
        if v.len() > 1 {
            candidates.append(&mut v);
        }
    }

    let mut by_hash: HashMap<String, Vec<Cand>> = HashMap::new();
    for c in candidates {
        let hash = match index.cached_hash(&c.rel, c.size, c.mtime_ns) {
            Some(h) => h,
            None => {
                let h = hash_file(&c.abs)?;
                let _ = index.put_hash(&c.rel, c.size, c.mtime_ns, &h);
                h
            }
        };
        by_hash.entry(hash).or_default().push(c);
    }

    let mut groups: Vec<Value> = Vec::new();
    for (hash, mut files) in by_hash {
        if files.len() < 2 {
            continue;
        }
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        let size = files[0].size;
        let count = files.len() as u64;
        let list: Vec<Value> = files
            .iter()
            .map(|c| {
                json!({
                    "path": c.rel,
                    "name": c.rel.rsplit('/').next().unwrap_or(&c.rel),
                    "size": c.size,
                    "kind": c.kind.as_str(),
                    "mtime": c.mtime_ns / 1_000_000,
                    "mtime_ns": c.mtime_ns,
                    "ver": format!("{}_{}", c.mtime_ns, c.size),
                })
            })
            .collect();
        groups.push(json!({
            "hash": hash,
            "size": size,
            "count": count,
            "wasted": size * (count - 1),
            "files": list,
        }));
    }
    // The groups that waste the most space come first.
    groups.sort_by(|a, b| {
        b["wasted"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["wasted"].as_u64().unwrap_or(0))
            .then_with(|| a["hash"].as_str().unwrap_or("").cmp(b["hash"].as_str().unwrap_or("")))
    });
    groups.truncate(limit);
    Ok(groups)
}

/// The BLAKE3 hash of the whole file.
fn hash_file(path: &Path) -> AppResult<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_dup_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// The index lives outside the scanned tree, so its own files are never
    /// part of a scan.
    fn tmpindex(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_dupidx_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn finds_identical_files_only() {
        let root = tmpdir("find");
        std::fs::write(root.join("a.jpg"), b"same-bytes").unwrap();
        std::fs::write(root.join("b.jpg"), b"same-bytes").unwrap();
        std::fs::write(root.join("c.jpg"), b"other-bytes").unwrap();
        let index = Index::open(&tmpindex("find")).unwrap();
        let (scanned, cands) = scan(&root, "", "image", None).unwrap();
        assert_eq!(scanned, 3);
        let groups = group(&index, cands, 100).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["count"], 2);
        assert_eq!(groups[0]["size"], 10);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(tmpindex("find"));
    }

    #[test]
    fn ignores_non_images_unless_asked() {
        let root = tmpdir("kind");
        std::fs::write(root.join("a.txt"), b"same").unwrap();
        std::fs::write(root.join("b.txt"), b"same").unwrap();
        let (_scanned, cands) = scan(&root, "", "image", None).unwrap();
        assert!(cands.is_empty());
        let (_scanned, cands) = scan(&root, "", "all", None).unwrap();
        assert_eq!(cands.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hashes_are_cached() {
        let root = tmpdir("cache");
        std::fs::write(root.join("a.jpg"), b"same-bytes").unwrap();
        let index = Index::open(&tmpindex("cache")).unwrap();
        let h = hash_file(&root.join("a.jpg")).unwrap();
        index.put_hash("a.jpg", 10, 42, &h).unwrap();
        assert_eq!(index.cached_hash("a.jpg", 10, 42), Some(h.clone()));
        // A changed file is hashed again.
        assert_eq!(index.cached_hash("a.jpg", 11, 42), None);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(tmpindex("cache"));
    }
}
