import React, { useEffect, useRef, useState } from 'react';
import { ChevronRight, Copy, Folder, Loader2, MoveRight } from 'lucide-react';
import type { Entry } from '../types';
import { api } from '../lib/api';
import { dirname } from '../lib/format';
import { useWorkspace, type TransferMode } from '../store/workspace';

/**
 * Transfer dialog: copy or move the selected entries into another folder. The
 * folder list is browsed like a file manager, and the path can also be typed
 * to reach a folder that is not in the list.
 */
export const TransferDialog: React.FC = () => {
  const target = useWorkspace((s) => s.transferTarget);
  const cancel = useWorkspace((s) => s.cancelTransfer);
  const commit = useWorkspace((s) => s.commitTransfer);
  const [dest, setDest] = useState('');
  const [mode, setMode] = useState<TransferMode>('move');
  const [folders, setFolders] = useState<Entry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!target || target.entries.length === 0) return;
    setDest(dirname(target.entries[0].path));
    setMode(target.mode);
    setError(null);
  }, [target]);

  useEffect(() => {
    if (!target || target.entries.length === 0) return;
    let cancelled = false;
    setLoading(true);
    void api
      .list(dest, 'name', 'asc', 'folder')
      .then((res) => {
        if (cancelled) return;
        setFolders(res.entries.filter((e) => e.is_dir));
        setError(null);
      })
      .catch((e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : 'folder not found');
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [dest, target]);

  if (!target || target.entries.length === 0) return null;

  const names = target.entries.map((t) => t.name);
  const label = names.length === 1 ? names[0] : `${names.length} entries`;
  const parent = dirname(dest);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) cancel();
      }}
    >
      <div className="w-[min(560px,92vw)] overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-700 dark:bg-zinc-900">
        <div className="flex items-center justify-between gap-3 border-b border-zinc-200 px-4 py-3 text-sm font-medium dark:border-zinc-800">
          <span className="min-w-0 truncate">
            {mode === 'copy' ? 'Copy' : 'Move'} <span className="text-zinc-500">{label}</span> to
          </span>
          <div className="flex shrink-0 items-center rounded-md bg-zinc-200/70 p-0.5 dark:bg-zinc-800">
            {(['copy', 'move'] as TransferMode[]).map((m) => (
              <button
                key={m}
                type="button"
                onClick={() => setMode(m)}
                className={`rounded px-2 py-0.5 text-xs capitalize ${
                  mode === m
                    ? 'bg-white text-sky-600 shadow-sm dark:bg-zinc-700 dark:text-sky-400'
                    : 'text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200'
                }`}
              >
                {m}
              </button>
            ))}
          </div>
        </div>

        <div className="border-b border-zinc-200 px-4 py-2 dark:border-zinc-800">
          <input
            value={dest}
            onChange={(e) => setDest(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                cancel();
              }
              if (e.key === 'Enter') {
                e.preventDefault();
                void commit(dest, mode);
              }
            }}
            spellCheck={false}
            autoComplete="off"
            placeholder="destination folder"
            className="w-full bg-transparent text-xs outline-none placeholder:text-zinc-400"
          />
        </div>

        <div ref={listRef} className="max-h-[45vh] overflow-y-auto p-1">
          {dest ? (
            <button
              type="button"
              onClick={() => setDest(parent)}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-xs text-zinc-600 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
            >
              <ChevronRight size={14} className="rotate-90 text-zinc-400" />
              <span className="truncate">..</span>
            </button>
          ) : null}
          {loading ? (
            <div className="flex items-center justify-center gap-2 py-6 text-xs text-zinc-500">
              <Loader2 size={14} className="animate-spin" /> loading folders…
            </div>
          ) : null}
          {error ? <div className="px-3 py-4 text-xs text-red-500">{error}</div> : null}
          {!loading && !error && folders.length === 0 ? (
            <div className="px-3 py-6 text-center text-xs text-zinc-500">No subfolders here</div>
          ) : null}
          {folders.map((f) => (
            <button
              key={f.path}
              type="button"
              onClick={() => setDest(f.path)}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-xs hover:bg-zinc-100 dark:hover:bg-zinc-800"
            >
              <Folder size={14} className="shrink-0 text-sky-400" />
              <span className="min-w-0 flex-1 truncate text-left">{f.name}</span>
            </button>
          ))}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-zinc-200 px-4 py-2.5 dark:border-zinc-800">
          <button
            type="button"
            onClick={cancel}
            className="rounded-md px-3 py-1.5 text-xs text-zinc-600 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={() => void commit(dest, mode)}
            className="flex items-center gap-1.5 rounded-md bg-sky-500 px-3 py-1.5 text-xs font-medium text-white disabled:opacity-40"
          >
            {mode === 'copy' ? <Copy size={13} /> : <MoveRight size={13} />}
            {mode === 'copy' ? 'Copy here' : 'Move here'}
          </button>
        </div>
      </div>
    </div>
  );
};
