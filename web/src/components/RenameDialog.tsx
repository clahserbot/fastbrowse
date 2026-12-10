import React, { useEffect, useRef, useState } from 'react';
import { useWorkspace } from '../store/workspace';

/**
 * Rename dialog: the name of the entry is edited in place, the extension is
 * kept when the user only replaces the stem.
 */
export const RenameDialog: React.FC = () => {
  const target = useWorkspace((s) => s.renameTarget);
  const cancel = useWorkspace((s) => s.cancelRename);
  const commit = useWorkspace((s) => s.commitRename);
  const [name, setName] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!target) return;
    setName(target.name);
    const timer = window.setTimeout(() => {
      const el = inputRef.current;
      if (!el) return;
      el.focus();
      // Select the stem only: typing replaces the name and keeps the suffix.
      const dot = target.name.lastIndexOf('.');
      el.setSelectionRange(0, dot > 0 ? dot : target.name.length);
    }, 0);
    return () => window.clearTimeout(timer);
  }, [target]);

  if (!target) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) cancel();
      }}
    >
      <form
        className="w-[min(520px,92vw)] overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-700 dark:bg-zinc-900"
        onSubmit={(e) => {
          e.preventDefault();
          void commit(name);
        }}
      >
        <div className="border-b border-zinc-200 px-4 py-3 text-sm font-medium dark:border-zinc-800">
          Rename {target.is_dir ? 'folder' : 'file'}
        </div>
        <div className="px-4 py-3">
          <div className="mb-1 truncate text-[11px] text-zinc-500" title={target.path}>
            {target.path}
          </div>
          <input
            ref={inputRef}
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                cancel();
              }
            }}
            spellCheck={false}
            autoComplete="off"
            className="w-full rounded-md border border-zinc-300 bg-white px-2 py-1.5 text-sm outline-none focus:border-sky-500 dark:border-zinc-700 dark:bg-zinc-800"
          />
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
            type="submit"
            disabled={!name.trim()}
            className="rounded-md bg-sky-500 px-3 py-1.5 text-xs font-medium text-white disabled:opacity-40"
          >
            Rename
          </button>
        </div>
      </form>
    </div>
  );
};
