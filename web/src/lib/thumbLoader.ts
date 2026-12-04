/**
 * Viewport-aware thumbnail loader.
 *
 * Every tile asks for its image through `loadThumb`. The loader keeps
 *   * a small in-memory LRU of blob URLs (so re-mounting a tile is instant),
 *   * a priority queue (nearest to the viewport centre first),
 *   * a bounded number of concurrent fetches,
 *   * one `AbortController` per *request* (not per tile) so scrolling past a
 *     tile cancels the network request *and* the server-side FFmpeg job as
 *     soon as the last interested tile is gone.
 *
 * A request is shared by every tile showing the same URL and is only aborted
 * when all of them have left; a request that somehow never settles is cut off
 * by a hard timeout so the queue can never stall forever.
 */

export type ThumbPriority = 'high' | 'low';

interface Waiter {
  resolve: (blobUrl: string) => void;
  reject: (err: unknown) => void;
  signal: AbortSignal;
  cleanup?: () => void;
}

interface Flight {
  url: string;
  priority: number;
  ctrl: AbortController;
  waiters: Waiter[];
  started: boolean;
}

const MAX_CACHE = 600;
const CACHE_BYTES = 96 * 1024 * 1024;
const CONCURRENCY = 8;
/** Nothing legitimate takes this long: a wedged request must not pin a slot. */
const REQUEST_TIMEOUT_MS = 45_000;

const cache = new Map<string, { blobUrl: string; bytes: number; last: number }>();
let cacheBytes = 0;
let tick = 0;

const queue: Flight[] = [];
const flights = new Map<string, Flight>();
let active = 0;

function abortError(): DOMException {
  return new DOMException('aborted', 'AbortError');
}

function evictIfNeeded(): void {
  while (cache.size > MAX_CACHE || cacheBytes > CACHE_BYTES) {
    let oldestKey: string | null = null;
    let oldest = Infinity;
    for (const [k, v] of cache) {
      if (v.last < oldest) {
        oldest = v.last;
        oldestKey = k;
      }
    }
    if (!oldestKey) break;
    const v = cache.get(oldestKey)!;
    cache.delete(oldestKey);
    cacheBytes -= v.bytes;
    URL.revokeObjectURL(v.blobUrl);
  }
}

export function cachedThumb(url: string): string | null {
  const hit = cache.get(url);
  if (!hit) return null;
  hit.last = ++tick;
  return hit.blobUrl;
}

/** Remove a flight from the queue/map and kill its request. */
function dropFlight(f: Flight): void {
  if (!f.started) {
    const i = queue.indexOf(f);
    if (i >= 0) queue.splice(i, 1);
  }
  if (flights.get(f.url) === f) flights.delete(f.url);
  f.ctrl.abort();
}

function settle(f: Flight, blobUrl: string | null, err: unknown): void {
  const waiters = f.waiters.splice(0);
  for (const w of waiters) {
    w.cleanup?.();
    if (err) w.reject(err);
    else w.resolve(blobUrl as string);
  }
}

function pump(): void {
  while (active < CONCURRENCY && queue.length > 0) {
    queue.sort((a, b) => a.priority - b.priority);
    const flight = queue.shift()!;
    if (flight.waiters.length === 0) {
      if (flights.get(flight.url) === flight) flights.delete(flight.url);
      continue;
    }
    flight.started = true;
    active++;
    void run(flight).finally(() => {
      active--;
      pump();
    });
  }
}

async function run(f: Flight): Promise<void> {
  let timer: number | undefined;
  try {
    const timeout = new Promise<never>((_, reject) => {
      timer = window.setTimeout(() => {
        f.ctrl.abort();
        reject(new Error('thumb timeout'));
      }, REQUEST_TIMEOUT_MS);
    });
    const res = await Promise.race([
      fetch(f.url, { signal: f.ctrl.signal, credentials: 'same-origin' }),
      timeout,
    ]);
    if (!res.ok) throw new Error(`thumb ${res.status}`);
    const blob = await res.blob();
    const blobUrl = URL.createObjectURL(blob);
    cache.set(f.url, { blobUrl, bytes: blob.size, last: ++tick });
    cacheBytes += blob.size;
    evictIfNeeded();
    settle(f, blobUrl, null);
  } catch (err) {
    settle(f, null, err);
  } finally {
    if (timer !== undefined) window.clearTimeout(timer);
    if (flights.get(f.url) === f) flights.delete(f.url);
  }
}

/**
 * Load one thumbnail. `priority` is a distance metric: smaller = sooner.
 * Resolves with a blob URL. Aborting rejects with an `AbortError`.
 */
export function loadThumb(url: string, priority: number, signal: AbortSignal): Promise<string> {
  const hit = cachedThumb(url);
  if (hit) return Promise.resolve(hit);

  const existing = flights.get(url);
  if (existing) {
    // Shared request: it survives one tile scrolling away and is only aborted
    // when every waiter is gone. A still-queued flight can still be promoted.
    if (!existing.started && priority < existing.priority) existing.priority = priority;
    return join(existing, signal);
  }
  const flight: Flight = { url, priority, ctrl: new AbortController(), waiters: [], started: false };
  flights.set(url, flight);
  // The waiter must be registered *before* the flight is queued: `pump()` drops
  // queued flights that nobody is waiting for yet.
  const p = join(flight, signal);
  queue.push(flight);
  pump();
  return p;
}

function join(f: Flight, signal: AbortSignal): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const waiter: Waiter = { resolve, reject, signal };
    const onAbort = () => {
      const i = f.waiters.indexOf(waiter);
      if (i >= 0) f.waiters.splice(i, 1);
      reject(abortError());
      if (f.waiters.length === 0) dropFlight(f);
    };
    waiter.cleanup = () => signal.removeEventListener('abort', onAbort);
    signal.addEventListener('abort', onAbort, { once: true });
    f.waiters.push(waiter);
    if (signal.aborted) onAbort();
  });
}

/** Warm the cache without a tile (filmstrip / neighbour prefetch). */
export function prefetchThumb(url: string, priority = 1_000_000): void {
  if (cache.has(url) || flights.has(url)) return;
  const ctrl = new AbortController();
  loadThumb(url, priority, ctrl.signal).catch(() => undefined);
}

export function dropThumb(url: string): void {
  const v = cache.get(url);
  if (!v) return;
  cache.delete(url);
  cacheBytes -= v.bytes;
  URL.revokeObjectURL(v.blobUrl);
}

export function clearThumbCache(): void {
  for (const v of cache.values()) URL.revokeObjectURL(v.blobUrl);
  cache.clear();
  cacheBytes = 0;
}
