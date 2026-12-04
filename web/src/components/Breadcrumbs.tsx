import React, { useCallback, useEffect, useRef, useState } from 'react';
import { ChevronRight, Home, Loader2 } from 'lucide-react';
import type { TreeNode } from '../types';
import { api } from '../lib/api';
import { basename, segments } from '../lib/format';
import { useWorkspace } from '../store/workspace';

interface Props {
  tabId: string;
  paneIdx: number;
  path: string;
}

export const Breadcrumbs: React.FC<Props> = ({ tabId, paneIdx, path }) => {
  const navigate = useWorkspace((s) => s.navigate);
  const newTab = useWorkspace((s) => s.newTab);
  const [openFor, setOpenFor] = useState<string | null>(null);
  const [siblings, setSiblings] = useState<TreeNode[] | null>(null);
  const [busy, setBusy] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const segs = segments(path);

  const openSiblings = useCallback(async (parentPath: string) => {
    setOpenFor(parentPath);
    setBusy(true);
    setSiblings(null);
    try {
      const res = await api.tree(parentPath);
      setSiblings(res.children);
    } catch {
      setSiblings([]);
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    if (!openFor) return;
    const onDown = (e: MouseEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpenFor(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpenFor(null);
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [openFor]);

  const go = (target: string, e: React.MouseEvent) => {
    if (e.metaKey || e.ctrlKey || e.button === 1) {
      e.preventDefault();
      newTab(target);
    } else {
      navigate(tabId, paneIdx, target);
    }
  };

  const items: { label: string; path: string; parent: string }[] = [
    { label: 'Root', path: '', parent: '' },
    ...segs.map((seg, i) => ({
      label: seg,
      path: segs.slice(0, i + 1).join('/'),
      parent: segs.slice(0, i).join('/'),
    })),
  ];

  return (
    <div ref={rootRef} className="relative flex min-w-0 items-center gap-0.5 text-xs">
      {items.map((item, i) => {
        const isLast = i === items.length - 1;
        const menuOpen = openFor === item.path;
        return (
          <React.Fragment key={item.path || '__root__'}>
            {i > 0 ? <ChevronRight size={12} className="shrink-0 text-zinc-400" /> : null}
            <div className="flex min-w-0 items-center">
              <button
                type="button"
                onClick={(e) => go(item.path, e)}
                onAuxClick={(e) => {
                  if (e.button === 1) go(item.path, e);
                }}
                className={`flex min-w-0 items-center gap-1 rounded px-1.5 py-1 hover:bg-zinc-200/70 dark:hover:bg-zinc-800 ${
                  isLast ? 'font-medium text-zinc-900 dark:text-zinc-100' : 'text-zinc-500 dark:text-zinc-400'
                }`}
                title={item.path || '/'}
              >
                {i === 0 ? <Home size={13} className="shrink-0" /> : null}
                <span className="max-w-[180px] truncate">{item.label}</span>
              </button>
              <button
                type="button"
                aria-label={`Sibling folders of ${item.label}`}
                title="Show sibling folders"
                onClick={() => (menuOpen ? setOpenFor(null) : void openSiblings(item.path))}
                className={`rounded p-0.5 text-zinc-400 hover:bg-zinc-200/70 hover:text-zinc-700 dark:hover:bg-zinc-800 dark:hover:text-zinc-200 ${
                  menuOpen ? 'bg-zinc-200 dark:bg-zinc-800' : ''
                }`}
              >
                <ChevronRight size={11} className="rotate-90" />
              </button>
            </div>

            {menuOpen ? (
              <div className="absolute top-full z-40 mt-1 max-h-80 w-64 overflow-y-auto rounded-lg border border-zinc-200 bg-white p-1 shadow-xl dark:border-zinc-700 dark:bg-zinc-900">
                <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
                  Inside “{item.label}”
                </div>
                {busy ? (
                  <div className="flex items-center gap-2 px-2 py-2 text-xs text-zinc-500">
                    <Loader2 size={13} className="animate-spin" /> Loading…
                  </div>
                ) : siblings && siblings.length > 0 ? (
                  siblings.map((s) => (
                    <button
                      key={s.path}
                      type="button"
                      onClick={(e) => {
                        setOpenFor(null);
                        go(s.path, e);
                      }}
                      className="flex w-full items-center gap-2 rounded px-2 py-1 text-left text-xs hover:bg-zinc-100 dark:hover:bg-zinc-800"
                    >
                      <span className="truncate">{s.name}</span>
                    </button>
                  ))
                ) : (
                  <div className="px-2 py-2 text-xs text-zinc-500">No subfolders</div>
                )}
                {item.parent !== item.path ? (
                  <button
                    type="button"
                    onClick={(e) => {
                      setOpenFor(null);
                      go(item.parent, e);
                    }}
                    className="mt-1 flex w-full items-center gap-2 rounded border-t border-zinc-200 px-2 py-1 text-left text-xs text-zinc-500 hover:bg-zinc-100 dark:border-zinc-800 dark:hover:bg-zinc-800"
                  >
                    ↑ {basename(item.parent) || 'Root'}
                  </button>
                ) : null}
              </div>
            ) : null}
          </React.Fragment>
        );
      })}
    </div>
  );
};
