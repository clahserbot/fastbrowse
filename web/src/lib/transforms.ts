/**
 * Per-file view transforms (rotate / mirror / tilt / loop).
 *
 * They are a *view* preference, not an edit: nothing is written back to disk
 * (the server runs read-only), so they are kept in localStorage keyed by the
 * file path and re-applied every time that file is opened — in a tab, in
 * QuickLook, or after a page reload.
 */
import { useCallback, useSyncExternalStore } from 'react';

export interface Transform {
  /** Quarter turns, 0-3 (clockwise). */
  rotate: number;
  flipH: boolean;
  flipV: boolean;
  /** Fine rotation in degrees, -45…45. */
  tilt: number;
  /** Video only: restart when the clip ends. */
  loop: boolean;
}

export const IDENTITY: Transform = { rotate: 0, flipH: false, flipV: false, tilt: 0, loop: false };

const LS_KEY = 'fastbrowse.transforms.v1';
const MAX_ENTRIES = 2000;

let state: Record<string, Transform> = load();
const listeners = new Set<() => void>();

function load(): Record<string, Transform> {
  try {
    const raw = localStorage.getItem(LS_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, Partial<Transform>>;
    const out: Record<string, Transform> = {};
    for (const [path, t] of Object.entries(parsed)) {
      out[path] = normalize(t);
    }
    return out;
  } catch {
    return {};
  }
}

function normalize(t: Partial<Transform> | undefined): Transform {
  const n = Number(t?.rotate ?? 0);
  const tilt = Number(t?.tilt ?? 0);
  return {
    // `rotate` counts quarter turns (0-3), not degrees.
    rotate: Number.isFinite(n) ? ((Math.round(n) % 4) + 4) % 4 : 0,
    flipH: !!t?.flipH,
    flipV: !!t?.flipV,
    tilt: Number.isFinite(tilt) ? Math.min(45, Math.max(-45, tilt)) : 0,
    loop: !!t?.loop,
  };
}

function emit(): void {
  for (const l of listeners) l();
}

function persist(): void {
  try {
    // Keep the store bounded: drop the oldest-looking half when it grows too big.
    const keys = Object.keys(state);
    if (keys.length > MAX_ENTRIES) {
      for (const k of keys.slice(0, keys.length - MAX_ENTRIES / 2)) delete state[k];
    }
    localStorage.setItem(LS_KEY, JSON.stringify(state));
  } catch {
    /* quota / private mode: the transforms still work for this session */
  }
}

export function getTransform(path: string): Transform {
  return state[path] ?? IDENTITY;
}

export function setTransform(path: string, patch: Partial<Transform>): void {
  const next = normalize({ ...getTransform(path), ...patch });
  const prev = state[path];
  if (
    prev &&
    prev.rotate === next.rotate &&
    prev.flipH === next.flipH &&
    prev.flipV === next.flipV &&
    prev.tilt === next.tilt &&
    prev.loop === next.loop
  ) {
    return;
  }
  state = { ...state, [path]: next };
  persist();
  emit();
}

export function resetTransform(path: string): void {
  if (!state[path]) return;
  const next = { ...state };
  delete next[path];
  state = next;
  persist();
  emit();
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  return () => {
    listeners.delete(cb);
  };
}

/** CSS transform for the media element. Order: tilt → rotate → mirror. */
export function transformCss(t: Transform): string {
  const parts: string[] = [];
  if (t.tilt) parts.push(`rotate(${t.tilt}deg)`);
  if (t.rotate) parts.push(`rotate(${t.rotate * 90}deg)`);
  if (t.flipH || t.flipV) parts.push(`scale(${t.flipH ? -1 : 1}, ${t.flipV ? -1 : 1})`);
  return parts.join(' ');
}

export function isIdentity(t: Transform): boolean {
  return t.rotate === 0 && !t.flipH && !t.flipV && t.tilt === 0 && !t.loop;
}

/** React binding: re-renders only the viewer that shows `path`. */
export function useTransform(path: string): [Transform, (patch: Partial<Transform>) => void, () => void] {
  const t = useSyncExternalStore(
    subscribe,
    () => getTransform(path),
    () => IDENTITY,
  );
  const patch = useCallback((p: Partial<Transform>) => setTransform(path, p), [path]);
  const reset = useCallback(() => resetTransform(path), [path]);
  return [t, patch, reset];
}
