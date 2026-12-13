import type {
  ArchiveListing,
  CryptoResponse,
  DuplicateResponse,
  FolderStats,
  ListResponse,
  MetaItem,
  ProbeInfo,
  SearchResponse,
  ServerStats,
  StreamMode,
  ThumbSize,
  TreeResponse,
} from '../types';

// ---------------------------------------------------------------------------
// Client capability hints — the server uses them to pick direct play vs.
// remux vs. transcode (e.g. HEVC on Safari, HDR on HDR-capable screens).
// ---------------------------------------------------------------------------

function detectCaps(): Record<string, string> {
  const caps: Record<string, string> = {};
  try {
    const v = document.createElement('video');
    const can = (t: string) => {
      const r = v.canPlayType(t);
      return r === 'probably' || r === 'maybe';
    };
    caps['x-client-hevc'] = can('video/mp4; codecs="hvc1.1.6.L93.B0"') || can('video/mp4; codecs="hev1.1.6.L93.B0"') ? '1' : '0';
    caps['x-client-av1'] = can('video/mp4; codecs="av01.0.08M.08"') ? '1' : '0';
    const hdr =
      window.matchMedia?.('(dynamic-range: high)').matches ||
      (window.matchMedia?.('(color-gamut: p3)').matches && window.matchMedia?.('(video-dynamic-range: high)').matches);
    caps['x-client-hdr'] = hdr ? '1' : '0';
  } catch {
    /* capability probing is best effort */
  }
  return caps;
}

export const clientCaps = detectCaps();

// ---------------------------------------------------------------------------
// URL builders
// ---------------------------------------------------------------------------

type QsValue = string | number | boolean | undefined | null;

function qs(params: Record<string, QsValue>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null || v === '') continue;
    sp.set(k, String(v));
  }
  return sp.toString();
}

export const url = {
  list: (path: string, sort: string, order: string, filter: string) =>
    `/api/list?${qs({ path, sort, order, filter: filter === 'all' ? undefined : `type:${filter}` })}`,
  tree: (path: string) => `/api/tree?${qs({ path })}`,
  search: (q: string, scope: string, type: string, limit = 60) =>
    `/api/search?${qs({ q, scope, type: type === 'all' ? undefined : type, limit })}`,
  folderStats: (path: string) => `/api/folder-stats?${qs({ path })}`,
  thumb: (path: string, ver: string, size: ThumbSize, priority: 'high' | 'low' = 'high') =>
    `/api/thumb?${qs({ path, size, v: ver, priority })}`,
  folderThumb: (path: string, ver: string, priority: 'high' | 'low' = 'low') =>
    `/api/folder-thumb?${qs({ path, v: ver, priority })}`,
  sprite: (path: string, ver: string) => `/api/video-sprite?${qs({ path, v: ver })}`,
  preview: (path: string, ver: string, w = 2048) => `/api/preview?${qs({ path, w, v: ver })}`,
  raw: (path: string, ver?: string, download = false) =>
    `/api/raw?${qs({ path, v: ver, download: download ? '1' : undefined })}`,
  stream: (path: string, ver: string, t = 0, mode: StreamMode = 'auto', q?: string) =>
    `/api/stream?${qs({ path, v: ver, t: Math.max(0, Math.floor(t)), mode, q })}`,
  probe: (path: string) => `/api/probe?${qs({ path })}`,
  archiveList: (path: string) => `/api/archive-list?${qs({ path })}`,
  duplicates: (path: string, kind: string) => `/api/duplicates?${qs({ path, kind })}`,
  stats: () => '/api/stats',
  events: () => '/api/events',
};

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

/** Latency of the most recent JSON request, surfaced by the performance HUD. */
export const lastLatency = { ms: 0 };

export class ApiError extends Error {
  status: number;
  constructor(message: string, status: number) {
    super(message);
    this.status = status;
  }
}

async function request<T>(input: string, init: RequestInit = {}): Promise<T> {
  const t0 = performance.now();
  const headers = new Headers(init.headers);
  for (const [k, v] of Object.entries(clientCaps)) headers.set(k, v);
  if (init.body && !headers.has('content-type')) headers.set('content-type', 'application/json');
  const res = await fetch(input, { ...init, headers, credentials: 'same-origin' });
  lastLatency.ms = Math.round(performance.now() - t0);
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const body = (await res.json()) as { error?: string };
      if (body?.error) msg = body.error;
    } catch {
      /* non-JSON error body */
    }
    throw new ApiError(msg, res.status);
  }
  return (await res.json()) as T;
}

export function getJson<T>(input: string, signal?: AbortSignal): Promise<T> {
  return request<T>(input, { signal });
}

export function postJson<T>(input: string, body: unknown, signal?: AbortSignal): Promise<T> {
  return request<T>(input, { method: 'POST', body: JSON.stringify(body), signal });
}

