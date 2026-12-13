//! Renaming, moving and copying files and folders.
//!
//! All three operations are confined to the served root: the source path is
//! resolved through the security layer, the destination is a directory inside
//! the root and an existing entry is never overwritten.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::api::json_response;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// The maximum number of entries one move request may carry.
const MAX_MOVE_PATHS: usize = 1_000;

#[derive(Debug, Deserialize)]
pub struct RenameRequest {
    /// The path of the entry to rename, relative to the root.
    pub path: String,
    /// The new name of the entry.
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct MoveRequest {
    /// The paths of the entries to move, relative to the root.
    pub paths: Vec<String>,
    /// The destination directory, relative to the root.
    pub dest: String,
}

#[derive(Debug, Deserialize)]
pub struct CopyRequest {
    /// The paths of the entries to copy, relative to the root.
    pub paths: Vec<String>,
    /// The destination directory, relative to the root.
    pub dest: String,
}

#[derive(Debug, Deserialize)]
pub struct DeleteRequest {
    /// The paths of the entries to delete, relative to the root.
    pub paths: Vec<String>,
}

/// Check that a name can be used as a single path component.
fn valid_name(name: &str) -> AppResult<&str> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(AppError::bad("invalid name"));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(AppError::bad("the name must not contain a path separator"));
    }
    if name.len() > 255 {
        return Err(AppError::bad("the name is too long"));
    }
    Ok(name)
}

/// Whether something already exists at `path` (a dangling symlink counts).
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Rename one entry inside its own directory.
pub async fn rename(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RenameRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    let name = valid_name(&req.name)?.to_string();
    let (parent, old) = state.security.resolve_parent(&req.path)?;
    if state.security.is_ignored(&parent) {
        return Err(AppError::Forbidden);
    }
    let from = parent.join(&old);
    let to = parent.join(&name);
    if from == to {
        return Ok(json_response(&json!({
            "path": state.security.to_rel(&from),
            "changed": false,
        })));
    }
    if exists(&to) {
        return Err(AppError::Conflict(format!("{name} already exists")));
    }
    std::fs::rename(&from, &to)?;
    tracing::info!(from = %state.security.to_rel(&from), to = %state.security.to_rel(&to), "renamed");
    Ok(json_response(&json!({
        "path": state.security.to_rel(&to),
        "changed": true,
    })))
}

/// Move entries into another directory of the served root.
pub async fn move_entries(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MoveRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    if req.paths.is_empty() {
        return Err(AppError::bad("no entries to move"));
    }
    if req.paths.len() > MAX_MOVE_PATHS {
        return Err(AppError::bad("too many entries to move"));
    }
    let dest = state.security.resolve(&req.dest)?;
    if !dest.is_dir() {
        return Err(AppError::bad("the destination is not a directory"));
    }
    if state.security.is_ignored(&dest) {
        return Err(AppError::Forbidden);
    }
    let mut moved = Vec::with_capacity(req.paths.len());
    for rel in &req.paths {
        let (parent, name) = state.security.resolve_parent(rel)?;
        if state.security.is_ignored(&parent) {
            return Err(AppError::Forbidden);
        }
        let from = parent.join(&name);
        let to = dest.join(&name);
        if from == to {
            continue;
        }
        // A folder must not be moved into itself or into one of its own
        // subfolders.
        if from.is_dir() && to.starts_with(&from) {
            return Err(AppError::bad("a folder cannot be moved into itself"));
        }
        if exists(&to) {
            return Err(AppError::Conflict(format!(
                "{name} already exists in the destination"
            )));
        }
        move_path(&from, &to)?;
        tracing::info!(from = %state.security.to_rel(&from), to = %state.security.to_rel(&to), "moved");
        moved.push(json!({ "from": rel, "to": state.security.to_rel(&to) }));
    }
    Ok(json_response(&json!({ "moved": moved })))
}

/// Copy entries into another directory of the served root.
///
/// The sources stay where they are; a name that is already taken in the
/// destination gets a free one (`photo.jpg` -> `photo (copy).jpg`) so nothing
/// is ever overwritten.
pub async fn copy_entries(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CopyRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    if req.paths.is_empty() {
        return Err(AppError::bad("no entries to copy"));
    }
    if req.paths.len() > MAX_MOVE_PATHS {
        return Err(AppError::bad("too many entries to copy"));
    }
    let dest = state.security.resolve(&req.dest)?;
    if !dest.is_dir() {
        return Err(AppError::bad("the destination is not a directory"));
    }
    if state.security.is_ignored(&dest) {
        return Err(AppError::Forbidden);
    }
    // Resolve every source first, so a bad path fails before anything is
    // written and a copy never lands in the wrong place.
    let mut jobs: Vec<(String, PathBuf, PathBuf)> = Vec::with_capacity(req.paths.len());
    for rel in &req.paths {
        let (parent, name) = state.security.resolve_parent(rel)?;
        if state.security.is_ignored(&parent) {
            return Err(AppError::Forbidden);
        }
        let from = parent.join(&name);
        if !exists(&from) {
            return Err(AppError::NotFound(rel.clone()));
        }
        // A folder cannot be copied into itself or into one of its subfolders.
        if from.is_dir() && dest.starts_with(&from) {
            return Err(AppError::bad("a folder cannot be copied into itself"));
        }
        let to = dest.join(unique_name(&dest, &name, "copy"));
        jobs.push((rel.clone(), from, to));
    }
    // Copying a tree is blocking I/O: keep it off the async runtime.
    let copied = tokio::task::spawn_blocking(move || {
        let mut out: Vec<(String, PathBuf)> = Vec::with_capacity(jobs.len());
        for (rel, from, to) in jobs {
            if let Err(e) = copy_recursive(&from, &to) {
                // Never leave a half-copied tree behind.
                let _ = std::fs::remove_dir_all(&to);
                let _ = std::fs::remove_file(&to);
                return Err(e);
            }
            out.push((rel, to));
        }
        Ok::<Vec<(String, PathBuf)>, AppError>(out)
    })
    .await??;
    let copied: Vec<serde_json::Value> = copied
        .iter()
        .map(|(rel, to)| json!({ "from": rel, "to": state.security.to_rel(to) }))
        .collect();
    tracing::info!(count = copied.len(), "copied");
    Ok(json_response(&json!({ "copied": copied })))
}

