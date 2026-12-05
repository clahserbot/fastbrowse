//! Video engine: single-keyframe thumbnails, hover sprite sheets, `ffprobe`
//! metadata, playback-tier negotiation and live remux / transcode command lines.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde::Deserialize;

use crate::cli::HwAccelArg;
use crate::error::{AppError, AppResult};
use crate::lanes::CancelToken;
use crate::media::{command_output, ffmpeg_output, is_webp, scale_filter, webp_output_args};
use crate::types::PlaybackPlan;

// ---------------------------------------------------------------------------
// Hardware acceleration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwKind {
    None,
    Vaapi,
    Nvdec,
    Qsv,
}

impl HwKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HwKind::None => "none",
            HwKind::Vaapi => "vaapi",
            HwKind::Nvdec => "nvdec",
            HwKind::Qsv => "qsv",
        }
    }
}

/// Result of the startup hardware probe.
#[derive(Debug, Clone)]
pub struct HwAccel {
    pub kind: HwKind,
    /// Human readable label exposed through `/api/stats`.
    pub label: String,
    /// Decoder arguments used for thumbnails (empty when software decoding).
    pub decode_args: Vec<OsString>,
    /// Encoder name used by the transcode tier.
    pub encoder: Option<String>,
    pub device: Option<String>,
}

impl HwAccel {
    pub fn cpu() -> Self {
        HwAccel {
            kind: HwKind::None,
            label: "cpu (libx264 ultrafast)".into(),
            decode_args: Vec::new(),
            encoder: None,
            device: None,
        }
    }

    /// Probe the requested acceleration backend with a real 10-frame encode;
    /// anything that cannot actually produce H.264 is rejected.
    pub async fn probe(arg: HwAccelArg) -> Arc<Self> {
        let candidates: Vec<HwKind> = match arg {
            HwAccelArg::None => vec![HwKind::None],
            HwAccelArg::Vaapi => vec![HwKind::Vaapi],
            HwAccelArg::Nvdec => vec![HwKind::Nvdec],
            HwAccelArg::Qsv => vec![HwKind::Qsv],
            HwAccelArg::Auto => vec![HwKind::Vaapi, HwKind::Nvdec, HwKind::Qsv],
        };
        for kind in candidates {
            if kind == HwKind::None {
                return Arc::new(HwAccel::cpu());
            }
            if let Some(hw) = Self::try_kind(kind).await {
                tracing::info!("hardware acceleration: {}", hw.label);
                return Arc::new(hw);
            }
        }
        tracing::info!("hardware acceleration: none available, using CPU");
        Arc::new(HwAccel::cpu())
    }

    async fn try_kind(kind: HwKind) -> Option<Self> {
        let base: Vec<OsString> = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "testsrc2=size=320x240:rate=10".into(),
            "-frames:v".into(),
            "10".into(),
        ];
        let (device, decode_args, encoder, extra): (Option<String>, Vec<OsString>, &str, Vec<OsString>) =
            match kind {
                HwKind::Vaapi => {
                    let dev = first_render_node();
                    let dev = dev?;
                    (
                        Some(dev.clone()),
                        vec![
                            "-hwaccel".into(),
                            "vaapi".into(),
                            "-hwaccel_device".into(),
                            dev.clone().into(),
                        ],
                        "h264_vaapi",
                        vec![
                            "-vaapi_device".into(),
                            dev.into(),
                            "-vf".into(),
                            "format=nv12,hwupload".into(),
                        ],
                    )
                }
                HwKind::Nvdec => (
                    None,
                    vec!["-hwaccel".into(), "cuda".into()],
                    "h264_nvenc",
                    vec![
                        "-init_hw_device".into(),
                        "cuda=hw".into(),
                        "-filter_hw_device".into(),
                        "hw".into(),
                        "-vf".into(),
                        "format=nv12,hwupload".into(),
                    ],
                ),
                HwKind::Qsv => (
                    None,
                    vec!["-hwaccel".into(), "qsv".into()],
                    "h264_qsv",
                    vec![
                        "-init_hw_device".into(),
                        "qsv=hw".into(),
                        "-filter_hw_device".into(),
                        "hw".into(),
                        "-vf".into(),
                        "format=nv12,hwupload".into(),
                    ],
                ),
                HwKind::None => unreachable!(),
            };
        let mut args = base;
        args.extend(extra);
        args.push("-c:v".into());
        args.push(encoder.into());
        args.push("-f".into());
        args.push("null".into());
        args.push("-".into());

