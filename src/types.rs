//! Shared API types (JSON contracts) used by every endpoint.

use serde::Serialize;

use crate::util::MediaKind;

/// One directory entry as returned by `/api/list`, `/api/search` and friends.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    /// Path relative to the served root, `/` separated ("" is the root itself).
    pub path: String,
    pub parent: String,
    pub is_dir: bool,
    pub size: u64,
    /// Modification time in milliseconds since the Unix epoch.
    pub mtime: i64,
    pub mtime_ns: i64,
    pub kind: MediaKind,
    /// Cache-busting version token (`<mtime_ns>_<size>`).
    pub ver: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recursive_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recursive_count: Option<u64>,
    /// Relative path of the paired `.mov` for Apple Live Photos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListResponse {
    pub path: String,
    pub parent: Option<String>,
    pub name: String,
    /// Directory modification time (ns) used for cheap freshness verification.
    pub dir_mtime_ns: i64,
    pub dir_ver: String,
    pub count: usize,
    pub dirs: usize,
    pub files: usize,
    pub total_size: u64,
    pub entries: Vec<Entry>,
    pub truncated: bool,
    /// `true` when the listing was served without re-reading the directory.
    pub cached: bool,
    pub generated_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeNode {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub entry: Entry,
    pub score: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub total: usize,
    pub truncated: bool,
    pub hits: Vec<SearchHit>,
    pub took_ms: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct FolderStats {
    pub path: String,
    pub size: u64,
    pub files: u64,
    pub dirs: u64,
    pub pending: bool,
    pub computed_ms: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ExifSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aperture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shutter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gps: Vec<f64>,
}

/// Playback negotiation result for a video.
#[derive(Debug, Clone, Serialize)]
pub struct PlaybackPlan {
    /// `direct` | `remux` | `transcode`
    pub tier: &'static str,
    pub reason: String,
    /// `auto` | `remux` | `transcode`
    pub mode: &'static str,
    pub direct_url: String,
    pub stream_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_mime: Option<String>,
    pub hdr: bool,
    pub hwaccel: String,
    pub recommended_q: String,
    pub max_height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeInfo {
    pub path: String,
    pub name: String,
    pub kind: MediaKind,
    pub size: u64,
    pub mtime: i64,
    pub ver: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_channels: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_sample_rate: Option<u32>,
    pub hdr: bool,
    pub rotation: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exif: Option<ExifSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback: Option<PlaybackPlan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveListing {
    pub path: String,
    pub format: String,
    pub entries: Vec<ArchiveEntry>,
    pub truncated: bool,
}

/// Events pushed to the browser over `/api/events` (SSE).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Fs { path: String, action: &'static str },
    Index { indexed: u64, total: u64, done: bool },
    Stats { path: String, size: u64, files: u64, dirs: u64 },
}
