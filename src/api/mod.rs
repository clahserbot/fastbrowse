//! HTTP API surface: router, shared helpers and the read-only guard.

pub mod crypto;
pub mod download;
pub mod duplicates;
pub mod fs;
pub mod media;
pub mod mutate;
pub mod stream;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use serde_json::json;
use tower_http::compression::{CompressionLayer, CompressionLevel};

use crate::assets;
use crate::cache::CacheKey;
use crate::error::AppResult;
use crate::lanes::CancelToken;
use crate::state::AppState;
use crate::util;

/// A resolved, security-checked request target.
pub struct Target {
    pub rel: String,
    pub abs: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ns: i64,
    /// `<mtime_ns>_<size>` — the immutable browser cache token.
    pub ver: String,
}

pub async fn target(state: &AppState, rel: &str) -> AppResult<Target> {
    let abs = state.security.resolve(rel)?;
    let meta = tokio::fs::metadata(&abs).await?;
    Ok(Target {
        rel: state.security.to_rel(&abs),
        is_dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        mtime_ns: util::mtime_ns_of(&meta),
        ver: util::version_token(&meta),
        abs,
    })
}

pub fn query_get(q: &HashMap<String, String>, key: &str) -> String {
    q.get(key).cloned().unwrap_or_default()
}

pub fn query_u64(q: &HashMap<String, String>, key: &str, default: u64) -> u64 {
    q.get(key)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(default)
}

pub fn cache_key(t: &Target, variant: impl Into<String>) -> CacheKey {
    CacheKey::new(t.rel.clone(), t.mtime_ns, t.size, variant)
}

/// Cancels the token when the handler future is dropped, i.e. exactly when the
/// browser aborts the request (tab switch, fast scroll, closed connection).
pub struct AbortGuard(CancelToken);

impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub fn cancel_pair() -> (CancelToken, AbortGuard) {
    let token = CancelToken::new();
    let guard = AbortGuard(token.clone());
    (token, guard)
}

/// `Cache-Control: immutable` + `ETag` response for a generated blob.
pub fn immutable(bytes: Bytes, etag: &str, mime: &'static str) -> Response {
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    if let Ok(v) = HeaderValue::from_str(etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    res
}

/// `304 Not Modified` when the client already holds the current version.
pub fn not_modified(headers: &HeaderMap, etag: &str) -> Option<Response> {
    let inm = headers.get(header::IF_NONE_MATCH)?.to_str().ok()?;
    if inm.split(',').any(|t| t.trim() == etag || t.trim() == "*") {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = StatusCode::NOT_MODIFIED;
        if let Ok(v) = HeaderValue::from_str(etag) {
            res.headers_mut().insert(header::ETAG, v);
        }
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        return Some(res);
    }
    None
}

pub fn json_response<T: serde::Serialize>(value: &T) -> Response {
    let mut res = Json(value).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    res
}

async fn read_only_guard(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let allowed = match method {
        Method::GET | Method::HEAD | Method::OPTIONS => true,
        // The only write-shaped endpoint is a streaming *download*.
        Method::POST => {
            path == "/api/download-archive"
                || (!state.cli.read_only
                    && (path == "/api/rename"
                        || path == "/api/move"
                        || path == "/api/copy"
                        || path == "/api/delete"
                        || path == "/api/encrypt"
                        || path == "/api/decrypt"))
        }
        _ => false,
    };
    if !allowed {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({
                "error": "fastbrowse is read-only: mutations are disabled",
                "read_only": true
            })),
        )
            .into_response();
    }
    next.run(req).await
}

pub fn router(state: Arc<AppState>) -> Router {
    // Only the JSON endpoints carry large text bodies, so only they get the
    // gzip layer: a 20k-entry listing shrinks from ~3.8 MB to ~0.8 MB, which
    // also cuts the browser's parse time. Media, SSE and archive streams are
    // already compressed (WebP) or must stay unbuffered, so they stay out.
    let json = Router::new()
        .route("/api/list", get(fs::list))
        .route("/api/tree", get(fs::tree))
        .route("/api/search", get(fs::search))
        .route("/api/folder-stats", get(fs::folder_stats))
        .route("/api/duplicates", get(duplicates::find))
        .route("/api/stats", get(fs::stats))
        .route("/api/probe", get(media::probe))
        .route("/api/meta-batch", post(media::meta_batch))
        .route("/api/archive-list", get(media::archive_list))
        .layer(
            CompressionLayer::new()
                .gzip(true)
                .quality(CompressionLevel::Fastest),
        );

    Router::new()
        .merge(json)
        .route("/api/events", get(fs::events))
        .route("/api/thumb", get(media::thumb))
        .route("/api/video-sprite", get(media::video_sprite))
        .route("/api/folder-thumb", get(media::folder_thumb))
        .route("/api/preview", get(media::preview))
        .route("/api/raw", get(stream::raw))
        .route("/api/stream", get(stream::stream))
        .route("/api/download-archive", post(download::download_archive))
        .route("/api/rename", post(mutate::rename))
        .route("/api/move", post(mutate::move_entries))
        .route("/api/copy", post(mutate::copy_entries))
        .route("/api/delete", post(mutate::delete_entries))
        .route("/api/encrypt", post(crypto::encrypt_entries))
        .route("/api/decrypt", post(crypto::decrypt_entries))
        .fallback(assets::handler)
        .layer(middleware::from_fn_with_state(state.clone(), read_only_guard))
        .with_state(state)
}
