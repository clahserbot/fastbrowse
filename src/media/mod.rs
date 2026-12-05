//! Universal media engine: images (incl. HEIC/RAW), video, folder mosaics and
//! archives. Every entry point takes a [`CancelToken`] so queued work can be
//! dropped and running `ffmpeg` children killed the moment the client aborts.

pub mod archive;
pub mod folder;
pub mod heif;
pub mod image;
pub mod video;

use std::ffi::OsString;
use std::process::Stdio;

use bytes::Bytes;

use crate::error::{AppError, AppResult};
use crate::lanes::CancelToken;

/// Run `ffmpeg` with the given arguments and collect stdout.
///
/// The child is spawned with `kill_on_drop(true)`, so dropping this future —
/// which happens as soon as the cancellation token fires — kills the process:
/// no zombie processes and no wasted CPU on work nobody is waiting for.
pub async fn ffmpeg_output(args: Vec<OsString>, token: &CancelToken) -> AppResult<Bytes> {
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .map_err(|e| AppError::internal(format!("ffmpeg spawn failed: {e}")))?;
    let run = async move {
        let out = child.wait_with_output().await?;
        if out.status.success() {
            Ok(Bytes::from(out.stdout))
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(AppError::internal(format!(
                "ffmpeg failed ({}): {}",
                out.status.code().unwrap_or(-1),
                first_error_line(&err)
            )))
        }
    };
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(AppError::Cancelled),
        res = run => res,
    }
}

/// Run `ffmpeg` with the given arguments, feeding `input` on stdin.
///
/// Used for the raw HEVC / AV1 streams that come out of a HEIF container:
/// FFmpeg has no HEIF demuxer, but it decodes both codecs happily.
pub async fn ffmpeg_output_stdin(
    args: Vec<OsString>,
    input: Vec<u8>,
    token: &CancelToken,
) -> AppResult<Bytes> {
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::internal(format!("ffmpeg spawn failed: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let tok = token.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let buf = input;
            tokio::select! {
                biased;
                _ = tok.cancelled() => {}
                res = stdin.write_all(&buf) => { let _ = res; }
            }
            let _ = stdin.shutdown().await;
        });
    }
    let run = async move {
        let out = child.wait_with_output().await?;
        if out.status.success() {
            Ok(Bytes::from(out.stdout))
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(AppError::internal(format!(
                "ffmpeg failed ({}): {}",
                out.status.code().unwrap_or(-1),
                first_error_line(&err)
            )))
        }
    };
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(AppError::Cancelled),
        res = run => res,
    }
}

/// Run an arbitrary command and capture stdout + stderr (used for `ffprobe`).
pub async fn command_output(program: &str, args: Vec<OsString>) -> AppResult<(Vec<u8>, String)> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = cmd
        .spawn()
        .map_err(|e| AppError::internal(format!("{program} spawn failed: {e}")))?
        .wait_with_output()
        .await?;
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok((out.stdout, stderr))
    } else {
        Err(AppError::internal(format!(
            "{program} failed: {}",
            first_error_line(&stderr)
        )))
    }
}

fn first_error_line(stderr: &str) -> String {
    stderr
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no output")
        .trim()
        .to_string()
}

/// A real WebP file starts with a `RIFF`/`WEBP` header and is far larger than
/// 32 bytes. FFmpeg exits 0 with a 4-byte stub when `-skip_frame nokey` seeks
/// past the last keyframe, so every consumer validates the output before it is
/// cached or served.
pub fn is_webp(b: &[u8]) -> bool {
    b.len() >= 32 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP"
}

/// `-vf` scale expression that never upscales and always keeps even dimensions.
pub fn scale_filter(max_side: u32, flags: &str) -> String {
    format!(
        "scale='if(gt(iw,ih),min({max_side},iw),-2)':'if(gt(iw,ih),-2,min({max_side},ih))':flags={flags}"
    )
}

/// Output arguments shared by every thumbnail / sprite command: a single WebP
/// frame written to stdout.
pub fn webp_output_args(quality: u8) -> Vec<OsString> {
    vec![
        "-frames:v".into(),
        "1".into(),
        "-an".into(),
        "-sn".into(),
        "-dn".into(),
        "-c:v".into(),
        "libwebp".into(),
        "-q:v".into(),
        quality.to_string().into(),
        "-f".into(),
        "webp".into(),
        "pipe:1".into(),
    ]
}