export const api = {
  list: (path: string, sort: string, order: string, filter: string, signal?: AbortSignal) =>
    getJson<ListResponse>(url.list(path, sort, order, filter), signal),
  tree: (path: string, signal?: AbortSignal) => getJson<TreeResponse>(url.tree(path), signal),
  search: (q: string, scope: string, type: string, limit?: number, signal?: AbortSignal) =>
    getJson<SearchResponse>(url.search(q, scope, type, limit), signal),
  folderStats: (path: string, signal?: AbortSignal) => getJson<FolderStats>(url.folderStats(path), signal),
  probe: (path: string, signal?: AbortSignal) => getJson<ProbeInfo>(url.probe(path), signal),
  archiveList: (path: string, signal?: AbortSignal) => getJson<ArchiveListing>(url.archiveList(path), signal),
  metaBatch: (paths: string[], signal?: AbortSignal) =>
    postJson<{ items: MetaItem[] }>('/api/meta-batch', { paths }, signal),
  stats: (signal?: AbortSignal) => getJson<ServerStats>(url.stats(), signal),
  /** Rename one entry inside its own folder. */
  rename: (path: string, name: string) =>
    postJson<{ path: string; changed: boolean }>('/api/rename', { path, name }),
  /** Move entries into another folder of the library. */
  move: (paths: string[], dest: string) =>
    postJson<{ moved: { from: string; to: string }[] }>('/api/move', { paths, dest }),
  /** Copy entries into another folder of the library (the sources stay). */
  copy: (paths: string[], dest: string) =>
    postJson<{ copied: { from: string; to: string }[] }>('/api/copy', { paths, dest }),
  /** Delete entries from the disk — for real, there is no trash. */
  delete: (paths: string[]) =>
    postJson<{ deleted: string[]; failed: { path: string; error: string }[] }>('/api/delete', { paths }),
  /** Encrypt entries with a password — the encrypted copy stays on the device. */
  encrypt: (paths: string[], password: string) =>
    postJson<CryptoResponse>('/api/encrypt', { paths, password }),
  /** Decrypt `.age` entries with a password. */
  decrypt: (paths: string[], password: string) =>
    postJson<CryptoResponse>('/api/decrypt', { paths, password }),
  /** Find the groups of byte-identical files below a folder. */
  duplicates: (path: string, kind: string, signal?: AbortSignal) =>
    getJson<DuplicateResponse>(url.duplicates(path, kind), signal),
};

function filenameFromDisposition(header: string | null): string | null {
  if (!header) return null;
  const utf8 = /filename\*=UTF-8''([^;]+)/i.exec(header);
  if (utf8) {
    try {
      return decodeURIComponent(utf8[1]);
    } catch {
      /* fall through */
    }
  }
  const plain = /filename="?([^";]+)"?/i.exec(header);
  return plain ? plain[1] : null;
}

interface SaveHandle {
  createWritable: () => Promise<{
    write: (chunk: Uint8Array) => Promise<void>;
    close: () => Promise<void>;
  }>;
}

/**
 * Streaming download of a multi-selection: the server pipes a `.tar` / stored
 * `.zip` without any temp file, and where the browser exposes the File System
 * Access API the bytes go straight to disk instead of through memory.
 */
export async function downloadArchive(paths: string[], format: 'zip' | 'tar'): Promise<void> {
  const headers = new Headers({ 'content-type': 'application/json' });
  for (const [k, v] of Object.entries(clientCaps)) headers.set(k, v);
  const res = await fetch('/api/download-archive', {
    method: 'POST',
    headers,
    body: JSON.stringify({ paths, format }),
    credentials: 'same-origin',
  });
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const body = (await res.json()) as { error?: string };
      if (body?.error) msg = body.error;
    } catch {
      /* non-JSON error body */
    }
    throw new ApiError(msg, res.status);
  }
  const filename = filenameFromDisposition(res.headers.get('content-disposition')) ?? `fastbrowse.${format}`;
  const stream = res.body;
  if (!stream) throw new Error('empty response');

  const picker = (window as unknown as { showSaveFilePicker?: (o?: unknown) => Promise<SaveHandle> })
    .showSaveFilePicker;
  if (picker) {
    let handle: SaveHandle | null = null;
    try {
      handle = await picker({ suggestedName: filename });
    } catch (e) {
      if ((e as DOMException)?.name === 'AbortError') return; // user cancelled
    }
    if (handle) {
      const writable = await handle.createWritable();
      const reader = stream.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        await writable.write(value);
      }
      await writable.close();
      return;
    }
  }

  const parts: BlobPart[] = [];
  const reader = stream.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
  }
  const blob = new Blob(parts, { type: format === 'tar' ? 'application/x-tar' : 'application/zip' });
  const a = document.createElement('a');
  const href = URL.createObjectURL(blob);
  a.href = href;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(href), 60_000);
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  }
}
