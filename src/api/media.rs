//! Thumbnail, sprite, folder-mosaic, preview, probe and archive endpoints.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::json;

use crate::api::{
    cache_key, cancel_pair, immutable, json_response, not_modified, query_get, query_u64, target,
    Target,
};
use crate::cache::CacheKey;
use crate::error::{AppError, AppResult};
use crate::lanes::{CancelToken, Lane};
use crate::media::{archive, folder, image, video};
use crate::state::AppState;
use crate::types::ProbeInfo;
use crate::util::{self, MediaKind};

pub fn client_caps(headers: &HeaderMap) -> video::ClientCaps {
    let flag = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    };
    video::ClientCaps {
        hevc: flag("x-client-hevc"),
        hdr: flag("x-client-hdr"),
        av1: flag("x-client-av1"),
    }
}

fn media_kind(abs: &std::path::Path) -> MediaKind {
    MediaKind::from_path(abs)
}

/// Generate (or fetch from cache) the thumbnail for one file.
pub async fn thumb_bytes(
    state: &Arc<AppState>,
    t: &Target,
    size: &str,
    lane: Lane,
    token: CancelToken,
) -> AppResult<Bytes> {
    let side = image::thumb_side(size);
    let quality = image::thumb_quality(size);
    let key = cache_key(t, format!("thumb:{size}"));
    let kind = media_kind(&t.abs);
    let st = state.clone();
    let abs = t.abs.clone();
    let res = state
        .cache
        .get_or_make(&key, &state.lanes, lane, token, move |tok| {
            let st = st.clone();
            let abs = abs.clone();
            async move {
                match kind {
                    MediaKind::Image | MediaKind::Heic | MediaKind::Raw => {
                        image::render(&abs, side, quality, &st.tmp_dir, &tok).await
                    }
                    MediaKind::Video => video::thumbnail(&abs, side, &st.hw, &tok).await,
                    MediaKind::Audio => video::audio_cover(&abs, side, &tok).await,
                    _ => Err(AppError::Unsupported("no thumbnail for this file type".into())),
                }
            }
        })
        .await;
    if let Err(e) = &res {
        if !matches!(e, AppError::Cancelled) {
            state.cache.note_failure(&key, &e.to_string());
        }
    }
    res
}

/// Lightbox preview (`preview=2048px`, q=85).
pub async fn preview_bytes(
    state: &Arc<AppState>,
    t: &Target,
    w: u32,
    lane: Lane,
    token: CancelToken,
) -> AppResult<Bytes> {
    let key = cache_key(t, format!("preview:{w}"));
    let kind = media_kind(&t.abs);
    let st = state.clone();
    let abs = t.abs.clone();
    let res = state
        .cache
        .get_or_make(&key, &state.lanes, lane, token, move |tok| {
            let st = st.clone();
            let abs = abs.clone();
            async move {
                match kind {
                    MediaKind::Image | MediaKind::Heic | MediaKind::Raw => {
                        image::render(&abs, w, 85, &st.tmp_dir, &tok).await
                    }
                    MediaKind::Video => video::thumbnail(&abs, w, &st.hw, &tok).await,
                    MediaKind::Audio => video::audio_cover(&abs, w, &tok).await,
                    _ => Err(AppError::Unsupported("no preview for this file type".into())),
                }
            }
        })
        .await;
    if let Err(e) = &res {
        if !matches!(e, AppError::Cancelled) {
            state.cache.note_failure(&key, &e.to_string());
        }
    }
    res
}

