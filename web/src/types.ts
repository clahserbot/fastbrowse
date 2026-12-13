// JSON contracts shared with the Rust backend (`src/types.rs`).

export type MediaKind =
  | 'image'
  | 'heic'
  | 'raw'
  | 'video'
  | 'audio'
  | 'pdf'
  | 'markdown'
  | 'text'
  | 'code'
  | 'archive'
  | 'other';

export interface Entry {
  name: string;
  /** Path relative to the served root, `/` separated ("" is the root itself). */
  path: string;
  parent: string;
  is_dir: boolean;
  size: number;
  /** Milliseconds since the Unix epoch. */
  mtime: number;
  mtime_ns: number;
  kind: MediaKind;
  /** Immutable browser-cache token `<mtime_ns>_<size>`. */
  ver: string;
  width?: number;
  height?: number;
  duration_ms?: number;
  video_codec?: string;
  audio_codec?: string;
  pix_fmt?: string;
  recursive_size?: number;
  recursive_count?: number;
  /** Paired `.mov` of an Apple Live Photo. */
  live?: string;
}

export interface ListResponse {
  path: string;
  parent: string | null;
  name: string;
  dir_mtime_ns: number;
  dir_ver: string;
  count: number;
  dirs: number;
  files: number;
  total_size: number;
  entries: Entry[];
  truncated: boolean;
  cached: boolean;
  generated_ms: number;
}

export interface TreeNode {
  name: string;
  path: string;
  is_dir: boolean;
  has_children: boolean;
}

export interface TreeResponse {
  path: string;
  parent: string | null;
  children: TreeNode[];
}

export interface SearchHit {
  entry: Entry;
  score: number;
}

export interface SearchResponse {
  query: string;
  total: number;
  truncated: boolean;
  hits: SearchHit[];
  took_ms: number;
}

/** The minimal shape the delete confirmation needs. */
export interface DeleteTarget {
  path: string;
  name: string;
  is_dir: boolean;
}

export interface DuplicateFile {
  path: string;
  name: string;
  size: number;
  kind: MediaKind;
  /** Milliseconds since the Unix epoch. */
  mtime: number;
  mtime_ns: number;
  /** Immutable browser-cache token `<mtime_ns>_<size>`. */
  ver: string;
}

export interface DuplicateGroup {
  /** The BLAKE3 hash of the content — the same for every copy. */
  hash: string;
  size: number;
  count: number;
  /** Bytes that would be freed when only one copy is kept. */
  wasted: number;
  files: DuplicateFile[];
}

export interface DuplicateResponse {
  scope: string;
  kind: string;
  scanned: number;
  groups: DuplicateGroup[];
  took_ms: number;
}

export interface FolderStats {
  path: string;
  size: number;
  files: number;
  dirs: number;
  pending: boolean;
  computed_ms: number;
}

export interface ExifSummary {
  camera?: string;
  lens?: string;
  iso?: string;
  aperture?: string;
  shutter?: string;
  focal?: string;
  taken?: string;
  orientation?: number;
  gps?: number[];
}

export type PlaybackTier = 'direct' | 'remux' | 'transcode';
export type StreamMode = 'auto' | 'remux' | 'transcode';

export interface PlaybackPlan {
  tier: PlaybackTier;
  reason: string;
  mode: StreamMode;
  direct_url: string;
  stream_url: string;
  direct_mime?: string;
  hdr: boolean;
  hwaccel: string;
  recommended_q: string;
  max_height: number;
}

export interface ProbeInfo {
  path: string;
  name: string;
  kind: MediaKind;
  size: number;
  mtime: number;
  ver: string;
  width?: number;
  height?: number;
  duration_ms?: number;
  video_codec?: string;
  audio_codec?: string;
  pix_fmt?: string;
  bit_rate?: number;
  frame_rate?: number;
  audio_channels?: number;
  audio_sample_rate?: number;
  hdr: boolean;
  rotation: number;
  live?: string;
  exif?: ExifSummary;
  playback?: PlaybackPlan;
}

export interface ArchiveEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  mtime: number;
}

export interface ArchiveListing {
  path: string;
  format: string;
  entries: ArchiveEntry[];
  truncated: boolean;
}

export interface MetaItem {
  path: string;
  width: number | null;
  height: number | null;
  duration_ms: number | null;
  video_codec: string | null;
  audio_codec: string | null;
  pix_fmt: string | null;
  recursive_size: number | null;
  recursive_count: number | null;
  live: string | null;
}

export interface LaneStat {
  lane: string;
  active: number;
  queued: number;
  permits: number;
  completed: number;
  cancelled: number;
}

export interface ServerStats {
  uptime_s: number;
  requests: number;
  l1: { hits: number; misses: number; hit_rate: number; entries: number; listings: number; probes: number };
  l2: {
    hits: number;
    misses: number;
    hit_rate: number;
    bytes: number;
    files: number;
    quota_bytes: number;
    evictions: number;
    write_errors: number;
  };
  jobs: { started: number; coalesced: number; inflight: number; negative_hits: number };
  lanes: LaneStat[];
  index: { files: number; dirs: number; indexed_this_run: number; complete: boolean };
  hwaccel: { kind: string; label: string; device: string | null; encoder: string | null };
  read_only: boolean;
  prewarm: boolean;
  root: string;
  now_ms: number;
}

export type ServerEvent =
  | { type: 'fs'; path: string; action: string }
  | { type: 'index'; indexed: number; total: number; done: boolean }
  | { type: 'stats'; path: string; size: number; files: number; dirs: number };

export type ThumbSize = 'sm' | 'md' | 'lg';

/** One entry of an encryption or decryption run. */
export interface CryptoEntry {
  path: string;
  output: string;
  bytes: number;
  is_dir: boolean;
}

/** The answer of `/api/encrypt` and `/api/decrypt`. */
export interface CryptoResponse {
  encrypted?: CryptoEntry[];
  decrypted?: CryptoEntry[];
  failed: { path: string; error: string }[];
}
