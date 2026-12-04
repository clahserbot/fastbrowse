import { useMemo } from 'react';
import type { Entry } from '../types';
import type { MediaFilter, Pane } from '../store/workspace';

export function matchesFilter(e: Entry, filter: MediaFilter): boolean {
  if (filter === 'all') return true;
  if (e.is_dir) return false;
  switch (filter) {
    case 'image':
      return e.kind === 'image' || e.kind === 'heic' || e.kind === 'raw';
    case 'video':
      return e.kind === 'video';
    case 'audio':
      return e.kind === 'audio';
    case 'doc':
      return e.kind === 'pdf' || e.kind === 'markdown' || e.kind === 'text' || e.kind === 'code';
    default:
      return true;
  }
}

/**
 * Entries after the media-type and instant name filters. Ordering is whatever
 * the server returned (natural numeric sort, directories first), so 50k-entry
 * folders never get re-sorted on the main thread.
 */
export function useVisibleEntries(pane: Pane | undefined): Entry[] {
  return useMemo(() => {
    if (!pane) return [];
    // While a newly requested directory is still loading, `entries` still holds
    // the previous folder: never show it under the new breadcrumb.
    if (pane.loadedPath !== pane.path) return [];
    const needle = pane.nameFilter.trim().toLowerCase();
    if (pane.filter === 'all' && !needle) return pane.entries;
    return pane.entries.filter((e) => {
      if (!matchesFilter(e, pane.filter)) return false;
      if (needle && !e.name.toLowerCase().includes(needle)) return false;
      return true;
    });
  }, [pane?.entries, pane?.filter, pane?.nameFilter, pane?.loadedPath, pane?.path]);
}

export function entryMap(entries: Entry[]): Map<string, Entry> {
  const m = new Map<string, Entry>();
  for (const e of entries) m.set(e.path, e);
  return m;
}