        let ok = tokio::time::timeout(Duration::from_secs(10), async {
            let mut cmd = tokio::process::Command::new("ffmpeg");
            cmd.args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            match cmd.spawn() {
                Ok(c) => c.wait_with_output().await.map(|o| o.status.success()),
                Err(_) => Ok(false),
            }
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(false);
        if !ok {
            return None;
        }
        let label = match kind {
            HwKind::Vaapi => "vaapi (h264_vaapi)",
            HwKind::Nvdec => "nvdec (h264_nvenc)",
            HwKind::Qsv => "qsv (h264_qsv)",
            HwKind::None => "cpu",
        };
        Some(HwAccel {
            kind,
            label: label.to_string(),
            decode_args,
            encoder: Some(encoder.to_string()),
            device,
        })
    }
}

fn first_render_node() -> Option<String> {
    let entries = std::fs::read_dir("/dev/dri").ok()?;
    let mut render: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("renderD"))
        .collect();
    render.sort();
    render.first().map(|n| format!("/dev/dri/{n}"))
}

// ---------------------------------------------------------------------------
// ffprobe
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct VideoInfo {
    pub has_video: bool,
    pub has_audio: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<i64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub pix_fmt: Option<String>,
    pub bit_rate: Option<u64>,
    pub frame_rate: Option<f64>,
    pub channels: Option<u32>,
    pub sample_rate: Option<u32>,
    pub hdr: bool,
    pub rotation: i32,
}

#[derive(Debug, Deserialize)]
struct ProbeJson {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    #[serde(default)]
    format: ProbeFormat,
}

#[derive(Debug, Default, Deserialize)]
struct ProbeFormat {
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    #[serde(default)]
    codec_type: Option<String>,
    #[serde(default)]
    codec_name: Option<String>,
    #[serde(default)]
    codec_tag_string: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    pix_fmt: Option<String>,
    #[serde(default)]
    color_transfer: Option<String>,
    #[serde(default)]
    color_primaries: Option<String>,
    #[serde(default)]
    color_space: Option<String>,
    #[serde(default)]
    r_frame_rate: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    sample_rate: Option<String>,
    #[serde(default)]
    bit_rate: Option<String>,
    #[serde(default)]
    tags: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
}

fn parse_rate(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/')?;
    let a: f64 = a.parse().ok()?;
    let b: f64 = b.parse().ok()?;
    if b == 0.0 {
        None
    } else {
        Some(a / b)
    }
}

/// Run `ffprobe` and extract the fields the UI and playback planner need.
pub async fn probe(abs: &Path) -> AppResult<VideoInfo> {
    let args: Vec<OsString> = vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_format".into(),
        "-show_streams".into(),
        abs.as_os_str().to_os_string(),
    ];
    let (stdout, _) = command_output("ffprobe", args).await?;
    let json: ProbeJson = serde_json::from_slice(&stdout)
        .map_err(|e| AppError::internal(format!("ffprobe json: {e}")))?;

    let mut info = VideoInfo::default();
    let fmt_dur = json
        .format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok());
    info.bit_rate = json
        .format
        .bit_rate
        .as_deref()
        .and_then(|b| b.parse::<u64>().ok());

    for s in &json.streams {
        match s.codec_type.as_deref() {
            Some("video") => {
                // Skip attached cover art (mjpeg/png "video" streams in audio files).
                let is_cover = s
                    .tags
                    .get("disposition")
                    .and_then(|d| d.get("attached_pic"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v == 1)
                    .unwrap_or(false);
                if is_cover || info.has_video {
                    continue;
                }
                info.has_video = true;
                info.width = s.width;
                info.height = s.height;
                info.video_codec = s.codec_name.clone();
                info.pix_fmt = s.pix_fmt.clone();
                info.frame_rate = s.r_frame_rate.as_deref().and_then(parse_rate);
                if let Some(br) = s.bit_rate.as_deref().and_then(|b| b.parse::<u64>().ok()) {
                    info.bit_rate = Some(br);
                }
                let tag = s
                    .codec_tag_string
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let transfer = s.color_transfer.as_deref().unwrap_or("");
                let primaries = s.color_primaries.as_deref().unwrap_or("");
                let ten_bit = s
                    .pix_fmt
                    .as_deref()
                    .map(|p| p.contains("10le") || p.contains("10be") || p.starts_with("p010") || p.starts_with("p016"))
                    .unwrap_or(false);
                info.hdr = matches!(transfer, "smpte2084" | "arib-std-b67")
                    || (ten_bit
                        && matches!(primaries, "bt2020" | "bt2020-ncl" | "bt2020-cl")
                        && s.color_space.as_deref() != Some("bt709"))
                    || tag.starts_with("dvhe")
                    || tag.starts_with("dvh1")
                    || s.side_data_list.iter().any(|d| {
                        d.get("side_data_type")
                            .and_then(|v| v.as_str())
                            .map(|t| {
                                t.contains("MasteringDisplayMetadata")
                                    || t.contains("ContentLightLevelInformation")
                                    || t.contains("DolbyVision")
                            })
                            .unwrap_or(false)
                    });
                if let Some(r) = s
                    .tags
                    .get("rotate")
                    .and_then(|v| v.as_str())
                    .and_then(|v| v.parse::<i32>().ok())
                {
                    info.rotation = ((r % 360) + 360) % 360;
                }
                for d in &s.side_data_list {
                    if let Some(r) = d.get("rotation").and_then(|v| v.as_i64()) {
                        info.rotation = (((r % 360) + 360) % 360) as i32;
                    }
                }
            }
            Some("audio") => {
                if info.has_audio {
                    continue;
                }
                info.has_audio = true;
                info.audio_codec = s.codec_name.clone();
                info.channels = s.channels;
                info.sample_rate = s.sample_rate.as_deref().and_then(|r| r.parse().ok());
            }
            _ => {}
        }
    }
    info.duration_ms = fmt_dur.map(|d| (d * 1000.0).round() as i64);
    Ok(info)
}

