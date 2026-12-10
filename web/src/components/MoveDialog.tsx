import React, { useEffect, useRef, useState } from 'react';
import { ChevronRight, Folder, Loader2, MoveRight } from 'lucide-react';
import type { Entry } from '../types';
import { api } from '../lib/api';
import { dirname } from '../lib/format';
import { useWorkspace } from '../store/workspace';

/**
 * Move dialog: pick the destination folder for the selected entries. The
 * folder list is browsed like a file manager, and the path can also be typed
 * to reach a folder that is not in the list.
 */
export const MoveDialog: React.FC = () => {
  const targets = useWorkspace((s) => s.moveTarget);
  const cancel = useWorkspace((s) => s.cancelMove);
  const commit = useWorkspace((s) => s.commitMove);
  const [dest, setDest] = useState('');
  const [folders, setFolders] = useState<Entry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!targets || targets.length === 0) return;
    setDest(dirname(targets[0].path));
    setError(null);
  }, [targets]);

  useEffect(() => {
    if (!targets || targets.length === 0) return;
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
  }, [dest, targets]);

  if (!targets || targets.length === 0) return null;

  const names = targets.map((t) => t.name);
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
        <div className="border-b border-zinc-200 px-4 py-3 text-sm font-medium dark:border-zinc-800">
          Move <span className="text-zinc-500">{label}</span> to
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
                void commit(dest);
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
            onClick={() => void commit(dest)}
            className="flex items-center gap-1.5 rounded-md bg-sky-500 px-3 py-1.5 text-xs font-medium text-white disabled:opacity-40"
          >
            <MoveRight size={13} /> Move here
          </button>
        </div>
      </div>
    </div>
  );
};
