import type { Entry, MediaKind } from '../types';

// ---------------------------------------------------------------------------
// Path helpers (all paths are `/` separated and relative to the served root)
// ---------------------------------------------------------------------------

export function basename(p: string): string {
  if (!p) return '';
  const i = p.lastIndexOf('/');
  return i < 0 ? p : p.slice(i + 1);
}

export function dirname(p: string): string {
  if (!p) return '';
  const i = p.lastIndexOf('/');
  return i < 0 ? '' : p.slice(0, i);
}

export function joinPath(a: string, b: string): string {
  if (!a) return b;
  if (!b) return a;
  return `${a}/${b}`;
}

export function extOf(name: string): string {
  const lower = name.toLowerCase();
  if (lower.endsWith('.tar.gz')) return 'tar.gz';
  const i = lower.lastIndexOf('.');
  return i < 0 ? '' : lower.slice(i + 1);
}

export function stemOf(name: string): string {
  const ext = extOf(name);
  return ext ? name.slice(0, name.length - ext.length - 1) : name;
}

export function segments(p: string): string[] {
  return p ? p.split('/').filter(Boolean) : [];
}

// ---------------------------------------------------------------------------
// Natural ordering — mirrors `util::natural_cmp` on the server
// ---------------------------------------------------------------------------

export function naturalCmp(a: string, b: string): number {
  let ia = 0;
  let ib = 0;
  let tie = 0;
  while (ia < a.length && ib < b.length) {
    const da = isDigit(a.charCodeAt(ia));
    const db = isDigit(b.charCodeAt(ib));
    if (da && db) {
      let na = ia;
      while (na < a.length && isDigit(a.charCodeAt(na))) na++;
      let nb = ib;
      while (nb < b.length && isDigit(b.charCodeAt(nb))) nb++;
      const sa = a.slice(ia, na);
      const sb = b.slice(ib, nb);
      const ta = sa.replace(/^0+/, '');
      const tb = sb.replace(/^0+/, '');
      let ord = ta.length - tb.length;
      if (ord === 0) ord = ta < tb ? -1 : ta > tb ? 1 : 0;
      if (ord === 0) ord = nb - na; // fewer leading zeros first
      if (ord !== 0) return ord < 0 ? -1 : 1;
      ia = na;
      ib = nb;
    } else if (da !== db) {
      return da ? -1 : 1;
    } else {
      let na = ia;
      while (na < a.length && !isDigit(a.charCodeAt(na))) na++;
      let nb = ib;
      while (nb < b.length && !isDigit(b.charCodeAt(nb))) nb++;
      const sa = a.slice(ia, na);
      const sb = b.slice(ib, nb);
      const la = sa.toLowerCase();
      const lb = sb.toLowerCase();
      if (la !== lb) return la < lb ? -1 : 1;
      if (tie === 0 && sa !== sb) tie = sa < sb ? -1 : 1;
      if (sa.length !== sb.length) return sa.length - sb.length;
      ia = na;
      ib = nb;
    }
  }
  if (ia < a.length) return 1;
  if (ib < b.length) return -1;
  return tie;
}

function isDigit(c: number): boolean {
  return c >= 48 && c <= 57;
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];

export function formatBytes(n: number | undefined | null, digits = 1): string {
  if (!n || n <= 0) return '0 B';
  const i = Math.min(UNITS.length - 1, Math.floor(Math.log(n) / Math.log(1024)));
  const v = n / Math.pow(1024, i);
  return `${v.toFixed(i === 0 ? 0 : digits)} ${UNITS[i]}`;
}

export function formatDuration(ms: number | undefined | null): string {
  if (ms === undefined || ms === null || ms < 0) return '–';
  const total = Math.round(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (x: number) => x.toString().padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

export function formatDate(ms: number): string {
  if (!ms) return '–';
  const d = new Date(ms);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  const time = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (sameDay) return time;
  const day = d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  if (d.getFullYear() === now.getFullYear()) return `${day} ${time}`;
  return `${day} ${d.getFullYear()}`;
}

export function formatDateTime(ms: number): string {
  if (!ms) return '–';
  return new Date(ms).toLocaleString(undefined, {
    year: 'numeric',
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

export function formatBitrate(bps: number | undefined): string {
  if (!bps) return '–';
  if (bps >= 1_000_000) return `${(bps / 1_000_000).toFixed(1)} Mb/s`;
  return `${Math.round(bps / 1000)} kb/s`;
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

export function isImageKind(k: MediaKind): boolean {
  return k === 'image' || k === 'heic' || k === 'raw';
}

export function isTextKind(k: MediaKind): boolean {
  return k === 'text' || k === 'code' || k === 'markdown';
}

export function hasThumb(e: Entry): boolean {
  return e.is_dir || isImageKind(e.kind) || e.kind === 'video' || e.kind === 'audio';
}

export function kindLabel(e: Entry): string {
  if (e.is_dir) return 'Folder';
  switch (e.kind) {
    case 'image':
      return `${extOf(e.name).toUpperCase() || 'Image'} image`;
    case 'heic':
      return 'HEIC image';
    case 'raw':
      return `${extOf(e.name).toUpperCase()} RAW`;
    case 'video':
      return `${extOf(e.name).toUpperCase() || 'Video'} video`;
    case 'audio':
      return `${extOf(e.name).toUpperCase() || 'Audio'} audio`;
    case 'pdf':
      return 'PDF document';
    case 'markdown':
      return 'Markdown';
    case 'text':
      return 'Text';
    case 'code':
      return `${extOf(e.name).toUpperCase() || 'Source'} source`;
    case 'archive':
      return `${extOf(e.name).toUpperCase()} archive`;
    default:
      return extOf(e.name).toUpperCase() || 'File';
  }
}

/** Small badges rendered on tiles: resolution, HDR, RAW, codecs … */
export function entryBadges(e: Entry): string[] {
  const out: string[] = [];
  if (e.kind === 'raw') out.push('RAW');
  if (e.kind === 'heic') out.push('HEIC');
  if (e.kind === 'video') {
    const h = Math.max(e.width ?? 0, e.height ?? 0);
    if (h >= 3800) out.push('4K');
    else if (h >= 1900) out.push('FHD');
    else if (h >= 1200) out.push('HD');
    if (e.pix_fmt && /10|12/.test(e.pix_fmt)) out.push('10-bit');
    if (e.video_codec && /hevc|h265/i.test(e.video_codec)) out.push('HEVC');
  }
  if (e.live) out.push('LIVE');
  return out;
}

export function thumbSizeFor(cell: number): 'sm' | 'md' | 'lg' {
  if (cell <= 200) return 'sm';
  if (cell <= 380) return 'md';
  return 'lg';
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

/** Clamp helper used by the zoom / pan maths. */
export function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}