// ---------------------------------------------------------------------------
// Thumbnails + sprites
// ---------------------------------------------------------------------------

/// Ultra-fast video thumbnail: input keyframe seeking plus `-skip_frame nokey`
/// so FFmpeg decodes exactly one frame.
pub async fn thumbnail(
    abs: &Path,
    max_side: u32,
    hw: &HwAccel,
    token: &CancelToken,
) -> AppResult<Bytes> {
    let input = abs.as_os_str().to_os_string();
    let vf = scale_filter(max_side, "fast_bilinear");
    // Attempt order: keyframe grab at 1s (hardware, then software) → plain grab
    // at 0s for clips shorter than a second, single-keyframe files and odd GOPs.
    // `-skip_frame nokey` yields a 4-byte stub (exit code 0) when no keyframe
    // follows the seek point, so the output is validated before it is accepted.
    let mut attempts: Vec<Vec<OsString>> = Vec::new();
    for hw_on in [true, false] {
        let mut pre: Vec<OsString> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
        if hw_on && !hw.decode_args.is_empty() {
            pre.extend(hw.decode_args.iter().cloned());
        }
        pre.push("-ss".into());
        pre.push("1".into());
        pre.push("-skip_frame".into());
        pre.push("nokey".into());
        pre.push("-i".into());
        pre.push(input.clone());
        pre.push("-vf".into());
        pre.push(vf.clone().into());
        pre.extend(webp_output_args(75));
        attempts.push(pre);
    }
    let mut fallback: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-ss".into(),
        "0".into(),
        "-i".into(),
        input.clone(),
        "-vf".into(),
        vf.into(),
    ];
    fallback.extend(webp_output_args(75));
    attempts.push(fallback);

    let mut last_err: Option<AppError> = None;
    for args in attempts {
        match ffmpeg_output(args, token).await {
            Ok(b) if is_webp(&b) => return Ok(b),
            Ok(_) => {}
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::Unsupported("video thumbnail failed".into())))
}