/// Delete entries from the served root — for real: the bytes are gone.
///
/// A file is unlinked, a folder is removed with everything below it. The
/// operation is confined to the root (the root itself can never be deleted),
/// symlinks are removed as links and never followed, and the server's own
/// cache directory is protected.
pub async fn delete_entries(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DeleteRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    if req.paths.is_empty() {
        return Err(AppError::bad("no entries to delete"));
    }
    if req.paths.len() > MAX_MOVE_PATHS {
        return Err(AppError::bad("too many entries to delete"));
    }
    let mut deleted: Vec<String> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();
    for rel in &req.paths {
        match delete_one(&state, rel) {
            Ok(()) => {
                let _ = state.index.delete_path(rel);
                state.invalidate(rel).await;
                tracing::info!(path = %rel, "deleted");
                deleted.push(rel.clone());
            }
            Err(e) => failed.push(json!({ "path": rel, "error": e.to_string() })),
        }
    }
    Ok(json_response(&json!({ "deleted": deleted, "failed": failed })))
}

/// Remove one entry from the disk.
fn delete_one(state: &AppState, rel: &str) -> AppResult<()> {
    let (parent, name) = state.security.resolve_parent(rel)?;
    if state.security.is_ignored(&parent) {
        return Err(AppError::Forbidden);
    }
    let target = parent.join(&name);
    let meta = std::fs::symlink_metadata(&target)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        // A symlink is unlinked as the link itself — its target is never
        // touched.
        std::fs::remove_file(&target)?;
    } else {
        std::fs::remove_dir_all(&target)?;
    }
    Ok(())
}

/// A name that is still free inside `dir`.
///
/// `photo.jpg` becomes `photo (copy).jpg`, then `photo (copy 2).jpg` and so
/// on, so a copy never overwrites an existing entry. `label` names the
/// operation (`copy`, `decrypted`, ...).
pub(crate) fn unique_name(dir: &Path, name: &str, label: &str) -> String {
    if !exists(&dir.join(name)) {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    for n in 1..=10_000u32 {
        let candidate = if n == 1 {
            format!("{stem} ({label}){ext}")
        } else {
            format!("{stem} ({label} {n}){ext}")
        };
        if !exists(&dir.join(&candidate)) {
            return candidate;
        }
    }
    // Fall back to a timestamp so the search always terminates.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{stem} ({stamp}){ext}")
}

/// Split a file name into its stem and its extension (the dot included).
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Move a file or a directory, falling back to a copy when the rename cannot
/// cross a file system boundary.
fn move_path(from: &Path, to: &Path) -> AppResult<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV: the destination is on another file system.
            copy_recursive(from, to)?;
            std::fs::remove_dir_all(from).or_else(|_| std::fs::remove_file(from))?;
            Ok(())
        }
        Err(e) => Err(AppError::Io(e)),
    }
}

/// Copy a file or a directory tree, keeping symlinks as symlinks.
fn copy_recursive(from: &Path, to: &Path) -> AppResult<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        std::os::unix::fs::symlink(target, to)?;
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to)?;
    Ok(())
}

/// The destination of a move, used by the tests below.
#[cfg(test)]
fn dest_of(root: &std::path::Path, rel: &str) -> std::path::PathBuf {
    root.join(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fb_mut_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("sub")).unwrap();
        p
    }

    #[test]
    fn rejects_invalid_names() {
        assert!(valid_name("ok.jpg").is_ok());
        assert!(valid_name("").is_err());
        assert!(valid_name(".").is_err());
        assert!(valid_name("..").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("a\\b").is_err());
        assert!(valid_name("a\0b").is_err());
    }

    #[test]
    fn copies_a_tree() {
        let root = tmpdir("copy");
        fs::write(root.join("sub/a.txt"), b"hi").unwrap();
        let dst = dest_of(&root, "b");
        copy_recursive(&root.join("sub"), &dst).unwrap();
        assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"hi");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn splits_extensions() {
        assert_eq!(split_ext("photo.jpg"), ("photo", ".jpg"));
        assert_eq!(split_ext("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_ext("noext"), ("noext", ""));
        assert_eq!(split_ext(".hidden"), (".hidden", ""));
    }

    #[test]
    fn picks_a_free_name() {
        let root = tmpdir("free");
        let dir = root.join("d");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_name(&dir, "photo.jpg", "copy"), "photo.jpg");
        fs::write(dir.join("photo.jpg"), b"x").unwrap();
        assert_eq!(unique_name(&dir, "photo.jpg", "copy"), "photo (copy).jpg");
        fs::write(dir.join("photo (copy).jpg"), b"x").unwrap();
        assert_eq!(unique_name(&dir, "photo.jpg", "copy"), "photo (copy 2).jpg");
        // Folders are renamed the same way.
        fs::create_dir_all(dir.join("album")).unwrap();
        assert_eq!(unique_name(&dir, "album", "copy"), "album (copy)");
        let _ = fs::remove_dir_all(&root);
    }
}
