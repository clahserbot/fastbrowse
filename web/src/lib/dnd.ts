// Shared drag & drop payload for the file list and the folder tree.
//
// The paths travel in a custom MIME type so a drop never mixes them up with
// text or URLs, and the plain-text fallback keeps the gesture working in
// browsers that filter custom types.

export const DRAG_MIME = 'application/x-fastbrowse-paths';

import type { DragEvent } from 'react';

/** Put the dragged paths on the event. */
export function writeDragPaths(ev: DragEvent, paths: string[]): void {
  ev.dataTransfer.setData(DRAG_MIME, JSON.stringify(paths));
  ev.dataTransfer.setData('text/plain', paths.join('\n'));
  ev.dataTransfer.effectAllowed = 'copyMove';
}

/** Read the dragged paths back (only meaningful during `drop`). */
export function readDragPaths(ev: DragEvent): string[] {
  const raw = ev.dataTransfer.getData(DRAG_MIME);
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((p): p is string => typeof p === 'string');
  } catch {
    return [];
  }
}

/** Whether the drag carries fastbrowse paths at all. */
export function hasDragPaths(ev: DragEvent): boolean {
  return Array.from(ev.dataTransfer.types).includes(DRAG_MIME);
}