/// 2x2 folder collage, cached by `(folder_path, folder_mtime)`.
pub async fn folder_mosaic(
    state: &Arc<AppState>,
    t: &Target,
    lane: Lane,
    token: CancelToken,
) -> AppResult<Bytes> {
    let key = CacheKey::new(t.rel.clone(), t.mtime_ns, 0, "folder");
    let st = state.clone();
    let abs = t.abs.clone();
    let lanes = state.lanes.clone();
    // The job itself is unthrottled: it has to wait for child thumbnails, and
    // holding a permit while waiting for jobs that need the same pool would
    // deadlock as soon as the pool is saturated. Only compositing takes a slot.
    let res = state
        .cache
        .get_or_make_unthrottled(&key, &state.lanes, token, move |tok| {
            let st = st.clone();
            let abs = abs.clone();
            let lanes = lanes.clone();
            async move {
                let picks = tokio::task::spawn_blocking({
                    let abs = abs.clone();
                    move || folder::pick_representatives(&abs, 4)
                })
                .await
                .map_err(AppError::from)?;
                if picks.is_empty() {
                    return Err(AppError::NotFound("folder has no media".into()));
                }
                // Fetch the (up to) four tiles concurrently, each as a normal
                // lane job so they are cached, coalesced and cancellable.
                let jobs = picks.into_iter().map(|p| {
                    let st = st.clone();
                    let tok = tok.clone();
                    async move {
                        let rel = st.security.to_rel(&p);
                        let ct = target(&st, &rel).await.ok()?;
                        thumb_bytes(&st, &ct, "md", Lane::High, tok).await.ok()
                    }
                });
                let tiles: Vec<Bytes> = futures::future::join_all(jobs)
                    .await
                    .into_iter()
                    .flatten()
                    .collect();
                if tiles.is_empty() {
                    return Err(AppError::NotFound("folder has no thumbnails".into()));
                }
                let side = image::thumb_side("md");
                let _permit = tok.run(lanes.acquire(lane)).await?;
                tokio::task::spawn_blocking(move || folder::compose(&tiles, side, &tok))
                    .await
                    .map_err(AppError::from)?
            }
        })
        .await;
    if let Err(e) = &res {
        if !matches!(e, AppError::Cancelled) && matches!(e, AppError::NotFound(_)) {
            state.cache.note_failure(&key, &e.to_string());
        }
    }
    res
}

// ---------------------------------------------------------------------------
// handlers
// ---------------------------------------------------------------------------

pub async fn thumb(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let size = match query_get(&q, "size").as_str() {
        "sm" | "lg" => query_get(&q, "size"),
        _ => "md".to_string(),
    };
    let t = target(&state, &rel).await?;
    let etag = format!("\"{}\"", t.ver);
    if let Some(r) = not_modified(&headers, &etag) {
        return Ok(r);
    }
    let lane = if query_get(&q, "priority") == "low" {
        Lane::Low
    } else {
        Lane::High
    };
    let (token, _guard) = cancel_pair();
    let bytes = if t.is_dir {
        folder_mosaic(&state, &t, lane, token).await?
    } else {
        thumb_bytes(&state, &t, &size, lane, token).await?
    };
    Ok(immutable(bytes, &etag, "image/webp"))
}

pub async fn preview(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let w = query_u64(&q, "w", 2048).clamp(240, 4096) as u32;
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    let etag = format!("\"{}-p{w}\"", t.ver);
    if let Some(r) = not_modified(&headers, &etag) {
        return Ok(r);
    }
    let (token, _guard) = cancel_pair();
    // Active photo previews are Lane 0: thumbnails can never delay them.
    let bytes = preview_bytes(&state, &t, w, Lane::Interactive, token).await?;
    Ok(immutable(bytes, &etag, "image/webp"))
}

pub async fn video_sprite(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    let etag = format!("\"{}-sprite\"", t.ver);
    if let Some(r) = not_modified(&headers, &etag) {
        return Ok(r);
    }
    let duration = ensure_duration(&state, &t).await;
    let key = cache_key(&t, "sprite");
    let st = state.clone();
    let abs = t.abs.clone();
    let (token, _guard) = cancel_pair();
    let res = state
        .cache
        .get_or_make(&key, &state.lanes, Lane::Low, token, move |tok| {
            let st = st.clone();
            let abs = abs.clone();
            async move { video::sprite(&abs, duration, &st.hw, &tok).await }
        })
        .await;
    let bytes = match res {
        Ok(b) => b,
        Err(e) => {
            if !matches!(e, AppError::Cancelled) {
                state.cache.note_failure(&key, &e.to_string());
            }
            return Err(e);
        }
    };
    Ok(immutable(bytes, &etag, "image/webp"))
}

