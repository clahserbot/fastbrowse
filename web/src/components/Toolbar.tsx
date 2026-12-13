import React from 'react';
import {
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Columns,
  CopyCheck,
  Grid,
  LayoutGrid,
  List,
  Moon,
  PanelLeft,
  RefreshCw,
  Search,
  Sun,
  ArrowUpDown,
  Activity,
  X,
} from 'lucide-react';
import { useWorkspace, type SortKey, type ViewMode } from '../store/workspace';

interface Props {
  tabId: string;
  paneIdx: number;
}

const SORTS: { id: SortKey; label: string }[] = [
  { id: 'name', label: 'Name' },
  { id: 'size', label: 'Size' },
  { id: 'mtime', label: 'Modified' },
  { id: 'type', label: 'Type' },
  { id: 'duration', label: 'Duration' },
];

const VIEWS: { id: ViewMode; label: string; icon: React.ReactNode }[] = [
  { id: 'grid', label: 'Grid', icon: <Grid size={15} /> },
  { id: 'gallery', label: 'Gallery', icon: <LayoutGrid size={15} /> },
  { id: 'list', label: 'List', icon: <List size={15} /> },
];

export const Toolbar: React.FC<Props> = ({ tabId, paneIdx }) => {
  const pane = useWorkspace((s) => s.tabs.find((t) => t.id === tabId)?.panes[paneIdx]);
  const goBack = useWorkspace((s) => s.goBack);
  const goForward = useWorkspace((s) => s.goForward);
  const goUp = useWorkspace((s) => s.goUp);
  const reload = useWorkspace((s) => s.reload);
  const setView = useWorkspace((s) => s.setView);
  const setSort = useWorkspace((s) => s.setSort);
  const toggleOrder = useWorkspace((s) => s.toggleOrder);
  const setNameFilter = useWorkspace((s) => s.setNameFilter);
  const thumbSize = useWorkspace((s) => s.thumbSize);
  const setThumbSize = useWorkspace((s) => s.setThumbSize);
  const toggleSplit = useWorkspace((s) => s.toggleSplit);
  const split = useWorkspace((s) => (s.tabs.find((t) => t.id === tabId)?.panes.length ?? 1) > 1);
  const theme = useWorkspace((s) => s.theme);
  const setTheme = useWorkspace((s) => s.setTheme);
  const toggleSidebar = useWorkspace((s) => s.toggleSidebar);
  const toggleHud = useWorkspace((s) => s.toggleHud);
  const openDuplicates = useWorkspace((s) => s.openDuplicates);

  if (!pane) return null;
  const canBack = pane.index > 0;
  const canForward = pane.index < pane.history.length - 1;

  return (
    <div className="flex h-10 shrink-0 items-center gap-1 border-b border-zinc-200 bg-white/70 px-2 dark:border-zinc-800 dark:bg-zinc-900/60">
      <button
        type="button"
        title="Toggle sidebar"
        onClick={toggleSidebar}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <PanelLeft size={15} />
      </button>
      <div className="mx-1 h-4 w-px bg-zinc-300 dark:bg-zinc-700" />
      <button
        type="button"
        title="Back (Alt+←)"
        disabled={!canBack}
        onClick={() => goBack(tabId, paneIdx)}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 disabled:opacity-30 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <ArrowLeft size={15} />
      </button>
      <button
        type="button"
        title="Forward (Alt+→)"
        disabled={!canForward}
        onClick={() => goForward(tabId, paneIdx)}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 disabled:opacity-30 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <ArrowRight size={15} />
      </button>
      <button
        type="button"
        title="Up (Backspace)"
        disabled={!pane.path}
        onClick={() => goUp(tabId, paneIdx)}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 disabled:opacity-30 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <ArrowUp size={15} />
      </button>
      <button
        type="button"
        title="Reload"
        onClick={() => reload(tabId, paneIdx)}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <RefreshCw size={14} className={pane.loading ? 'animate-spin' : ''} />
      </button>

      <div className="mx-1 h-4 w-px bg-zinc-300 dark:bg-zinc-700" />

      <div className="flex items-center rounded-md bg-zinc-200/70 p-0.5 dark:bg-zinc-800">
        {VIEWS.map((v) => (
          <button
            key={v.id}
            type="button"
            title={`${v.label} view`}
            onClick={() => setView(tabId, paneIdx, v.id)}
            className={`rounded p-1 ${
              pane.view === v.id
                ? 'bg-white text-sky-600 shadow-sm dark:bg-zinc-700 dark:text-sky-400'
                : 'text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200'
            }`}
          >
            {v.icon}
          </button>
        ))}
      </div>

      <select
        title="Sort by"
        value={pane.sort}
        onChange={(e) => setSort(tabId, paneIdx, e.target.value as SortKey)}
        className="h-7 rounded-md border border-zinc-300 bg-transparent px-1.5 text-xs outline-none dark:border-zinc-700"
      >
        {SORTS.map((s) => (
          <option key={s.id} value={s.id} className="bg-white dark:bg-zinc-900">
            {s.label}
          </option>
        ))}
      </select>
      <button
        type="button"
        title={`Order: ${pane.order}`}
        onClick={() => toggleOrder(tabId, paneIdx)}
        className="flex h-7 items-center gap-1 rounded-md px-1.5 text-xs text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <ArrowUpDown size={13} />
        <span className="uppercase">{pane.order}</span>
      </button>

      <div className="relative ml-1 flex min-w-[120px] max-w-[220px] flex-1 items-center">
        <Search size={13} className="pointer-events-none absolute left-2 text-zinc-400" />
        <input
          type="text"
          value={pane.nameFilter}
          placeholder="Filter in folder"
          onChange={(e) => setNameFilter(tabId, paneIdx, e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.stopPropagation();
              setNameFilter(tabId, paneIdx, '');
              (e.target as HTMLInputElement).blur();
            }
          }}
          className="h-7 w-full rounded-md border border-zinc-300 bg-transparent pl-7 pr-6 text-xs outline-none focus:border-sky-500 dark:border-zinc-700"
        />
        {pane.nameFilter ? (
          <button
            type="button"
            title="Clear filter"
            onClick={() => setNameFilter(tabId, paneIdx, '')}
            className="absolute right-1.5 text-zinc-400 hover:text-zinc-600 dark:hover:text-zinc-200"
          >
            <X size={12} />
          </button>
        ) : null}
      </div>

      <div className="mx-1 h-4 w-px bg-zinc-300 dark:bg-zinc-700" />

      <div className="hidden items-center gap-2 lg:flex" title="Thumbnail size (Ctrl/Cmd + wheel)">
        <input
          type="range"
          min={100}
          max={420}
          step={4}
          value={thumbSize}
          onChange={(e) => setThumbSize(Number(e.target.value))}
          className="h-1 w-24 accent-sky-500"
        />
        <span className="w-9 text-[10px] tabular-nums text-zinc-500">{thumbSize}px</span>
      </div>

      <button
        type="button"
        title="Split pane (Ctrl/Cmd+\\)"
        onClick={() => toggleSplit(tabId)}
        className={`rounded p-1.5 hover:bg-zinc-200/70 dark:hover:bg-zinc-800 ${
          split ? 'text-sky-500' : 'text-zinc-500 dark:text-zinc-400'
        }`}
      >
        <Columns size={15} />
      </button>
      <button
        type="button"
        title="Find duplicate files"
        onClick={openDuplicates}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <CopyCheck size={15} />
      </button>
      <button
        type="button"
        title="Performance HUD (Shift+P)"
        onClick={toggleHud}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <Activity size={15} />
      </button>
      <button
        type="button"
        title="Toggle theme"
        onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
        className="rounded p-1.5 text-zinc-500 hover:bg-zinc-200/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        {theme === 'dark' ? <Sun size={15} /> : <Moon size={15} />}
      </button>
    </div>
  );
};
