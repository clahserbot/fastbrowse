//! `POST /api/download-archive` — streaming `.tar` / stored `.zip` of a selection.
//!
//! Nothing is ever written to disk: entries are produced chunk by chunk into a
//! bounded channel that feeds the HTTP response body.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures::StreamExt;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::api::target;
use crate::error::{AppError, AppResult};
use crate::media::archive;
use crate::state::AppState;
use crate::util;

const MAX_ARCHIVE_ITEMS: usize = 200_000;

#[derive(Debug, Deserialize)]
pub struct DownloadRequest {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub format: Option<String>,
}

pub async fn download_archive(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    Json(req): Json<DownloadRequest>,
) -> AppResult<Response> {
    if req.paths.is_empty() {
        return Err(AppError::bad("no paths selected"));
    }
    if req.paths.len() > MAX_ARCHIVE_ITEMS {
        return Err(AppError::bad("too many paths"));
    }
    let format = match req
        .format
        .as_deref()
        .or_else(|| q.get("format").map(|s| s.as_str()))
        .unwrap_or("zip")
    {
        "tar" => "tar",
        _ => "zip",
    };

    // Resolve + security-check every selected path up front (never trust the body).
    let mut selected: Vec<(std::path::PathBuf, String)> = Vec::with_capacity(req.paths.len());
    for rel in &req.paths {
        let t = target(&state, rel).await?;
        selected.push((
            t.abs.clone(),
            t.abs
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "item".into()),
        ));
    }

    // Directory expansion walks the tree: do it on the blocking pool, re-checking
    // every child against the security root (symlinks escaping the root are skipped).
    let security = state.security.clone();
    let items = tokio::task::spawn_blocking(move || {
        archive::expand(&security, &selected, MAX_ARCHIVE_ITEMS)
    })
    .await
    .map_err(AppError::from)?;
    if items.is_empty() {
        return Err(AppError::NotFound("nothing to download".into()));
    }

    let stem = if items.len() == 1 {
        util::stem_of(&items[0].abs).to_string()
    } else {
        let base = req.paths.first().cloned().unwrap_or_default();
        let base = base.rsplit('/').next().unwrap_or("fastbrowse").to_string();
        if base.is_empty() {
            "fastbrowse".to_string()
        } else {
            base
        }
    };
    let filename = format!("{stem}.{format}");

    let (tx, rx) = mpsc::channel::<Bytes>(16);
    match format {
        "tar" => archive::spawn_tar(items, tx),
        _ => archive::spawn_zip(items, tx),
    }
    let stream = ReceiverStream::new(rx).map(Ok::<Bytes, Infallible>);

    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    let mime = if format == "tar" {
        "application/x-tar"
    } else {
        "application/zip"
    };
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"{filename}\"; filename*=UTF-8''{}",
            util::percent_encode(&filename)
        ))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
