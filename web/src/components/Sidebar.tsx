import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  Film,
  Folder,
  HardDrive,
  Image as ImageIcon,
  Layers,
  Loader2,
  Music,
  PanelLeftClose,
  FileText,
  Star,
  X,
} from 'lucide-react';
import type { ServerStats, TreeNode } from '../types';
import { api } from '../lib/api';
import { basename, formatBytes, naturalCmp } from '../lib/format';
import { hasDragPaths, readDragPaths } from '../lib/dnd';
import { useWorkspace, type MediaFilter } from '../store/workspace';

const FILTERS: { id: MediaFilter; label: string; icon: React.ReactNode }[] = [
  { id: 'all', label: 'All', icon: <Layers size={14} /> },
  { id: 'image', label: 'Photos', icon: <ImageIcon size={14} /> },
  { id: 'video', label: 'Videos', icon: <Film size={14} /> },
  { id: 'audio', label: 'Audio', icon: <Music size={14} /> },
  { id: 'doc', label: 'Docs', icon: <FileText size={14} /> },
];

interface Row {
  node: TreeNode;
  depth: number;
}

export const Sidebar: React.FC = () => {
  const open = useWorkspace((s) => s.sidebarOpen);
  const favorites = useWorkspace((s) => s.favorites);
  const toggleFavorite = useWorkspace((s) => s.toggleFavorite);
  const openPath = useWorkspace((s) => s.openPath);
  const tabs = useWorkspace((s) => s.tabs);
  const activeId = useWorkspace((s) => s.activeId);
  const navigate = useWorkspace((s) => s.navigate);
  const setFilter = useWorkspace((s) => s.setFilter);
  const indexProgress = useWorkspace((s) => s.indexProgress);
  const folderStats = useWorkspace((s) => s.folderStats);
  const toggleSidebar = useWorkspace((s) => s.toggleSidebar);
  const setIndexProgress = useWorkspace((s) => s.setIndexProgress);
  const movePaths = useWorkspace((s) => s.movePaths);
  const readOnly = useWorkspace((s) => s.readOnly);
  const [indexInfo, setIndexInfo] = useState<ServerStats['index'] | null>(null);

  // The index count is authoritative on the server. Polling (rather than
  // trusting a single SSE event) means a browser that opens after the scan
  // finished, or that lost its event stream, still sees the real numbers.
  useEffect(() => {
    if (!open) return;
    let alive = true;
    let timer: number | undefined;
    let polls = 0;
    const tick = () => {
      polls += 1;
      void api
        .stats()
        .then((st) => {
          if (!alive || !st?.index) return;
          setIndexInfo(st.index);
          setIndexProgress({
            indexed: st.index.indexed_this_run,
            total: st.index.indexed_this_run,
            done: st.index.complete,
          });
          if (!st.index.complete && polls < 400) timer = window.setTimeout(tick, 2000);
        })
        .catch(() => {
          if (alive && polls < 400) timer = window.setTimeout(tick, 5000);
        });
    };
    tick();
    return () => {
      alive = false;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [open, setIndexProgress]);

  const activeTab = tabs.find((t) => t.id === activeId);
  const activePane = activeTab?.kind === 'folder' ? activeTab.panes[activeTab.activePane] : undefined;
  const currentPath = activePane?.path ?? '';
  const currentFilter = activePane?.filter ?? 'all';

  const [children, setChildren] = useState<Record<string, TreeNode[]>>({});
  const [expanded, setExpanded] = useState<Record<string, boolean>>({ '': true });
  const [loading, setLoading] = useState<Record<string, boolean>>({});
  const [focusIdx, setFocusIdx] = useState(0);
  const [dropPath, setDropPath] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  const load = useCallback(async (path: string) => {
    setLoading((s) => ({ ...s, [path]: true }));
    try {
      const res = await api.tree(path);
      setChildren((s) => ({ ...s, [path]: res.children }));
    } catch {
      setChildren((s) => ({ ...s, [path]: [] }));
    } finally {
      setLoading((s) => ({ ...s, [path]: false }));
    }
  }, []);

  useEffect(() => {
    if (open && !children['']) void load('');
  }, [open, children, load]);

  const toggle = useCallback(
    (path: string) => {
      setExpanded((s) => ({ ...s, [path]: !s[path] }));
      if (!children[path]) void load(path);
    },
    [children, load],
  );

  const rows = useMemo(() => {
    const out: Row[] = [];
    const walk = (path: string, depth: number) => {
      const kids = children[path];
      if (!kids) return;
      for (const node of kids) {
        out.push({ node, depth });
        if (expanded[node.path]) walk(node.path, depth + 1);
      }
    };
    walk('', 0);
    return out;
  }, [children, expanded]);

  // Keep the focused row inside the viewport when moving with the keyboard.
  useEffect(() => {
    const el = listRef.current?.querySelector<HTMLElement>(`[data-tree-idx="${focusIdx}"]`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [focusIdx]);

  const openNode = useCallback(
    (path: string, newTab = false) => {
      if (newTab) openPath(path, { newTab: true });
      else if (activeTab && activeTab.kind === 'folder') navigate(activeTab.id, activeTab.activePane, path);
      else openPath(path, { newTab: true });
    },
    [activeTab, navigate, openPath],
  );

  const onKeyDown = (e: React.KeyboardEvent) => {
    const row = rows[focusIdx];
    if (!row) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setFocusIdx((i) => Math.min(rows.length - 1, i + 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setFocusIdx((i) => Math.max(0, i - 1));
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      if (row.node.has_children && !expanded[row.node.path]) toggle(row.node.path);
      else setFocusIdx((i) => Math.min(rows.length - 1, i + 1));
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      if (expanded[row.node.path]) toggle(row.node.path);
      else if (row.depth > 0) {
        const parentIdx = rows.findIndex((r) => r.node.path === row.node.path.split('/').slice(0, -1).join('/'));
        if (parentIdx >= 0) setFocusIdx(parentIdx);
      }
    } else if (e.key === 'Enter') {
      e.preventDefault();
      openNode(row.node.path);
    } else if (e.key === ' ') {
      e.preventDefault();
      if (row.node.has_children) toggle(row.node.path);
    }
  };

  if (!open) return null;

  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-zinc-200 bg-zinc-50/80 dark:border-zinc-800 dark:bg-zinc-900/50">
      <div className="flex shrink-0 items-center justify-between border-b border-zinc-200 px-3 py-1.5 dark:border-zinc-800">
        <span className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">Library</span>
        <button
          type="button"
          title="Collapse sidebar (Ctrl+\)"
          onClick={toggleSidebar}
          className="rounded p-1 text-zinc-500 hover:bg-zinc-200/70 hover:text-zinc-700 dark:text-zinc-400 dark:hover:bg-zinc-800 dark:hover:text-zinc-200"
        >
          <PanelLeftClose size={14} />
        </button>
      </div>
      <div className="flex-1 overflow-y-auto px-2 py-2">
        <div className="mb-3">
          <div className="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
            Favorites
          </div>
          <button
            type="button"
            onClick={() => openNode('')}
            className={`flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-xs hover:bg-zinc-200/70 dark:hover:bg-zinc-800 ${
              currentPath === '' ? 'bg-sky-500/10 text-sky-600 dark:text-sky-400' : ''
            }`}
          >
            <HardDrive size={14} className="shrink-0 text-sky-400" />
            <span className="truncate">Root</span>
          </button>
          {favorites.map((path) => (
            <div
              key={path}
              className={`group flex items-center gap-2 rounded-md px-2 py-1 text-xs hover:bg-zinc-200/70 dark:hover:bg-zinc-800 ${
                currentPath === path ? 'bg-sky-500/10 text-sky-600 dark:text-sky-400' : ''
              }`}
            >
              <button
                type="button"
                onClick={() => openNode(path)}
                className="flex min-w-0 flex-1 items-center gap-2 text-left"
                title={path}
              >
                <Star size={13} className="shrink-0 fill-amber-400 text-amber-400" />
                <span className="truncate">{basename(path) || path}</span>
              </button>
              <button
                type="button"
                title="Remove from favorites"
                onClick={() => toggleFavorite(path)}
                className="shrink-0 opacity-0 hover:text-rose-500 group-hover:opacity-100"
              >
                <X size={12} />
              </button>
            </div>
          ))}
          {activePane && activePane.path !== '' && !favorites.includes(activePane.path) ? (
            <button
              type="button"
              onClick={() => toggleFavorite(activePane.path)}
              className="mt-1 flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-[11px] text-zinc-500 hover:bg-zinc-200/70 dark:hover:bg-zinc-800"
            >
              <Star size={12} />
              <span className="truncate">Bookmark “{basename(activePane.path)}”</span>
            </button>
          ) : null}
        </div>

        <div className="mb-3">
          <div className="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
            Media
          </div>
          <div className="flex flex-wrap gap-1 px-1">
            {FILTERS.map((f) => (
              <button
                key={f.id}
                type="button"
                disabled={!activePane}
                onClick={() => activeTab && setFilter(activeTab.id, activeTab.activePane, f.id)}
                className={`flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] transition-colors ${
                  currentFilter === f.id
                    ? 'bg-sky-500 text-white'
                    : 'bg-zinc-200/70 text-zinc-600 hover:bg-zinc-300 dark:bg-zinc-800 dark:text-zinc-300 dark:hover:bg-zinc-700'
                } disabled:opacity-40`}
              >
                {f.icon}
                {f.label}
              </button>
            ))}
          </div>
        </div>

        <div>
          <div className="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
            Folders
          </div>
          <div
            ref={listRef}
            tabIndex={0}
            onKeyDown={onKeyDown}
            className="outline-none"
            role="tree"
            aria-label="Directory tree"
          >
            {loading[''] && !children[''] ? (
              <div className="flex items-center gap-2 px-2 py-2 text-xs text-zinc-500">
                <Loader2 size={13} className="animate-spin" /> Loading…
              </div>
            ) : null}
            {rows.map((row, i) => {
              const { node, depth } = row;
              const isOpen = !!expanded[node.path];
              const isCurrent = currentPath === node.path;
              const stats = folderStats[node.path];
              return (
                <div
                  key={node.path}
                  data-tree-idx={i}
                  role="treeitem"
                  aria-expanded={node.has_children ? isOpen : undefined}
                  aria-selected={isCurrent}
                  onClick={(e) => {
                    setFocusIdx(i);
                    if (e.metaKey || e.ctrlKey || e.button === 1) openNode(node.path, true);
                    else openNode(node.path);
                  }}
                  onAuxClick={(e) => {
                    if (e.button === 1) {
                      e.preventDefault();
                      openNode(node.path, true);
                    }
                  }}
                  onDragOver={(e) => {
                    if (readOnly || !hasDragPaths(e)) return;
                    e.preventDefault();
                    e.dataTransfer.dropEffect = 'move';
                    setDropPath(node.path);
                  }}
                  onDragLeave={() => setDropPath((cur) => (cur === node.path ? null : cur))}
                  onDrop={(e) => {
                    e.preventDefault();
                    setDropPath(null);
                    const paths = readDragPaths(e);
                    if (paths.length === 0) return;
                    void movePaths(paths, node.path);
                  }}
                  style={{ paddingLeft: `${depth * 12 + 4}px` }}
                  className={`flex cursor-pointer items-center gap-1 rounded-md py-1 pr-1 text-xs ${
                    isCurrent
                      ? 'bg-sky-500/10 text-sky-600 dark:text-sky-400'
                      : 'hover:bg-zinc-200/70 dark:hover:bg-zinc-800'
                  } ${focusIdx === i ? 'ring-1 ring-sky-500/40' : ''} ${
                    dropPath === node.path ? 'bg-sky-500/20 ring-1 ring-sky-500' : ''
                  }`}
                  title={node.path}
                >
                  <button
                    type="button"
                    tabIndex={-1}
                    className={`shrink-0 rounded p-0.5 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 ${
                      node.has_children ? '' : 'invisible'
                    }`}
                    onClick={(e) => {
                      e.stopPropagation();
                      toggle(node.path);
                    }}
                  >
                    {loading[node.path] ? (
                      <Loader2 size={12} className="animate-spin" />
                    ) : isOpen ? (
                      <ChevronDown size={12} />
                    ) : (
                      <ChevronRight size={12} />
                    )}
                  </button>
                  <Folder size={14} className="shrink-0 text-sky-400" />
                  <span className="min-w-0 flex-1 truncate">{node.name}</span>
                  {stats && !stats.pending && stats.size > 0 ? (
                    <span className="shrink-0 text-[10px] text-zinc-400">{formatBytes(stats.size, 0)}</span>
                  ) : null}
                </div>
              );
            })}
            {children[''] && children[''].length === 0 ? (
              <div className="px-2 py-2 text-xs text-zinc-500">No subfolders</div>
            ) : null}
          </div>
        </div>
      </div>

      <div className="shrink-0 border-t border-zinc-200 px-3 py-2 dark:border-zinc-800">
        {indexProgress.done ? (
          <div className="flex items-center justify-between text-[10px] text-zinc-500">
            <span>Library indexed</span>
            <span>{indexInfo ? `${indexInfo.files.toLocaleString()} files` : ''}</span>
          </div>
        ) : (
          <>
            <div className="flex items-center justify-between text-[10px] text-zinc-500">
              <span>Indexing library…</span>
              <span>{indexProgress.indexed.toLocaleString()}</span>
            </div>
            <div className="mt-1 h-1 w-full overflow-hidden rounded bg-zinc-200 dark:bg-zinc-800">
              {/* The total is unknown while the scan runs, so the bar is indeterminate. */}
              <div className="h-full w-2/5 animate-pulse rounded bg-sky-500" />
            </div>
          </>
        )}
      </div>
    </aside>
  );
};

// Re-exported for the tree's stable ordering when the server is unavailable.
export function sortTree(nodes: TreeNode[]): TreeNode[] {
  return [...nodes].sort((a, b) => naturalCmp(a.name, b.name));
}