pub async fn folder_thumb(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if !t.is_dir {
        return Err(AppError::bad("not a directory"));
    }
    let etag = format!("\"{}-folder\"", t.ver);
    if let Some(r) = not_modified(&headers, &etag) {
        return Ok(r);
    }
    let lane = if query_get(&q, "priority") == "high" {
        Lane::High
    } else {
        Lane::Low
    };
    let (token, _guard) = cancel_pair();
    let bytes = folder_mosaic(&state, &t, lane, token).await?;
    Ok(immutable(bytes, &etag, "image/webp"))
}

/// Duration from the index, falling back to one cached ffprobe run.
async fn ensure_duration(state: &Arc<AppState>, t: &Target) -> Option<i64> {
    if let Ok(Some(row)) = state.index.get(&t.rel) {
        if let Some(d) = row.duration_ms {
            return Some(d);
        }
    }
    if !media_kind(&t.abs).is_video() && !media_kind(&t.abs).is_audio() {
        return None;
    }
    let info = tokio::time::timeout(Duration::from_secs(20), video::probe(&t.abs))
        .await
        .ok()?
        .ok()?;
    let _ = state.index.set_probe(
        &t.rel,
        info.width,
        info.height,
        info.duration_ms,
        info.video_codec.as_deref(),
        info.audio_codec.as_deref(),
        info.pix_fmt.as_deref(),
    );
    info.duration_ms
}

pub async fn probe(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    let caps = client_caps(&headers);
    if let Some(cached) = state.probes.get(&t.rel).await {
        let mut p = (*cached).clone();
        if p.kind.is_video() {
            if let Some(plan) = p.playback.as_ref() {
                let _ = plan;
            }
            let info = video::VideoInfo {
                has_video: true,
                has_audio: p.audio_codec.is_some(),
                width: p.width,
                height: p.height,
                duration_ms: p.duration_ms,
                video_codec: p.video_codec.clone(),
                audio_codec: p.audio_codec.clone(),
                pix_fmt: p.pix_fmt.clone(),
                bit_rate: p.bit_rate,
                frame_rate: p.frame_rate,
                channels: p.audio_channels,
                sample_rate: p.audio_sample_rate,
                hdr: p.hdr,
                rotation: p.rotation,
            };
            let ext = util::extension_of(&t.abs).unwrap_or_default();
            p.playback = Some(video::playback_plan(&t.rel, &t.ver, &ext, &info, caps, &state.hw));
        }
        return Ok(json_response(&p));
    }

    let info = build_probe(&state, &t, caps).await?;
    state.probes.insert(t.rel.clone(), Arc::new(info.clone())).await;
    Ok(json_response(&info))
}

pub async fn build_probe(
    state: &Arc<AppState>,
    t: &Target,
    caps: video::ClientCaps,
) -> AppResult<ProbeInfo> {
    let kind = media_kind(&t.abs);
    let abs = t.abs.clone();
    let mut info = ProbeInfo {
        path: t.rel.clone(),
        name: t
            .abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        kind,
        size: t.size,
        mtime: t.mtime_ns.div_euclid(1_000_000),
        ver: t.ver.clone(),
        width: None,
        height: None,
        duration_ms: None,
        video_codec: None,
        audio_codec: None,
        pix_fmt: None,
        bit_rate: None,
        frame_rate: None,
        audio_channels: None,
        audio_sample_rate: None,
        hdr: false,
        rotation: 0,
        live: None,
        exif: None,
        playback: None,
    };

    if kind.is_image() {
        let p = abs.clone();
        if let Ok(Some(dims)) =
            tokio::task::spawn_blocking(move || image::dimensions(&p)).await
        {
            info.width = Some(dims.0);
            info.height = Some(dims.1);
        }
        let p = abs.clone();
        info.exif = tokio::task::spawn_blocking(move || image::exif_summary(&p))
            .await
            .ok()
            .flatten();
        info.live = live_partner(state, &t.rel).await;
    } else if kind.is_video() || kind.is_audio() {
        let v = tokio::time::timeout(Duration::from_secs(30), video::probe(&abs))
            .await
            .map_err(|_| AppError::internal("ffprobe timed out"))??;
        info.width = v.width;
        info.height = v.height;
        info.duration_ms = v.duration_ms;
        info.video_codec = v.video_codec.clone();
        info.audio_codec = v.audio_codec.clone();
        info.pix_fmt = v.pix_fmt.clone();
        info.bit_rate = v.bit_rate;
        info.frame_rate = v.frame_rate;
        info.audio_channels = v.channels;
        info.audio_sample_rate = v.sample_rate;
        info.hdr = v.hdr;
        info.rotation = v.rotation;
        if kind.is_video() {
            let ext = util::extension_of(&abs).unwrap_or_default();
            info.playback = Some(video::playback_plan(&t.rel, &t.ver, &ext, &v, caps, &state.hw));
        }
    }

    let _ = state.index.set_probe(
        &t.rel,
        info.width,
        info.height,
        info.duration_ms,
        info.video_codec.as_deref(),
        info.audio_codec.as_deref(),
        info.pix_fmt.as_deref(),
    );
    Ok(info)
}