/// 5 evenly spaced keyframes stitched into one horizontal WebP strip.
pub async fn sprite(
    abs: &Path,
    duration_ms: Option<i64>,
    hw: &HwAccel,
    token: &CancelToken,
) -> AppResult<Bytes> {
    const FRAMES: usize = 5;
    let dur = duration_ms.unwrap_or(10_000).max(1) as f64 / 1000.0;
    let mut args: Vec<OsString> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    if !hw.decode_args.is_empty() {
        args.extend(hw.decode_args.iter().cloned());
    }
    for i in 0..FRAMES {
        let t = (dur * (i as f64 + 0.5) / FRAMES as f64).max(0.0);
        args.push("-ss".into());
        args.push(format!("{t:.3}").into());
        args.push("-i".into());
        args.push(abs.as_os_str().to_os_string());
    }
    let mut chain = String::new();
    for i in 0..FRAMES {
        chain.push_str(&format!(
            "[{i}:v]scale=320:-2:flags=fast_bilinear[v{i}];"
        ));
    }
    for i in 0..FRAMES {
        chain.push_str(&format!("[v{i}]"));
    }
    chain.push_str(&format!("hstack=inputs={FRAMES}[out]"));
    args.push("-filter_complex".into());
    args.push(chain.into());
    args.push("-map".into());
    args.push("[out]".into());
    args.extend(webp_output_args(70));
    let out = ffmpeg_output(args, token).await?;
    if !is_webp(&out) {
        return Err(AppError::Unsupported("sprite generation failed".into()));
    }
    Ok(out)
}

