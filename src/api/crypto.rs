//! Password-based encryption and decryption of files and folders.
//!
//! Both endpoints work on the entries the client selected: every path is
//! resolved through the security layer (so nothing outside the served root is
//! reachable), the work runs on the blocking pool and the encrypted file stays
//! on the device next to its source.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::api::json_response;
use crate::crypto;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// The maximum number of entries one request may carry.
const MAX_PATHS: usize = 200;

#[derive(Debug, Deserialize)]
pub struct CryptoRequest {
    /// The paths of the entries, relative to the root.
    pub paths: Vec<String>,
    /// The password the entries are encrypted with (or decrypted with).
    pub password: String,
}

/// One finished entry of a crypto request.
struct Done {
    path: String,
    output: String,
    bytes: u64,
    is_dir: bool,
}

/// Encrypt the selected entries with a password.
///
/// A file becomes `<name>.age`, a folder becomes `<name>.tar.age`. The
/// original stays untouched — delete it yourself once you are happy with the
/// encrypted copy.
pub async fn encrypt_entries(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CryptoRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    if req.paths.is_empty() {
        return Err(AppError::bad("no entries to encrypt"));
    }
    if req.paths.len() > MAX_PATHS {
        return Err(AppError::bad("too many entries"));
    }
    if req.password.chars().count() < crypto::MIN_PASSWORD {
        return Err(AppError::bad(format!(
            "the password needs at least {} characters",
            crypto::MIN_PASSWORD
        )));
    }

    let mut done: Vec<Done> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();

    for rel in &req.paths {
        let source = match resolve_source(&state, rel) {
            Ok(s) => s,
            Err(e) => {
                failed.push(json!({ "path": rel, "error": e.to_string() }));
                continue;
            }
        };
        let name = source.name.clone();
        if name.is_empty() {
            failed.push(json!({ "path": rel, "error": "invalid name" }));
            continue;
        }
        let out_name = if source.is_dir {
            format!("{name}.tar.{EXT}")
        } else {
            format!("{name}.{EXT}")
        };
        let target = source.parent.join(&out_name);
        if target.exists() {
            failed.push(json!({
                "path": rel,
                "error": format!("{out_name} already exists"),
            }));
            continue;
        }
        let password = req.password.clone();
        let src = source.path.clone();
        let dst = target.clone();
        let result = tokio::task::spawn_blocking(move || crypto::encrypt(&src, &dst, &password))
            .await
            .map_err(AppError::from)?;
        match result {
            Ok(bytes) => {
                tracing::info!(
                    path = %rel,
                    output = %state.security.to_rel(&target),
                    bytes,
                    "encrypted"
                );
                done.push(Done {
                    path: rel.clone(),
                    output: state.security.to_rel(&target),
                    bytes,
                    is_dir: false,
                });
            }
            Err(e) => {
                let _ = std::fs::remove_file(&target);
                failed.push(json!({ "path": rel, "error": e.to_string() }));
            }
        }
    }

    refresh(&state, &done).await;
    Ok(json_response(&json!({
        "encrypted": done.iter().map(|d| json!({
            "path": d.path,
            "output": d.output,
            "bytes": d.bytes,
            "is_dir": d.is_dir,
        })).collect::<Vec<_>>(),
        "failed": failed,
    })))
}

/// Decrypt the selected `.age` files with a password.
///
/// The plaintext is written next to the encrypted file; an existing name is
/// never overwritten.
pub async fn decrypt_entries(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CryptoRequest>,
) -> AppResult<Response> {
    if state.cli.read_only {
        return Err(AppError::bad("fastbrowse is read-only: mutations are disabled"));
    }
    if req.paths.is_empty() {
        return Err(AppError::bad("no entries to decrypt"));
    }
    if req.paths.len() > MAX_PATHS {
        return Err(AppError::bad("too many entries"));
    }

    let mut done: Vec<Done> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();

    for rel in &req.paths {
        let source = match resolve_source(&state, rel) {
            Ok(s) => s,
            Err(e) => {
                failed.push(json!({ "path": rel, "error": e.to_string() }));
                continue;
            }
        };
        if !source.is_dir {
            let name = source.name.clone();
            if !name.ends_with(&format!(".{EXT}")) {
                failed.push(json!({
                    "path": rel,
                    "error": format!("only .{EXT} files can be decrypted"),
                }));
                continue;
            }
        }
        let dir = source.parent.clone();
        let password = req.password.clone();
        let src = source.path.clone();
        let result =
            tokio::task::spawn_blocking(move || crypto::decrypt(&src, &dir, &password))
                .await
                .map_err(AppError::from)?;
        match result {
            Ok(out) => {
                tracing::info!(
                    path = %rel,
                    output = %state.security.to_rel(&out.path),
                    bytes = out.bytes,
                    "decrypted"
                );
                done.push(Done {
                    path: rel.clone(),
                    output: state.security.to_rel(&out.path),
                    bytes: out.bytes,
                    is_dir: out.is_dir,
                });
            }
            Err(e) => {
                failed.push(json!({ "path": rel, "error": e.to_string() }));
            }
        }
    }

    refresh(&state, &done).await;
    Ok(json_response(&json!({
        "decrypted": done.iter().map(|d| json!({
            "path": d.path,
            "output": d.output,
            "bytes": d.bytes,
            "is_dir": d.is_dir,
        })).collect::<Vec<_>>(),
        "failed": failed,
    })))
}

/// The extension of an encrypted file.
const EXT: &str = crypto::EXT;

/// One entry the client asked for.
struct Source {
    path: PathBuf,
    parent: PathBuf,
    name: String,
    is_dir: bool,
}

/// Resolve a client path to an entry inside the served root.
fn resolve_source(state: &AppState, rel: &str) -> AppResult<Source> {
    let (parent, name) = state.security.resolve_parent(rel)?;
    if state.security.is_ignored(&parent) {
        return Err(AppError::Forbidden);
    }
    let path = parent.join(&name);
    let meta = std::fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() {
        return Err(AppError::bad(
            "a symlink cannot be encrypted: pick the file it points to",
        ));
    }
    Ok(Source {
        path,
        parent,
        name,
        is_dir: meta.is_dir(),
    })
}

/// Let the index and the open listings know about the new entries.
async fn refresh(state: &Arc<AppState>, done: &[Done]) {
    for d in done {
        if let Some(parent) = crate::util::parent_rel(&d.output) {
            state.invalidate(&parent).await;
        }
        state.invalidate(&d.output).await;
    }
}
