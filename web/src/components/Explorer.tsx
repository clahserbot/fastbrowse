import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  ClipboardPaste,
  Copy,
  Download,
  ExternalLink,
  FolderInput,
  FolderOpen,
  Info,
  Loader2,
  Lock,
  MoveRight,
  Scissors,
  Trash2,
  Unlock,
  X,
} from 'lucide-react';
import type { Entry } from '../types';
import { api, copyText, downloadArchive } from '../lib/api';
import {
  clamp,
  dirname,
  entryBadges,
  formatBytes,
  formatDate,
  formatDuration,
  kindLabel,
  thumbSizeFor,
} from '../lib/format';
import { DRAG_MIME, readDragPaths, writeDragPaths } from '../lib/dnd';
import { entryMap, useVisibleEntries } from '../hooks/useListing';
import { useWorkspace } from '../store/workspace';
import { Thumb } from './Thumb';
import { EntryIcon } from './Icon';

interface Props {
  tabId: string;
  paneIdx: number;
}

interface Dims {
  w: number;
  h: number;
}

interface GalleryRow {
  items: { entry: Entry; aspect: number }[];
  height: number;
}

const GAP = 8;
const GRID_LABEL = 34;
const LIST_ROW = 36;
const LIST_HEAD = 28;
/** Breathing room above the first row so selection rings are never clipped. */
const TOP_PAD = 6;

function aspectOf(e: Entry, dims: Record<string, Dims>): number {
  if (e.width && e.height) return e.width / e.height;
  const d = dims[e.path];
  if (d) return d.w / d.h;
  if (e.is_dir) return 1;
  switch (e.kind) {
    case 'video':
      return 16 / 9;
    case 'image':
    case 'heic':
    case 'raw':
      return 4 / 3;
    default:
      return 1;
  }
}

function layoutGallery(
  entries: Entry[],
  width: number,
  targetH: number,
  dims: Record<string, Dims>,
): GalleryRow[] {
  const rows: GalleryRow[] = [];
  let row: { entry: Entry; aspect: number }[] = [];
  let sum = 0;
  const close = (last: boolean) => {
    if (row.length === 0) return;
    const avail = Math.max(60, width - GAP * (row.length - 1));
    let h = targetH * (avail / Math.max(1, sum));
    h = last ? Math.min(targetH, h) : clamp(h, targetH * 0.6, targetH * 1.5);
    rows.push({ items: row, height: Math.round(h) });
    row = [];
    sum = 0;
  };
  for (const e of entries) {
    const aspect = clamp(aspectOf(e, dims), 0.45, 3.4);
    const w = aspect * targetH;
    const next = sum + w + (row.length > 0 ? GAP : 0);
    if (row.length > 0 && next > width) close(false);
    row.push({ entry: e, aspect });
    sum += w;
  }
  close(true);
  return rows;
}

