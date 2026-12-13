import React, { useCallback, useEffect, useRef, useState } from 'react';
import { CopyCheck, Loader2, RefreshCw, Trash2, X } from 'lucide-react';
import type { DuplicateFile, DuplicateGroup, DuplicateResponse, Entry } from '../types';
import { api } from '../lib/api';
import { dirname, formatBytes, formatDate } from '../lib/format';
import { useWorkspace } from '../store/workspace';
import { Thumb } from './Thumb';

/**
 * Duplicate finder: lists the groups of byte-identical files below a folder
 * (images by default). Every copy can be deleted on its own, a whole group can
 * be deleted at once, or all but one copy can be dropped in one go.
 */
export const DuplicatesDialog: React.FC = () => {
  const open = useWorkspace((s) => s.duplicatesOpen);
  const close = useWorkspace((s) => s.closeDuplicates);
  const readOnly = useWorkspace((s) => s.readOnly);
  const startDelete = useWorkspace((s) => s.startDelete);
  const deleteTarget = useWorkspace((s) => s.deleteTarget);
  const scopePath = useWorkspace((s) => {
    const tab = s.tabs.find((t) => t.id === s.activeId);
    if (!tab || tab.kind !== 'folder') return '';
    return tab.panes[tab.activePane]?.path ?? '';
  });

  const [scope, setScope] = useState<'folder' | 'library'>('folder');
  const [kind, setKind] = useState<'image' | 'all'>('image');
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<DuplicateResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The hashes of the groups the user ticked. */
  const [picked, setPicked] = useState<Set<string>>(new Set());

  const path = scope === 'library' ? '' : scopePath;

  const scan = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await api.duplicates(path, kind);
      setResult(res);
      setPicked(new Set());
    } catch (e) {
      setError(e instanceof Error ? e.message : 'the scan failed');
    } finally {
      setLoading(false);
    }
  }, [path, kind]);

  useEffect(() => {
    if (open) void scan();
  }, [open, scan]);

  // A deletion that ran while the panel was open changes the result.
  const deleting = useRef(false);
  useEffect(() => {
    if (deleteTarget) {
      deleting.current = true;
      return;
    }
    if (deleting.current) {
      deleting.current = false;
      void scan();
    }
  }, [deleteTarget, scan]);

  if (!open) return null;

  const toggle = (hash: string) =>
    setPicked((cur) => {
      const next = new Set(cur);
      if (next.has(hash)) next.delete(hash);
      else next.add(hash);
      return next;
    });

  const asTarget = (f: DuplicateFile) => ({ path: f.path, name: f.name, is_dir: false });
  const asEntry = (f: DuplicateFile): Entry => ({
    name: f.name,
    path: f.path,
    parent: dirname(f.path),
    is_dir: false,
    size: f.size,
    mtime: f.mtime,
    mtime_ns: f.mtime_ns,
    kind: f.kind,
    ver: f.ver,
  });

  const pickedGroups = (result?.groups ?? []).filter((g) => picked.has(g.hash));
  const pickedFiles = pickedGroups.flatMap((g) => g.files);

  const groupRow = (g: DuplicateGroup) => (
    <div
      key={g.hash}
      className="rounded-lg border border-zinc-200 bg-white p-2.5 dark:border-zinc-800 dark:bg-zinc-900/60"
    >
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <input
          type="checkbox"
          checked={picked.has(g.hash)}
          onChange={() => toggle(g.hash)}
          title="Select this group"
          className="h-3.5 w-3.5 accent-sky-500"
        />
        <CopyCheck size={13} className="text-sky-500" />
        <span className="font-medium">
          {g.count} identical copies
        </span>
        <span className="text-zinc-500">{formatBytes(g.size)} each</span>
        <span className="text-amber-600 dark:text-amber-400">wastes {formatBytes(g.wasted)}</span>
        <span className="truncate font-mono text-[10px] text-zinc-400" title={g.hash}>
          {g.hash.slice(0, 12)}
        </span>
        <span className="ml-auto flex items-center gap-1">
          {readOnly ? null : (
            <>
              <button
                type="button"
                onClick={() => startDelete(g.files.slice(1).map(asTarget))}
                className="flex items-center gap-1 rounded-md px-2 py-1 text-[11px] text-zinc-600 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
                title="Keep the first copy and delete the others"
              >
                <Trash2 size={12} /> Keep one
              </button>
              <button
                type="button"
                onClick={() => startDelete(g.files.map(asTarget))}
                className="flex items-center gap-1 rounded-md px-2 py-1 text-[11px] text-rose-600 hover:bg-rose-50 dark:text-rose-400 dark:hover:bg-rose-950/40"
                title="Delete every copy of this group"
              >
                <Trash2 size={12} /> Delete group
              </button>
            </>
          )}
        </span>
      </div>

      <div className="mt-2 flex flex-wrap gap-2">
        {g.files.map((f) => (
          <div key={f.path} className="w-36 shrink-0">
            <div className="group relative">
              <Thumb
                entry={asEntry(f)}
                size="md"
                scrub={false}
                className="aspect-square w-full rounded-md bg-zinc-100 dark:bg-zinc-800"
                iconSize={22}
              />
              {readOnly ? null : (
                <button
                  type="button"
                  onClick={() => startDelete([asTarget(f)])}
                  title={`Delete ${f.name}`}
                  className="absolute right-1 top-1 rounded bg-black/60 p-1 text-white opacity-0 transition-opacity hover:bg-rose-600 group-hover:opacity-100"
                >
                  <Trash2 size={12} />
                </button>
              )}
            </div>
            <div className="mt-1 truncate text-[11px]" title={f.path}>
              {f.name}
            </div>
            <div className="truncate text-[10px] text-zinc-500" title={dirname(f.path)}>
              {dirname(f.path) || '/'}
            </div>
            <div className="text-[10px] text-zinc-400">{formatDate(f.mtime)}</div>
          </div>
        ))}
      </div>
    </div>
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div className="flex h-[min(760px,92vh)] w-[min(980px,95vw)] flex-col overflow-hidden rounded-xl border border-zinc-200 bg-zinc-50 shadow-2xl dark:border-zinc-700 dark:bg-zinc-900">
        <div className="flex shrink-0 items-center gap-2 border-b border-zinc-200 bg-white px-4 py-3 dark:border-zinc-800 dark:bg-zinc-900">
          <CopyCheck size={15} className="text-sky-500" />
          <span className="text-sm font-medium">Duplicate finder</span>
          <span className="text-[11px] text-zinc-500">
            {scope === 'library' ? 'the whole library' : scopePath || 'the root'}
          </span>
          <button
            type="button"
            onClick={() => void scan()}
            title="Scan again"
            className="ml-auto rounded p-1.5 text-zinc-500 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
          >
            <RefreshCw size={14} className={loading ? 'animate-spin' : ''} />
          </button>
          <button
            type="button"
            onClick={close}
            title="Close"
            className="rounded p-1.5 text-zinc-500 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
          >
            <X size={14} />
          </button>
        </div>

        <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-zinc-200 bg-white px-4 py-2 text-xs dark:border-zinc-800 dark:bg-zinc-900">
          <select
            value={scope}
            onChange={(e) => setScope(e.target.value as 'folder' | 'library')}
            className="h-7 rounded-md border border-zinc-300 bg-transparent px-1.5 outline-none dark:border-zinc-700"
          >
            <option value="folder" className="bg-white dark:bg-zinc-900">
              This folder
            </option>
            <option value="library" className="bg-white dark:bg-zinc-900">
              The whole library
            </option>
          </select>
          <select
            value={kind}
            onChange={(e) => setKind(e.target.value as 'image' | 'all')}
            className="h-7 rounded-md border border-zinc-300 bg-transparent px-1.5 outline-none dark:border-zinc-700"
          >
            <option value="image" className="bg-white dark:bg-zinc-900">
              Images
            </option>
            <option value="all" className="bg-white dark:bg-zinc-900">
              All files
            </option>
          </select>
          <button
            type="button"
            onClick={() => void scan()}
            className="flex h-7 items-center gap-1.5 rounded-md bg-sky-500 px-2.5 text-xs font-medium text-white hover:bg-sky-600"
          >
            {loading ? <Loader2 size={13} className="animate-spin" /> : <CopyCheck size={13} />} Scan
          </button>
          {result ? (
            <span className="text-zinc-500">
              {result.scanned.toLocaleString()} files scanned · {result.groups.length} groups ·{' '}
              {result.took_ms} ms
            </span>
          ) : null}
          {readOnly ? (
            <span className="ml-auto text-amber-600 dark:text-amber-400">
              read-only — deleting is disabled
            </span>
          ) : pickedFiles.length > 0 ? (
            <button
              type="button"
              onClick={() => startDelete(pickedFiles.map(asTarget))}
              className="ml-auto flex items-center gap-1.5 rounded-md bg-rose-500 px-2.5 py-1 text-xs font-medium text-white hover:bg-rose-600"
            >
              <Trash2 size={13} /> Delete {pickedFiles.length} files of {pickedGroups.length} groups
            </button>
          ) : null}
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-3">
          {error ? (
            <div className="p-4 text-sm text-rose-500">{error}</div>
          ) : loading && !result ? (
            <div className="flex items-center justify-center gap-2 p-8 text-sm text-zinc-500">
              <Loader2 size={16} className="animate-spin" /> Scanning…
            </div>
          ) : result && result.groups.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 p-8 text-sm text-zinc-500">
              <CopyCheck size={40} className="opacity-25" />
              <span>No duplicates found</span>
            </div>
          ) : (
            <div className="space-y-2">{result?.groups.map(groupRow)}</div>
          )}
        </div>
      </div>
    </div>
  );
};