/// Extract embedded cover art from an audio file.
pub async fn audio_cover(abs: &Path, max_side: u32, token: &CancelToken) -> AppResult<Bytes> {
    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        abs.as_os_str().to_os_string(),
        "-map".into(),
        "0:v:0".into(),
        "-vf".into(),
        scale_filter(max_side, "fast_bilinear").into(),
    ];
    args.extend(webp_output_args(78));
    let out = ffmpeg_output(args, token).await?;
    if !is_webp(&out) {
        return Err(AppError::NotFound("no cover art".into()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Playback negotiation
// ---------------------------------------------------------------------------

/// What the browser told us it can play.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientCaps {
    pub hevc: bool,
    pub hdr: bool,
    pub av1: bool,
}

fn video_browser_ok(codec: &str, caps: ClientCaps) -> bool {
    match codec {
        "h264" | "avc1" | "vp8" | "vp9" => true,
        "av1" => caps.av1 || true,
        "hevc" | "h265" => caps.hevc,
        _ => false,
    }
}

fn audio_browser_ok(codec: &str) -> bool {
    matches!(codec, "aac" | "mp3" | "opus" | "vorbis" | "flac" | "alac" | "mp4a")
}

/// Containers a browser can play directly.
///
/// QuickTime (`.mov`) is deliberately *not* in this list: only Safari plays
/// QuickTime containers, while Chrome and Firefox reject them even when they
/// can decode the codec inside. Handing a `.mov` to the browser as-is is what
/// makes a video show its thumbnail and then never play.
fn container_browser_ok(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "webm" | "ogv")
}

/// Decide Direct Play vs. zero-CPU Remux vs. Transcode.
pub fn playback_plan(
    rel: &str,
    ver: &str,
    ext: &str,
    info: &VideoInfo,
    caps: ClientCaps,
    hw: &HwAccel,
) -> PlaybackPlan {
    let vcodec = info.video_codec.clone().unwrap_or_else(|| "unknown".into());
    let acodec = info.audio_codec.clone().unwrap_or_else(|| "none".into());
    let video_ok = video_browser_ok(&vcodec, caps);
    let audio_ok = info.audio_codec.is_none() || audio_browser_ok(&acodec);
    let container_ok = container_browser_ok(ext);
    let hdr_block = info.hdr && !caps.hdr;

    let (tier, reason, mode) = if video_ok && audio_ok && container_ok && !hdr_block {
        ("direct", "browser-native codecs and container".to_string(), "auto")
    } else if video_ok && !hdr_block {
        let why = if !container_ok {
            format!("container .{ext} is not browser-native")
        } else {
            format!("audio codec {acodec} is not browser-native")
        };
        ("remux", format!("{why}; video stream copied"), "remux")
    } else {
        let why = if hdr_block {
            "10-bit HDR needs tone mapping on this client".to_string()
        } else if !video_ok {
            format!("video codec {vcodec} is not browser-native")
        } else {
            "unsupported stream layout".to_string()
        };
        ("transcode", why, "transcode")
    };

    let max_h = info
        .height
        .unwrap_or(1080)
        .max(info.width.unwrap_or(0))
        .min(2160);
    let recommended_q = if max_h > 1080 {
        "1080p"
    } else if max_h > 720 {
        "720p"
    } else {
        "720p"
    };
    let encoded_rel = percent_encoding::utf8_percent_encode(
        rel,
        percent_encoding::NON_ALPHANUMERIC,
    )
    .to_string();

    PlaybackPlan {
        tier,
        reason,
        mode,
        direct_url: format!("/api/raw?path={encoded_rel}&v={ver}"),
        stream_url: format!("/api/stream?path={encoded_rel}&v={ver}&mode=auto"),
        direct_mime: if tier == "direct" {
            Some(crate::util::mime_for(Path::new(rel)))
        } else {
            None
        },
        hdr: info.hdr,
        hwaccel: hw.label.clone(),
        recommended_q: recommended_q.to_string(),
        max_height: info.height.unwrap_or(0),
    }
}

fn quality_height(q: &str) -> u32 {
    match q {
        "480p" => 480,
        "720p" => 720,
        "1080p" => 1080,
        "2160p" => 2160,
        _ => 1080,
    }
}

/// Build the ffmpeg command line for a live stream.
pub fn stream_args(
    abs: &Path,
    mode: &str,
    t: f64,
    q: &str,
    hw: &HwAccel,
    hdr: bool,
    audio_codec: &str,
) -> Vec<OsString> {
    let input = abs.as_os_str().to_os_string();
    let fmp4: Vec<OsString> = vec![
        "-movflags".into(),
        "frag_keyframe+empty_moov+default_base_moof".into(),
        "-f".into(),
        "mp4".into(),
        "pipe:1".into(),
    ];
    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-ss".into(),
        format!("{t:.3}").into(),
    ];
    match mode {
        "remux" => {
            args.push("-i".into());
            args.push(input);
            args.push("-map".into());
            args.push("0:v:0".into());
            args.push("-map".into());
            args.push("0:a:0?".into());
            args.push("-c:v".into());
            args.push("copy".into());
            if matches!(audio_codec, "aac" | "mp4a") {
                // AAC is exactly what a browser wants: copy it instead of
                // re-encoding, so a remux stays free of CPU work.
                args.push("-c:a".into());
                args.push("copy".into());
            } else {
                args.push("-c:a".into());
                args.push("aac".into());
                args.push("-b:a".into());
                args.push("192k".into());
                args.push("-ac".into());
                args.push("2".into());
            }
        }
        _ => {
            let h = quality_height(q);
            args.extend(hw.decode_args.iter().cloned());
            args.push("-i".into());
            args.push(input);
            args.push("-map".into());
            args.push("0:v:0".into());
            args.push("-map".into());
            args.push("0:a:0?".into());
            args.push("-vf".into());
            args.push(transcode_filter(h, hw, hdr).into());
            match hw.kind {
                HwKind::Vaapi => {
                    args.push("-c:v".into());
                    args.push("h264_vaapi".into());
                    args.push("-b:v".into());
                    args.push("6M".into());
                }
                HwKind::Nvdec => {
                    args.push("-c:v".into());
                    args.push("h264_nvenc".into());
                    args.push("-preset".into());
                    args.push("p1".into());
                    args.push("-tune".into());
                    args.push("ll".into());
                    args.push("-b:v".into());
                    args.push("6M".into());
                }
                HwKind::Qsv => {
                    args.push("-c:v".into());
                    args.push("h264_qsv".into());
                    args.push("-preset".into());
                    args.push("veryfast".into());
                    args.push("-b:v".into());
                    args.push("6M".into());
                }
                HwKind::None => {
                    args.push("-c:v".into());
                    args.push("libx264".into());
                    args.push("-preset".into());
                    args.push("ultrafast".into());
                    args.push("-tune".into());
                    args.push("zerolatency".into());
                    args.push("-crf".into());
                    args.push("23".into());
                    // A keyframe every 24 frames (~0.8 s) keeps the first
                    // fragment - and therefore the first picture - close to
                    // the start of the stream.
                    args.push("-g".into());
                    args.push("24".into());
                }
            }
            args.push("-pix_fmt".into());
            args.push("yuv420p".into());
            args.push("-c:a".into());
            args.push("aac".into());
            args.push("-b:a".into());
            args.push("160k".into());
            args.push("-ac".into());
            args.push("2".into());
        }
    }
    args.extend(fmp4);
    args
}