export const Explorer: React.FC<Props> = ({ tabId, paneIdx }) => {
  const pane = useWorkspace((s) => s.tabs.find((t) => t.id === tabId)?.panes[paneIdx]);
  const entries = useVisibleEntries(pane);
  const byPath = useMemo(() => entryMap(entries), [entries]);
  const thumbSize = useWorkspace((s) => s.thumbSize);
  const folderStats = useWorkspace((s) => s.folderStats);
  const openEntry = useWorkspace((s) => s.openEntry);
  const navigate = useWorkspace((s) => s.navigate);
  const setSelection = useWorkspace((s) => s.setSelection);
  const toggleSelect = useWorkspace((s) => s.toggleSelect);
  const selectRange = useWorkspace((s) => s.selectRange);
  const setScrollTop = useWorkspace((s) => s.setScrollTop);
  const setContextMenu = useWorkspace((s) => s.setContextMenu);
  const setQuickLook = useWorkspace((s) => s.setQuickLook);
  const setInfoPanel = useWorkspace((s) => s.setInfoPanel);
  const ensureFolderStats = useWorkspace((s) => s.ensureFolderStats);
  const toast = useWorkspace((s) => s.toast);
  const readOnly = useWorkspace((s) => s.readOnly);
  const startRename = useWorkspace((s) => s.startRename);
  const cutEntries = useWorkspace((s) => s.cutEntries);
  const copyEntries = useWorkspace((s) => s.copyEntries);
  const pasteInto = useWorkspace((s) => s.pasteInto);
  const selectAll = useWorkspace((s) => s.selectAll);
  const startTransfer = useWorkspace((s) => s.startTransfer);
  const movePaths = useWorkspace((s) => s.movePaths);
  const startDelete = useWorkspace((s) => s.startDelete);
  const startCrypto = useWorkspace((s) => s.startCrypto);
  const clipboard = useWorkspace((s) => s.clipboard);

  const parentRef = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  const [dims, setDims] = useState<Record<string, Dims>>({});
  const dimsRequested = useRef<Set<string>>(new Set());
  const [band, setBand] = useState<{ x0: number; y0: number; x1: number; y1: number } | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const bandStart = useRef<{ x: number; y: number; base: Set<string>; additive: boolean } | null>(null);
  const suppressClick = useRef(false);
  const scrollTimer = useRef<number | undefined>(undefined);
  const restored = useRef<string>('');

  const view = pane?.view ?? 'grid';
  const cell = thumbSize;
  const cols = Math.max(1, Math.floor((Math.max(0, width - 16) + GAP) / (cell + GAP)));
  const galleryRows = useMemo(
    () => (view === 'gallery' ? layoutGallery(entries, Math.max(80, width - 16), cell, dims) : []),
    [view, entries, width, cell, dims],
  );

  const rowCount =
    view === 'grid' ? Math.ceil(entries.length / cols) : view === 'gallery' ? galleryRows.length : entries.length;

  const rowHeight = useCallback(
    (i: number) => {
      if (view === 'grid') return cell + GRID_LABEL + GAP;
      if (view === 'gallery') return (galleryRows[i]?.height ?? cell) + GAP;
      return LIST_ROW;
    },
    [view, cell, galleryRows],
  );

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => parentRef.current,
    estimateSize: rowHeight,
    overscan: view === 'gallery' ? 3 : 5,
  });

  // Re-measure whenever the layout inputs change.
  useEffect(() => {
    virtualizer.measure();
  }, [virtualizer, rowHeight, width]);

  // Container width for the responsive grid / gallery maths.
  useEffect(() => {
    const el = parentRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  // Restore the saved scroll offset once per (tab, pane, path).
  useEffect(() => {
    if (!pane) return;
    const key = `${tabId}:${paneIdx}:${pane.path}`;
    if (restored.current === key) return;
    restored.current = key;
    const el = parentRef.current;
    if (el) el.scrollTop = pane.scrollTop;
  }, [tabId, paneIdx, pane?.path, pane?.scrollTop, pane]);

  const pendingTop = useRef(0);
  const onScroll = useCallback(() => {
    const el = parentRef.current;
    if (!el) return;
    if (scrollTimer.current !== undefined) window.clearTimeout(scrollTimer.current);
    const top = el.scrollTop;
    pendingTop.current = top;
    scrollTimer.current = window.setTimeout(() => setScrollTop(tabId, paneIdx, top), 120);
  }, [setScrollTop, tabId, paneIdx]);

  // Flush a pending scroll update so unmounting (tab switch, virtualiser
  // recycling) never loses the last position.
  useEffect(
    () => () => {
      if (scrollTimer.current !== undefined) {
        window.clearTimeout(scrollTimer.current);
        scrollTimer.current = undefined;
        setScrollTop(tabId, paneIdx, pendingTop.current);
      }
    },
    [setScrollTop, tabId, paneIdx],
  );

  const virtualRows = virtualizer.getVirtualItems();
  const firstRow = virtualRows[0]?.index ?? 0;
  const lastRow = virtualRows[virtualRows.length - 1]?.index ?? 0;

  // Hydrate missing dimensions for the justified gallery (visible rows only).
  useEffect(() => {
    if (view !== 'gallery') return;
    const missing: string[] = [];
    for (let r = firstRow; r <= lastRow && missing.length < 200; r++) {
      const row = galleryRows[r];
      if (!row) continue;
      for (const it of row.items) {
        const e = it.entry;
        if (e.is_dir || (e.width && e.height) || dimsRequested.current.has(e.path)) continue;
        dimsRequested.current.add(e.path);
        missing.push(e.path);
      }
    }
    if (missing.length === 0) return;
    let alive = true;
    void api
      .metaBatch(missing)
      .then((res) => {
        if (!alive) return;
        setDims((prev) => {
          const next = { ...prev };
          for (const it of res.items) {
            if (it.width && it.height) next[it.path] = { w: it.width, h: it.height };
          }
          return next;
        });
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [view, firstRow, lastRow, galleryRows]);

  // Recursive folder sizes for the folders that are actually on screen.
  useEffect(() => {
    const paths: string[] = [];
    for (let r = firstRow; r <= lastRow && paths.length < 12; r++) {
      const slice =
        view === 'grid'
          ? entries.slice(r * cols, r * cols + cols)
          : view === 'gallery'
            ? (galleryRows[r]?.items.map((i) => i.entry) ?? [])
            : entries.slice(r, r + 1);
      for (const e of slice) if (e.is_dir) paths.push(e.path);
    }
    if (paths.length) ensureFolderStats(paths);
  }, [view, firstRow, lastRow, entries, cols, galleryRows, ensureFolderStats]);

  const selected = useMemo(() => new Set(pane?.selection ?? []), [pane?.selection]);
  const order = useMemo(() => entries.map((e) => e.path), [entries]);

  // ------------------------------------------------------------- selection
  const focusIndex = useMemo(() => {
    const f = pane?.focus;
    return f ? entries.findIndex((e) => e.path === f) : -1;
  }, [entries, pane?.focus]);

  const scrollToEntry = useCallback(
    (index: number) => {
      if (index < 0) return;
      const row = view === 'grid' ? Math.floor(index / cols) : index;
      virtualizer.scrollToIndex(row, { align: 'auto' });
    },
    [view, cols, virtualizer],
  );

  const moveFocus = useCallback(
    (next: number, extend: boolean) => {
      if (!pane || entries.length === 0) return;
      const i = clamp(next, 0, entries.length - 1);
      const target = entries[i];
      if (extend) selectRange(tabId, paneIdx, target.path, order);
      else setSelection(tabId, paneIdx, [target.path], target.path);
      useWorkspace.setState((s) => ({
        tabs: s.tabs.map((t) =>
          t.id !== tabId
            ? t
            : {
                ...t,
                panes: t.panes.map((p, pi) => (pi === paneIdx ? { ...p, focus: target.path } : p)),
              },
        ),
      }));
      scrollToEntry(i);
    },
    [pane, entries, order, selectRange, setSelection, tabId, paneIdx, scrollToEntry],
  );

  const activate = useCallback(
    (e: Entry) => {
      if (e.is_dir) navigate(tabId, paneIdx, e.path);
      else openEntry(e, { pane: paneIdx, items: entries });
    },
    [navigate, openEntry, tabId, paneIdx, entries],
  );

  const onItemClick = useCallback(
    (e: Entry, ev: React.MouseEvent) => {
      if (suppressClick.current) return;
      if (ev.shiftKey) selectRange(tabId, paneIdx, e.path, order);
      else if (ev.metaKey || ev.ctrlKey) toggleSelect(tabId, paneIdx, e.path);
      else setSelection(tabId, paneIdx, [e.path], e.path);
      parentRef.current?.focus({ preventScroll: true });
    },
    [order, selectRange, setSelection, toggleSelect, tabId, paneIdx],
  );

  const onItemDoubleClick = useCallback((e: Entry) => activate(e), [activate]);

  const onItemAuxClick = useCallback(
    (e: Entry) => openEntry(e, { newTab: true, background: true, items: entries }),
    [openEntry, entries],
  );

  const onItemContextMenu = useCallback(
    (e: Entry, ev: React.MouseEvent) => {
      ev.preventDefault();
      if (!selected.has(e.path)) setSelection(tabId, paneIdx, [e.path], e.path);
      setContextMenu({ x: ev.clientX, y: ev.clientY, entry: e });
    },
    [selected, setSelection, setContextMenu, tabId, paneIdx],
  );

  // ------------------------------------------------------------ rubber band
  useEffect(() => {
    if (!band) return;
    const onMove = (ev: MouseEvent) => {
      const start = bandStart.current;
      if (!start) return;
      setBand({ x0: start.x, y0: start.y, x1: ev.clientX, y1: ev.clientY });
    };
    const onUp = (ev: MouseEvent) => {
      const start = bandStart.current;
      bandStart.current = null;
      setBand(null);
      if (!start) return;
      const minX = Math.min(start.x, ev.clientX);
      const maxX = Math.max(start.x, ev.clientX);
      const minY = Math.min(start.y, ev.clientY);
      const maxY = Math.max(start.y, ev.clientY);
      if (maxX - minX < 4 && maxY - minY < 4) {
        if (!start.additive) setSelection(tabId, paneIdx, [], null);
        return;
      }
      suppressClick.current = true;
      window.setTimeout(() => {
        suppressClick.current = false;
      }, 60);
      const hits: string[] = [...start.base];
      const nodes = parentRef.current?.querySelectorAll<HTMLElement>('[data-path]') ?? [];
      nodes.forEach((n) => {
        const r = n.getBoundingClientRect();
        const overlap = r.left < maxX && r.right > minX && r.top < maxY && r.bottom > minY;
        if (overlap) {
          const p = n.dataset.path;
          if (p && !hits.includes(p)) hits.push(p);
        }
      });
      setSelection(tabId, paneIdx, hits, hits[hits.length - 1] ?? null);
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [band, setSelection, tabId, paneIdx]);

  const onMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const el = parentRef.current;
    if (!el) return;
    const target = e.target as HTMLElement;
    if (target.closest('[data-path]')) return;
    if (e.nativeEvent.offsetX > el.clientWidth || e.nativeEvent.offsetY > el.clientHeight) return; // scrollbar
    e.preventDefault();
    el.focus({ preventScroll: true });
    bandStart.current = {
      x: e.clientX,
      y: e.clientY,
      base: e.shiftKey || e.metaKey || e.ctrlKey ? new Set(selected) : new Set<string>(),
      additive: e.shiftKey || e.metaKey || e.ctrlKey,
    };
    setBand({ x0: e.clientX, y0: e.clientY, x1: e.clientX, y1: e.clientY });
  };

  // ------------------------------------------------------------ drag & drop
  const onDragStart = useCallback(
    (e: Entry, ev: React.DragEvent) => {
      if (readOnly) return;
      // Dragging one entry of a multi-selection drags the whole selection.
      const paths = selected.has(e.path) && selected.size > 1 ? [...selected] : [e.path];
      writeDragPaths(ev, paths);
    },
    [readOnly, selected],
  );

  const onDragOver = useCallback(
    (e: Entry, ev: React.DragEvent) => {
      if (!e.is_dir || readOnly) return;
      if (!ev.dataTransfer.types.includes(DRAG_MIME)) return;
      ev.preventDefault();
      ev.dataTransfer.dropEffect = 'move';
      setDropTarget(e.path);
    },
    [readOnly],
  );

  const onDragLeave = useCallback((e: Entry) => {
    setDropTarget((cur) => (cur === e.path ? null : cur));
  }, []);

  const onDropOnFolder = useCallback(
    (e: Entry, ev: React.DragEvent) => {
      ev.preventDefault();
      ev.stopPropagation();
      setDropTarget(null);
      if (!e.is_dir) return;
      const paths = readDragPaths(ev);
      if (paths.length === 0) return;
      if (paths.every((p) => dirname(p) === e.path)) {
        toast('Already in this folder', 'error');
        return;
      }
      void movePaths(paths, e.path);
    },
    [movePaths, toast],
  );

  const dragProps = (e: Entry) => ({
    draggable: !readOnly,
    onDragStart: (ev: React.DragEvent) => onDragStart(e, ev),
    onDragOver: (ev: React.DragEvent) => onDragOver(e, ev),
    onDragLeave: () => onDragLeave(e),
    onDrop: (ev: React.DragEvent) => onDropOnFolder(e, ev),
  });

  // ---------------------------------------------------------------- keyboard
  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!pane || entries.length === 0) return;
    const cur = focusIndex < 0 ? 0 : focusIndex;
    const step = view === 'grid' ? cols : 1;
    const mod = e.metaKey || e.ctrlKey;
    if (mod && !e.altKey && (e.key === 'x' || e.key === 'X')) {
      e.preventDefault();
      if (readOnly) return;
      const sel = pane.selection.length ? pane.selection : focusIndex >= 0 ? [entries[focusIndex].path] : [];
      cutEntries(sel);
      return;
    }
    if (mod && !e.altKey && (e.key === 'c' || e.key === 'C')) {
      e.preventDefault();
      if (readOnly) return;
      const sel = pane.selection.length ? pane.selection : focusIndex >= 0 ? [entries[focusIndex].path] : [];
      copyEntries(sel);
      return;
    }
    if (mod && !e.altKey && (e.key === 'a' || e.key === 'A')) {
      e.preventDefault();
      selectAll(tabId, paneIdx, order);
      return;
    }
    if (mod && !e.altKey && (e.key === 'v' || e.key === 'V')) {
      e.preventDefault();
      if (readOnly) return;
      void pasteInto(pane.path);
      return;
    }
    switch (e.key) {
      case 'ArrowRight':
        e.preventDefault();
        moveFocus(cur + 1, e.shiftKey);
        break;
      case 'ArrowLeft':
        e.preventDefault();
        moveFocus(cur - 1, e.shiftKey);
        break;
      case 'ArrowDown':
        e.preventDefault();
        moveFocus(cur + step, e.shiftKey);
        break;
      case 'ArrowUp':
        e.preventDefault();
        moveFocus(cur - step, e.shiftKey);
        break;
      case 'Home':
        e.preventDefault();
        moveFocus(0, e.shiftKey);
        break;
      case 'End':
        e.preventDefault();
        moveFocus(entries.length - 1, e.shiftKey);
        break;
      case 'Enter':
        e.preventDefault();
        if (focusIndex >= 0) {
          const target = entries[focusIndex];
          if (e.metaKey || e.ctrlKey) openEntry(target, { newTab: true, items: entries });
          else activate(target);
        }
        break;
      case ' ':
        e.preventDefault();
        if (focusIndex >= 0) setQuickLook({ entry: entries[focusIndex], items: entries });
        break;
      case 'Escape':
        if (pane.selection.length) setSelection(tabId, paneIdx, [], null);
        break;
      case 'F2':
        e.preventDefault();
        if (!readOnly && focusIndex >= 0) startRename(entries[focusIndex]);
        break;
      case 'Delete': {
        e.preventDefault();
        if (readOnly) return;
        const sel = pane.selection.length ? pane.selection : focusIndex >= 0 ? [entries[focusIndex].path] : [];
        const targets = sel
          .map((p) => entries.find((x) => x.path === p))
          .filter((x): x is Entry => !!x)
          .map((x) => ({ path: x.path, name: x.name, is_dir: x.is_dir }));
        if (targets.length) startDelete(targets);
        break;
      }
      default:
        break;
    }
  };

  // ---------------------------------------------------------------- render
  const thumbPriority = (rowIndex: number) => Math.abs(rowIndex - firstRow);
  const selectionPaths = pane?.selection ?? [];

  const renderTile = (e: Entry, rowIdx: number, style: React.CSSProperties, w?: number) => {
    const isSel = selected.has(e.path);
    const isFocus = pane?.focus === e.path;
    const isDrop = dropTarget === e.path;
    const badges = entryBadges(e);
    const stats = e.is_dir ? folderStats[e.path] : undefined;
    const cellW = w ?? cell;
    return (
      <div
        key={e.path}
        data-path={e.path}
        style={style}
        {...dragProps(e)}
        onClick={(ev) => onItemClick(e, ev)}
        onDoubleClick={() => onItemDoubleClick(e)}
        onAuxClick={(ev) => {
          if (ev.button === 1) {
            ev.preventDefault();
            onItemAuxClick(e);
          }
        }}
        onContextMenu={(ev) => onItemContextMenu(e, ev)}
        className={`group relative cursor-pointer select-none rounded-lg p-1 transition-colors ${
          isSel
            ? 'bg-sky-500/15 ring-2 ring-inset ring-sky-500'
            : 'hover:bg-zinc-200/60 dark:hover:bg-zinc-800/60'
        } ${isFocus ? 'outline outline-1 outline-sky-400/60' : ''} ${
          isDrop ? 'bg-sky-500/25 ring-2 ring-inset ring-sky-400' : ''
        }`}
        title={e.name}
      >
        <Thumb
          entry={e}
          size={thumbSizeFor(cellW)}
          priority={thumbPriority(rowIdx)}
          folderPriority="high"
          className="aspect-square w-full rounded-md"
          iconSize={Math.max(20, Math.round(cellW / 5))}
        />
        {badges.length ? (
          <div className="pointer-events-none absolute left-2 top-2 flex gap-1">
            {badges.map((b) => (
              <span
                key={b}
                className="rounded bg-black/60 px-1 py-0.5 text-[9px] font-semibold tracking-wide text-white"
              >
                {b}
              </span>
            ))}
          </div>
        ) : null}
        {e.duration_ms ? (
          <span className="pointer-events-none absolute bottom-9 right-2 rounded bg-black/70 px-1 py-0.5 text-[10px] tabular-nums text-white">
            {formatDuration(e.duration_ms)}
          </span>
        ) : null}
        <div className="mt-1 flex items-center gap-1 px-0.5 text-[11px]">
          <EntryIcon entry={e} size={12} className="shrink-0" />
          <span className="min-w-0 flex-1 truncate">{e.name}</span>
        </div>
        <div className="px-0.5 text-[10px] text-zinc-500">
          {e.is_dir
            ? stats && !stats.pending
              ? `${formatBytes(stats.size)} · ${stats.files.toLocaleString()} files`
              : 'Folder'
            : formatBytes(e.size)}
        </div>
      </div>
    );
  };

  const renderListRow = (e: Entry, rowIdx: number) => {
    const isSel = selected.has(e.path);
    const isFocus = pane?.focus === e.path;
    const isDrop = dropTarget === e.path;
    const stats = e.is_dir ? folderStats[e.path] : undefined;
    return (
      <div
        key={e.path}
        data-path={e.path}
        {...dragProps(e)}
        onClick={(ev) => onItemClick(e, ev)}
        onDoubleClick={() => onItemDoubleClick(e)}
        onAuxClick={(ev) => {
          if (ev.button === 1) {
            ev.preventDefault();
            onItemAuxClick(e);
          }
        }}
        onContextMenu={(ev) => onItemContextMenu(e, ev)}
        style={{ height: LIST_ROW }}
        className={`grid grid-cols-[minmax(0,1fr)_100px_150px_150px_170px] items-center gap-2 border-b border-zinc-200/60 px-2 text-xs dark:border-zinc-800/60 ${
          isSel
            ? 'bg-sky-500/15'
            : 'hover:bg-zinc-200/50 dark:hover:bg-zinc-800/50'
        } ${isFocus ? 'outline outline-1 outline-sky-400/60' : ''} ${
          isDrop ? 'bg-sky-500/25 ring-1 ring-inset ring-sky-400' : ''
        }`}
      >
        <div className="flex min-w-0 items-center gap-2">
          <Thumb
            entry={e}
            size="sm"
            priority={thumbPriority(rowIdx)}
            folderPriority="high"
            scrub={false}
            className="h-6 w-6 shrink-0 rounded"
            iconSize={14}
          />
          <span className="truncate">{e.name}</span>
          {e.live ? (
            <span className="rounded bg-amber-500/20 px-1 text-[9px] font-semibold text-amber-500">LIVE</span>
          ) : null}
        </div>
        <div className="tabular-nums text-zinc-500">
          {e.is_dir
            ? stats && !stats.pending
              ? formatBytes(stats.size)
              : '—'
            : formatBytes(e.size)}
        </div>
        <div className="truncate text-zinc-500">{kindLabel(e)}</div>
        <div className="truncate tabular-nums text-zinc-500">
          {e.width && e.height ? `${e.width}×${e.height}` : ''}
          {e.width && e.height && e.duration_ms ? ' · ' : ''}
          {e.duration_ms ? formatDuration(e.duration_ms) : ''}
          {!e.width && !e.duration_ms ? '—' : ''}
        </div>
        <div className="truncate tabular-nums text-zinc-500">{formatDate(e.mtime)}</div>
      </div>
    );
  };

  const renderRow = (rowIndex: number, start: number, size: number) => {
    const style: React.CSSProperties = {
      position: 'absolute',
      top: 0,
      left: 0,
      width: '100%',
      height: size,
      transform: `translateY(${start + TOP_PAD}px)`,
    };
    if (view === 'grid') {
      const slice = entries.slice(rowIndex * cols, rowIndex * cols + cols);
      return (
        <div key={rowIndex} style={style} className="flex gap-2 px-2">
          {slice.map((e) => renderTile(e, rowIndex, { width: cell }, cell))}
        </div>
      );
    }
    if (view === 'gallery') {
      const row = galleryRows[rowIndex];
      if (!row) return null;
      return (
        <div key={rowIndex} style={style} className="flex gap-2 px-2">
          {row.items.map((it) =>
            renderTile(
              it.entry,
              rowIndex,
              { width: Math.max(24, Math.round(it.aspect * row.height)), height: row.height },
            ),
          )}
        </div>
      );
    }
    const e = entries[rowIndex];
    return e ? (
      <div key={rowIndex} style={style}>
        {renderListRow(e, rowIndex)}
      </div>
    ) : null;
  };

  if (!pane) return null;

  const selectedEntries = selectionPaths.map((p) => byPath.get(p)).filter((e): e is Entry => !!e);

  return (
    <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      {view === 'list' ? (
        <div
          style={{ height: LIST_HEAD }}
          className="grid shrink-0 grid-cols-[minmax(0,1fr)_100px_150px_150px_170px] items-center gap-2 border-b border-zinc-200 px-2 text-[10px] font-semibold uppercase tracking-wider text-zinc-500 dark:border-zinc-800"
        >
          <button type="button" className="text-left hover:text-zinc-800 dark:hover:text-zinc-200" onClick={() => useWorkspace.getState().setSort(tabId, paneIdx, 'name')}>
            Name
          </button>
          <button type="button" className="text-left hover:text-zinc-800 dark:hover:text-zinc-200" onClick={() => useWorkspace.getState().setSort(tabId, paneIdx, 'size')}>
            Size
          </button>
          <button type="button" className="text-left hover:text-zinc-800 dark:hover:text-zinc-200" onClick={() => useWorkspace.getState().setSort(tabId, paneIdx, 'type')}>
            Type
          </button>
          <button type="button" className="text-left hover:text-zinc-800 dark:hover:text-zinc-200" onClick={() => useWorkspace.getState().setSort(tabId, paneIdx, 'duration')}>
            Dimensions
          </button>
          <button type="button" className="text-left hover:text-zinc-800 dark:hover:text-zinc-200" onClick={() => useWorkspace.getState().setSort(tabId, paneIdx, 'mtime')}>
            Modified
          </button>
        </div>
      ) : null}

      <div
        ref={parentRef}
        tabIndex={0}
        onScroll={onScroll}
        onMouseDown={onMouseDown}
        onKeyDown={onKeyDown}
        className="relative min-h-0 flex-1 overflow-y-auto outline-none"
      >
        {pane.error ? (
          <div className="flex h-full items-center justify-center p-8 text-sm text-rose-500">{pane.error}</div>
        ) : pane.loading && entries.length === 0 ? (
          <div className="flex h-full items-center justify-center gap-2 text-sm text-zinc-500">
            <Loader2 size={16} className="animate-spin" /> Loading…
          </div>
        ) : entries.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 p-8 text-sm text-zinc-500">
            <FolderOpen size={56} className="opacity-25" />
            <span>
              {pane.nameFilter || pane.filter !== 'all' ? 'Nothing matches the current filter' : 'This folder is empty'}
            </span>
          </div>
        ) : (
          <div
            style={{
              height: virtualizer.getTotalSize() + TOP_PAD + (view === 'list' ? 8 : 0),
              width: '100%',
              position: 'relative',
            }}
          >
            {virtualRows.map((v) => renderRow(v.index, v.start, v.size))}
          </div>
        )}
      </div>

      {band ? (
        <div
          className="pointer-events-none fixed z-30 border border-sky-400 bg-sky-400/15"
          style={{
            left: Math.min(band.x0, band.x1),
            top: Math.min(band.y0, band.y1),
            width: Math.abs(band.x1 - band.x0),
            height: Math.abs(band.y1 - band.y0),
          }}
        />
      ) : null}

      <div className="flex h-6 shrink-0 items-center justify-between border-t border-zinc-200 px-2 text-[11px] text-zinc-500 dark:border-zinc-800">
        <span>
          {entries.length.toLocaleString()} {entries.length === 1 ? 'item' : 'items'}
          {pane.meta ? ` · ${formatBytes(pane.meta.total_size)}` : ''}
          {pane.meta?.truncated ? ' · truncated' : ''}
        </span>
        <span className="flex items-center gap-2">
          {pane.loading ? <Loader2 size={11} className="animate-spin" /> : null}
          {pane.meta ? (
            <span title="Server-side listing time">
              {pane.meta.generated_ms} ms{pane.meta.cached ? ' · cached' : ''}
            </span>
          ) : null}
        </span>
      </div>

      {selectedEntries.length > 0 || clipboard ? (
        <div className="pointer-events-none absolute bottom-10 left-0 right-0 z-20 flex justify-center">
          <div className="pointer-events-auto flex items-center gap-1 rounded-full border border-zinc-300 bg-white/95 px-3 py-1.5 text-xs shadow-xl backdrop-blur dark:border-zinc-700 dark:bg-zinc-900/95">
            {selectedEntries.length > 0 ? (
              <>
                <span className="px-1 font-medium">{selectedEntries.length} selected</span>
                {readOnly ? null : (
                  <>
                    <button
                      type="button"
                      onClick={() => startTransfer(selectedEntries, 'copy')}
                      className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                      title="Copy the selection into another folder"
                    >
                      <FolderInput size={13} /> Copy to…
                    </button>
                    <button
                      type="button"
                      onClick={() => startTransfer(selectedEntries, 'move')}
                      className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                      title="Move the selection into another folder"
                    >
                      <MoveRight size={13} /> Move to…
                    </button>
                    <button
                      type="button"
                      onClick={() => cutEntries(selectionPaths)}
                      className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                      title="Cut the selection (Ctrl+X)"
                    >
                      <Scissors size={13} /> Cut
                    </button>
                    <button
                      type="button"
                      onClick={() => startCrypto('encrypt', selectedEntries)}
                      className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                      title="Encrypt the selection with a password — the encrypted copy stays on this device"
                    >
                      <Lock size={13} /> Encrypt…
                    </button>
                    {selectedEntries.some((e) => e.name.endsWith('.age')) ? (
                      <button
                        type="button"
                        onClick={() =>
                          startCrypto(
                            'decrypt',
                            selectedEntries.filter((e) => e.name.endsWith('.age')),
                          )
                        }
                        className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                        title="Decrypt the selection with its password"
                      >
                        <Unlock size={13} /> Decrypt…
                      </button>
                    ) : null}
                    <button
                      type="button"
                      onClick={() =>
                        startDelete(
                          selectedEntries.map((e) => ({ path: e.path, name: e.name, is_dir: e.is_dir })),
                        )
                      }
                      className="flex items-center gap-1 rounded-full px-2 py-1 text-rose-600 hover:bg-rose-50 dark:text-rose-400 dark:hover:bg-rose-950/40"
                      title="Delete the selection from the disk (Del)"
                    >
                      <Trash2 size={13} /> Delete
                    </button>
                  </>
                )}
                <button
              type="button"
              onClick={() => {
                void downloadArchive(
                  selectedEntries.map((e) => e.path),
                  'zip',
                ).catch((err: unknown) => toast(String(err), 'error'));
              }}
              className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
              title="Download as streaming ZIP"
            >
              <Download size={13} /> ZIP
            </button>
            <button
              type="button"
              onClick={() => {
                void downloadArchive(
                  selectedEntries.map((e) => e.path),
                  'tar',
                ).catch((err: unknown) => toast(String(err), 'error'));
              }}
              className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
              title="Download as streaming TAR"
            >
              <Download size={13} /> TAR
            </button>
            <button
              type="button"
              onClick={() => {
                for (const e of selectedEntries.slice(0, 24)) {
                  openEntry(e, { newTab: true, background: true, items: entries });
                }
                toast(`Opened ${Math.min(24, selectedEntries.length)} tabs`);
              }}
              className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
              title="Open selected in new tabs"
            >
              <ExternalLink size={13} /> Tabs
            </button>
            <button
              type="button"
              onClick={() => {
                void copyText(selectedEntries.map((e) => e.path).join('\n')).then((ok) =>
                  toast(ok ? 'Paths copied' : 'Copy failed', ok ? 'info' : 'error'),
                );
              }}
              className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
            >
              <Copy size={13} /> Paths
            </button>
            <button
              type="button"
              onClick={() => setInfoPanel({ entry: selectedEntries[0] })}
              className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
            >
              <Info size={13} /> Info
            </button>
            <button
              type="button"
              onClick={() => setSelection(tabId, paneIdx, [], null)}
              className="rounded-full p-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
              title="Clear selection (Esc)"
            >
              <X size={13} />
            </button>
              </>
            ) : null}
            {clipboard ? (
              <button
                type="button"
                onClick={() => void pasteInto(pane.path)}
                className="flex items-center gap-1 rounded-full px-2 py-1 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                title={`Paste ${clipboard.paths.length} entries into this folder (Ctrl+V)`}
              >
                <ClipboardPaste size={13} /> Paste {clipboard.paths.length}
              </button>
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
};
