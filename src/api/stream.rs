//! Zero-copy file serving (`/api/raw`) and the live fragmented-MP4 pipeline
//! (`/api/stream`): direct play, zero-CPU remux and fast transcode.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::api::media::client_caps;
use crate::api::{query_get, target};
use crate::error::{AppError, AppResult};
use crate::lanes::Lane;
use crate::media::video;
use crate::state::AppState;
use crate::util;

// ---------------------------------------------------------------------------
// /api/raw — direct play / original download, full Range support
// ---------------------------------------------------------------------------

pub async fn raw(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    req: Request,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    let mime = util::mime_for(&t.abs);
    let download = query_get(&q, "download") == "1";
    let name = t
        .abs
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".into());

    // `ServeFile` handles HEAD, If-Range, multi-range and 206 Partial Content.
    let mut res = ServeFile::new(&t.abs)
        .oneshot(req)
        .await
        .map_err(|e| AppError::internal(format!("serve file: {e}")))?
        .map(Body::new);

    let h = res.headers_mut();
    h.insert(
        header::ACCEPT_RANGES,
        HeaderValue::from_static("bytes"),
    );
    if let Ok(v) = HeaderValue::from_str(&mime) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("\"{}\"", t.ver)) {
        h.insert(header::ETAG, v);
    }
    if download {
        if let Ok(v) = HeaderValue::from_str(&format!(
            "attachment; filename=\"{}\"; filename*=UTF-8''{}",
            name.replace('"', "_"),
            util::percent_encode(&name)
        )) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// /api/stream — remux / transcode to fragmented MP4
// ---------------------------------------------------------------------------

pub async fn stream(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    let caps = client_caps(&headers);
    let info = super::media::build_probe(&state, &t, caps).await?;
    let plan = info
        .playback
        .clone()
        .ok_or_else(|| AppError::Unsupported("not a video".into()))?;

    let t_sec: f64 = query_get(&q, "t").parse::<f64>().unwrap_or(0.0).max(0.0);
    let mode_q = query_get(&q, "mode");
    let mode = match mode_q.as_str() {
        "remux" | "transcode" | "auto" => mode_q.as_str(),
        _ => plan.mode,
    };
    let quality = match query_get(&q, "q").as_str() {
        "480p" | "720p" | "1080p" | "2160p" => query_get(&q, "q"),
        _ => plan.recommended_q.clone(),
    };

    if mode == "auto" && plan.tier == "direct" {
        // Browser-native: redirect to the zero-copy Range endpoint.
        return Ok(StatusCode::TEMPORARY_REDIRECT
            .into_response()
            .tap_mut(|r| {
                if let Ok(v) = HeaderValue::from_str(&plan.direct_url) {
                    r.headers_mut().insert(header::LOCATION, v);
                }
                r.headers_mut()
                    .insert("x-fastbrowse-tier", HeaderValue::from_static("direct"));
            }));
    }
    let effective = if mode == "auto" {
        if plan.tier == "remux" {
            "remux"
        } else {
            "transcode"
        }
    } else {
        mode
    };

    let args = video::stream_args(
        &t.abs,
        effective,
        t_sec,
        &quality,
        &state.hw,
        info.hdr,
        info.audio_codec.as_deref().unwrap_or_default(),
    );
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        // Dropping the child (client abort) kills ffmpeg immediately: no zombies.
        .kill_on_drop(true);

    let permit = state.lanes.acquire_owned(Lane::Stream).await;
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::internal(format!("ffmpeg spawn failed: {e}")))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::internal("ffmpeg produced no stdout"))?;

    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(8);
    tokio::spawn(async move {
        let _permit = permit; // held for the lifetime of the stream
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match stdout.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break; // client went away
                    }
                }
            }
        }
        // Reap the child; if we bailed early this kills it.
        let _ = child.start_kill();
        let _ = child.wait().await;
    });

    let mut res = Body::from_stream(ReceiverStream::new(rx)).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    h.insert(
        "x-fastbrowse-tier",
        HeaderValue::from_static(if effective == "remux" {
            "remux"
        } else {
            "transcode"
        }),
    );
    if let Ok(v) = HeaderValue::from_str(&state.hw.label) {
        h.insert("x-fastbrowse-hwaccel", v);
    }
    Ok(res)
}

/// Small helper so the redirect branch above stays readable.
trait TapMut: Sized {
    fn tap_mut(self, f: impl FnOnce(&mut Self)) -> Self {
        let mut s = self;
        f(&mut s);
        s
    }
}

impl<T> TapMut for T {}