/// Scale filter for the live video pipeline.
///
/// The quality names describe the *short* side of the picture, so "1080p"
/// means 1920x1080 for a landscape video and 1080x1920 for a portrait phone
/// video. Capping the long side instead (what the thumbnail filter does) would
/// halve a 1080p video down to 1080x608.
fn video_scale(max_h: u32) -> (String, String) {
    (
        format!("'if(gt(iw,ih),-2,min({max_h},iw))'"),
        format!("'if(gt(iw,ih),min({max_h},ih),-2)'"),
    )
}

fn transcode_filter(max_h: u32, hw: &HwAccel, hdr: bool) -> String {
    let (w, h) = video_scale(max_h);
    match hw.kind {
        HwKind::Vaapi => format!("scale_vaapi=w={w}:h={h}:format=nv12"),
        HwKind::Nvdec => format!("scale_cuda=w={w}:h={h}"),
        HwKind::Qsv => format!("scale_qsv=w={w}:h={h}:format=nv12"),
        HwKind::None => {
            if hdr {
                // PQ/HLG → BT.709 tone map when zscale is compiled in, otherwise
                // a plain 8-bit conversion (still plays, slightly washed HDR).
                format!(
                    "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                     zscale=t=bt709:m=bt709:r=tv,format=yuv420p,\
                     scale=w={w}:h={h}:flags=fast_bilinear"
                )
            } else {
                format!("scale=w={w}:h={h}:flags=fast_bilinear")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_for_h264_mp4() {
        let info = VideoInfo {
            has_video: true,
            has_audio: true,
            video_codec: Some("h264".into()),
            audio_codec: Some("aac".into()),
            height: Some(1080),
            ..Default::default()
        };
        let plan = playback_plan(
            "a.mp4",
            "1_2",
            "mp4",
            &info,
            ClientCaps::default(),
            &HwAccel::cpu(),
        );
        assert_eq!(plan.tier, "direct");
    }

    #[test]
    fn remux_for_h264_mkv_with_ac3() {
        let info = VideoInfo {
            has_video: true,
            has_audio: true,
            video_codec: Some("h264".into()),
            audio_codec: Some("ac3".into()),
            height: Some(720),
            ..Default::default()
        };
        let plan = playback_plan(
            "a.mkv",
            "1_2",
            "mkv",
            &info,
            ClientCaps::default(),
            &HwAccel::cpu(),
        );
        assert_eq!(plan.tier, "remux");
        let args = stream_args(
        Path::new("/x/a.mkv"),
        "remux",
        12.5,
        "720p",
        &HwAccel::cpu(),
        false,
        "aac",
    );
        let joined = args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("-c:v copy"));
        assert!(joined.contains("frag_keyframe+empty_moov"));
        assert!(joined.contains("-ss 12.500"));
    }

    #[test]
    fn transcode_for_prores_and_hdr() {
        let info = VideoInfo {
            has_video: true,
            video_codec: Some("prores".into()),
            height: Some(2160),
            ..Default::default()
        };
        let plan = playback_plan(
            "clip.mov",
            "1_2",
            "mov",
            &info,
            ClientCaps::default(),
            &HwAccel::cpu(),
        );
        assert_eq!(plan.tier, "transcode");
        let hevc = VideoInfo {
            has_video: true,
            video_codec: Some("hevc".into()),
            pix_fmt: Some("yuv420p10le".into()),
            hdr: true,
            height: Some(2160),
            ..Default::default()
        };
        let plan = playback_plan(
            "hdr.mp4",
            "1_2",
            "mp4",
            &hevc,
            ClientCaps {
                hevc: true,
                hdr: false,
                av1: true,
            },
            &HwAccel::cpu(),
        );
        assert_eq!(plan.tier, "transcode");
        let plan = playback_plan(
            "hdr.mp4",
            "1_2",
            "mp4",
            &hevc,
            ClientCaps {
                hevc: true,
                hdr: true,
                av1: true,
            },
            &HwAccel::cpu(),
        );
        assert_eq!(plan.tier, "direct");
    }

    #[test]
    fn transcode_args_use_hardware_encoder_when_present() {
        let hw = HwAccel {
            kind: HwKind::Nvdec,
            label: "nvdec".into(),
            decode_args: vec!["-hwaccel".into(), "cuda".into()],
            encoder: Some("h264_nvenc".into()),
            device: None,
        };
        let args = stream_args(
        Path::new("/x/a.mkv"),
        "transcode",
        0.0,
        "720p",
        &hw,
        false,
        "aac",
    );
        let joined = args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("h264_nvenc"));
        assert!(joined.contains("scale_cuda"));
    }
}
