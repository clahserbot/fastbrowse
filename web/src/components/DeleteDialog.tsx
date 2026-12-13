import React, { useState } from 'react';
import { Folder, FileText, ShieldAlert, Trash2 } from 'lucide-react';
import { dirname } from '../lib/format';
import { useWorkspace } from '../store/workspace';

/**
 * Delete confirmation: the entries are removed from the disk for good, so the
 * dialog spells out what is going to happen before it happens.
 */
export const DeleteDialog: React.FC = () => {
  const target = useWorkspace((s) => s.deleteTarget);
  const cancel = useWorkspace((s) => s.cancelDelete);
  const commit = useWorkspace((s) => s.commitDelete);
  const [busy, setBusy] = useState(false);

  if (!target) return null;
  const dirs = target.filter((t) => t.is_dir).length;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) cancel();
      }}
    >
      <div className="w-[min(560px,92vw)] overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-700 dark:bg-zinc-900">
        <div className="flex items-center gap-2 border-b border-zinc-200 px-4 py-3 text-sm font-medium dark:border-zinc-800">
          <Trash2 size={15} className="text-rose-500" />
          Delete {target.length === 1 ? '1 entry' : `${target.length} entries`}?
        </div>

        <div className="px-4 py-3">
          <div className="flex items-start gap-2 rounded-md border border-rose-200 bg-rose-50 px-3 py-2 text-xs text-rose-700 dark:border-rose-900 dark:bg-rose-950/40 dark:text-rose-300">
            <ShieldAlert size={14} className="mt-0.5 shrink-0" />
            <span>
              The files are removed from the disk right away — there is no trash and no undo.
              {dirs ? ' Everything inside a deleted folder is deleted as well.' : ''}
            </span>
          </div>

          <ul className="mt-3 max-h-56 space-y-1 overflow-y-auto text-xs">
            {target.map((t) => (
              <li key={t.path} className="flex items-center gap-2">
                {t.is_dir ? (
                  <Folder size={13} className="shrink-0 text-sky-500" />
                ) : (
                  <FileText size={13} className="shrink-0 text-zinc-400" />
                )}
                <span className="shrink-0 font-medium">{t.name}</span>
                <span className="min-w-0 flex-1 truncate text-zinc-500" title={t.path}>
                  {dirname(t.path) || '/'}
                </span>
              </li>
            ))}
          </ul>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-zinc-200 px-4 py-2.5 dark:border-zinc-800">
          <button
            type="button"
            onClick={cancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-xs text-zinc-600 hover:bg-zinc-100 disabled:opacity-40 dark:text-zinc-300 dark:hover:bg-zinc-800"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              void commit().finally(() => setBusy(false));
            }}
            className="flex items-center gap-1.5 rounded-md bg-rose-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-rose-600 disabled:opacity-40"
          >
            <Trash2 size={13} />
            {busy ? 'Deleting…' : 'Delete permanently'}
          </button>
        </div>
      </div>
    </div>
  );
};