/// Apple Live Photo pairing: `<stem>.heic` / `<stem>.jpg` + `<stem>.mov`.
pub async fn live_partner(state: &Arc<AppState>, rel: &str) -> Option<String> {
    let abs = util::path_buf_from_rel(&state.root, rel);
    let stem = util::stem_of(&abs);
    let parent = abs.parent()?.to_path_buf();
    let cand = parent.join(format!("{stem}.mov"));
    let lower = parent.join(format!("{}.mov", stem.to_ascii_lowercase()));
    for c in [cand, lower] {
        if tokio::fs::metadata(&c).await.map(|m| m.is_file()).unwrap_or(false) {
            return Some(state.security.to_rel(&c));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// /api/meta-batch — cheap dimension hydration for the justified gallery
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct MetaBatchRequest {
    #[serde(default)]
    pub paths: Vec<String>,
}

pub async fn meta_batch(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MetaBatchRequest>,
) -> AppResult<Response> {
    let mut out = Vec::with_capacity(req.paths.len().min(500));
    for rel in req.paths.iter().take(500) {
        let mut item = json!({ "path": rel });
        let row = state.index.get(rel).ok().flatten();
        let (mut w, mut h, mut dur, mut vc, mut ac, mut pf, mut rs, mut rc) = match &row {
            Some(r) => (
                r.width,
                r.height,
                r.duration_ms,
                r.video_codec.clone(),
                r.audio_codec.clone(),
                r.pix_fmt.clone(),
                r.recursive_size,
                r.recursive_count,
            ),
            None => (None, None, None, None, None, None, None, None),
        };
        if w.is_none() {
            let abs = util::path_buf_from_rel(&state.root, rel);
            let kind = media_kind(&abs);
            if kind.is_image() {
                let p = abs.clone();
                if let Ok(Some((dw, dh))) =
                    tokio::task::spawn_blocking(move || image::dimensions(&p)).await
                {
                    w = Some(dw);
                    h = Some(dh);
                    let _ = state.index.set_probe(rel, w, h, None, None, None, None);
                }
            }
        }
        let _ = (&mut dur, &mut vc, &mut ac, &mut pf, &mut rs, &mut rc);
        item = json!({
            "path": rel,
            "width": w,
            "height": h,
            "duration_ms": dur,
            "video_codec": vc,
            "audio_codec": ac,
            "pix_fmt": pf,
            "recursive_size": rs,
            "recursive_count": rc,
            "live": null,
        });
        if let Some(l) = live_partner(&state, rel).await {
            item["live"] = json!(l);
        }
        out.push(item);
    }
    Ok(json_response(&json!({ "items": out })))
}

// ---------------------------------------------------------------------------
// /api/archive-list
// ---------------------------------------------------------------------------

pub async fn archive_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let rel = query_get(&q, "path");
    let t = target(&state, &rel).await?;
    if t.is_dir {
        return Err(AppError::bad("not a file"));
    }
    if !archive::is_supported(&t.abs) {
        return Err(AppError::Unsupported("not an archive".into()));
    }
    let listing = archive::list(&t.abs).await?;
    Ok(json_response(&listing))
}

/// Used by the prewarmer to keep a stable ordering of directory entries.
#[allow(dead_code)]
pub fn sorted_children(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by(|a, b| {
        util::natural_cmp(
            &a.file_name().unwrap_or_default().to_string_lossy(),
            &b.file_name().unwrap_or_default().to_string_lossy(),
        )
    });
    paths
}
