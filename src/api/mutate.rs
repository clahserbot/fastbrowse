//! Renaming and moving files and folders.
//!
//! Both operations are confined to the served root: the source path is
//! resolved through the security layer, the destination is a directory inside
//! the root and an existing entry is never overwritten.

use std::path::Path;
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
}
