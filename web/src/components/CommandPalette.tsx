import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { CornerDownLeft, Folder, Loader2, Search } from 'lucide-react';
import type { Entry, MediaKind, SearchHit } from '../types';
import { api } from '../lib/api';
import { formatBytes } from '../lib/format';
import { useWorkspace } from '../store/workspace';
import { EntryIcon } from './Icon';

type Scope = 'all' | 'folder';
type TypeFilter = 'all' | 'image' | 'video' | 'audio' | 'doc';

const TYPES: { id: TypeFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'image', label: 'Photos' },
  { id: 'video', label: 'Videos' },
  { id: 'audio', label: 'Audio' },
  { id: 'doc', label: 'Docs' },
];

function kindToType(k: MediaKind): TypeFilter | null {
  if (k === 'image' || k === 'heic' || k === 'raw') return 'image';
  if (k === 'video') return 'video';
  if (k === 'audio') return 'audio';
  if (k === 'pdf' || k === 'markdown' || k === 'text' || k === 'code') return 'doc';
  return null;
}

export const CommandPalette: React.FC = () => {
  const open = useWorkspace((s) => s.paletteOpen);
  const setPalette = useWorkspace((s) => s.setPalette);
  const openEntry = useWorkspace((s) => s.openEntry);
  const tabs = useWorkspace((s) => s.tabs);
  const activeId = useWorkspace((s) => s.activeId);
  const navigate = useWorkspace((s) => s.navigate);

  const [query, setQuery] = useState('');
  const [scope, setScope] = useState<Scope>('all');
  const [type, setType] = useState<TypeFilter>('all');
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [busy, setBusy] = useState(false);
  const [took, setTook] = useState<number | null>(null);
  const [index, setIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  const activeTab = tabs.find((t) => t.id === activeId);
  const pane = activeTab?.kind === 'folder' ? activeTab.panes[activeTab.activePane] : undefined;

  useEffect(() => {
    if (open) {
      setQuery('');
      setHits([]);
      setIndex(0);
      setTook(null);
      window.setTimeout(() => inputRef.current?.focus(), 0);
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const q = query.trim();
    if (!q) {
      setHits([]);
      setTook(null);
      return;
    }
    const ctrl = new AbortController();
    setBusy(true);
    const timer = window.setTimeout(() => {
      void api
        .search(q, scope === 'folder' ? (pane?.path ?? '') : '', type, 60, ctrl.signal)
        .then((res) => {
          setHits(res.hits);
          setTook(res.took_ms);
          setIndex(0);
        })
        .catch(() => undefined)
        .finally(() => setBusy(false));
    }, 110);
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [open, query, scope, type, pane?.path]);

  useEffect(() => {
    const el = listRef.current?.querySelector<HTMLElement>(`[data-hit="${index}"]`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [index]);

  const openHit = useCallback(
    (entry: Entry, newTab: boolean) => {
      setPalette(false);
      if (entry.is_dir && !newTab && activeTab?.kind === 'folder') {
        navigate(activeTab.id, activeTab.activePane, entry.path);
        return;
      }
      openEntry(entry, { newTab });
    },
    [setPalette, activeTab, navigate, openEntry],
  );

  const results = useMemo(() => hits, [hits]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/50 pt-[12vh] backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setPalette(false);
      }}
    >
      <div
        className="w-[min(720px,92vw)] overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-700 dark:bg-zinc-900"
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault();
            setPalette(false);
          } else if (e.key === 'ArrowDown') {
            e.preventDefault();
            setIndex((i) => Math.min(results.length - 1, i + 1));
          } else if (e.key === 'ArrowUp') {
            e.preventDefault();
            setIndex((i) => Math.max(0, i - 1));
          } else if (e.key === 'Enter') {
            e.preventDefault();
            const hit = results[index];
            if (hit) openHit(hit.entry, e.metaKey || e.ctrlKey);
          } else if (e.key === 'Tab') {
            e.preventDefault();
            const order: Scope[] = ['all', 'folder'];
            setScope(order[(order.indexOf(scope) + 1) % order.length]);
          }
        }}
      >
        <div className="flex items-center gap-2 border-b border-zinc-200 px-3 py-2.5 dark:border-zinc-800">
          <Search size={16} className="text-zinc-400" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Jump to any folder or file…"
            className="w-full bg-transparent text-sm outline-none placeholder:text-zinc-400"
          />
          {busy ? <Loader2 size={14} className="animate-spin text-zinc-400" /> : null}
          <kbd className="rounded border border-zinc-300 px-1.5 py-0.5 text-[10px] text-zinc-500 dark:border-zinc-700">
            Esc
          </kbd>
        </div>

        <div className="flex items-center gap-1 border-b border-zinc-200 px-3 py-1.5 text-[11px] dark:border-zinc-800">
          <button
            type="button"
            onClick={() => setScope('all')}
            className={`rounded-full px-2 py-0.5 ${
              scope === 'all' ? 'bg-sky-500 text-white' : 'text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800'
            }`}
          >
            Entire library
          </button>
          <button
            type="button"
            disabled={!pane}
            onClick={() => setScope('folder')}
            className={`rounded-full px-2 py-0.5 ${
              scope === 'folder' ? 'bg-sky-500 text-white' : 'text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800'
            } disabled:opacity-40`}
          >
            This folder
          </button>
          <div className="mx-1 h-3 w-px bg-zinc-300 dark:bg-zinc-700" />
          {TYPES.map((t) => (
            <button
              key={t.id}
              type="button"
              onClick={() => setType(t.id)}
              className={`rounded-full px-2 py-0.5 ${
                type === t.id ? 'bg-zinc-800 text-white dark:bg-zinc-200 dark:text-zinc-900' : 'text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800'
              }`}
            >
              {t.label}
            </button>
          ))}
          {took !== null ? <span className="ml-auto text-zinc-400">{took} ms</span> : null}
        </div>

        <div ref={listRef} className="max-h-[52vh] overflow-y-auto p-1">
          {results.length === 0 ? (
            <div className="px-3 py-8 text-center text-xs text-zinc-500">
              {query.trim() ? 'No matches' : 'Type to search the indexed library'}
            </div>
          ) : (
            results.map((hit, i) => {
              const e = hit.entry;
              const t = kindToType(e.kind);
              return (
                <div
                  key={e.path}
                  data-hit={i}
                  onMouseEnter={() => setIndex(i)}
                  onClick={(ev) => openHit(e, ev.metaKey || ev.ctrlKey)}
                  onAuxClick={(ev) => {
                    if (ev.button === 1) openHit(e, true);
                  }}
                  className={`flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-xs ${
                    i === index ? 'bg-sky-500/15 text-sky-700 dark:text-sky-300' : ''
                  }`}
                >
                  {e.is_dir ? <Folder size={15} className="shrink-0 text-sky-400" /> : <EntryIcon entry={e} size={15} />}
                  <span className="min-w-0 flex-1 truncate">
                    <span className="font-medium">{e.name}</span>
                    <span className="ml-2 text-[11px] text-zinc-500">{e.parent || '/'}</span>
                  </span>
                  {t ? <span className="rounded bg-zinc-200 px-1 text-[9px] uppercase text-zinc-500 dark:bg-zinc-800">{t}</span> : null}
                  {e.is_dir ? null : <span className="tabular-nums text-[11px] text-zinc-400">{formatBytes(e.size)}</span>}
                </div>
              );
            })
          )}
        </div>

        <div className="flex items-center gap-3 border-t border-zinc-200 px-3 py-1.5 text-[10px] text-zinc-500 dark:border-zinc-800">
          <span className="flex items-center gap-1">
            <CornerDownLeft size={11} /> open
          </span>
          <span>Ctrl/Cmd+Enter → new tab</span>
          <span>Tab → scope</span>
          <span className="ml-auto">Ctrl/Cmd+K</span>
        </div>
      </div>
    </div>
  );
};
