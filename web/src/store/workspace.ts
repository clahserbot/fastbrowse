import { create } from 'zustand';
import type { DeleteTarget, Entry, FolderStats, ListResponse, StreamMode } from '../types';
import { api } from '../lib/api';
import { basename, dirname, joinPath } from '../lib/format';

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

export type ViewMode = 'grid' | 'gallery' | 'list';
export type SortKey = 'name' | 'size' | 'mtime' | 'type' | 'duration';
export type MediaFilter = 'all' | 'image' | 'video' | 'audio' | 'doc';
export type Theme = 'dark' | 'light';
/** Whether a transfer relocates the entries or duplicates them. */
export type TransferMode = 'copy' | 'move';
/** Whether the clipboard holds duplicates (copy) or the originals (cut). */
export type ClipboardMode = 'copy' | 'cut';
/** Whether the entries are encrypted or decrypted. */
export type CryptoMode = 'encrypt' | 'decrypt';

export interface PaneMeta {
  name: string;
  parent: string | null;
  count: number;
  dirs: number;
  files: number;
  total_size: number;
  generated_ms: number;
  cached: boolean;
  truncated: boolean;
  dir_ver: string;
}

export interface Pane {
  path: string;
  /** Path whose listing is currently displayed (lags `path` while loading). */
  loadedPath: string;
  entries: Entry[];
  loading: boolean;
  error: string | null;
  view: ViewMode;
  sort: SortKey;
  order: 'asc' | 'desc';
  filter: MediaFilter;
  nameFilter: string;
  selection: string[];
  anchor: string | null;
  focus: string | null;
  history: string[];
  index: number;
  revision: number;
  scrollTop: number;
  meta: PaneMeta | null;
}

export interface ViewerState {
  zoom: number;
  rotation: number;
  time: number;
  quality: string | null;
  mode: StreamMode;
  showInfo: boolean;
  markdownRendered: boolean;
  scrollTop: number;
}

export interface Tab {
  id: string;
  kind: 'folder' | 'file';
  title: string;
  pinned: boolean;
  panes: Pane[];
  activePane: number;
  /** File tabs only. */
  file?: Entry;
  filePath?: string;
  fileVer?: string;
  /** Sibling files of `file`, for prev/next arrows and the filmstrip. */
  fileItems?: Entry[];
  viewer?: ViewerState;
}

interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error';
}

interface Persisted {
  theme: Theme;
  favorites: string[];
  thumbSize: number;
  sidebarOpen: boolean;
  hudOpen: boolean;
  tabs: { id: string; kind: 'folder' | 'file'; path: string; pinned: boolean; title: string }[];
  activeId: string;
  openMediaInNewTab: boolean;
}

const LS_KEY = 'fastbrowse.workspace.v1';

let uid = 0;
function newId(): string {
  uid += 1;
  return `t${Date.now().toString(36)}${uid.toString(36)}`;
}

export function emptyPane(path: string): Pane {
  return {
    path,
    loadedPath: path,
    entries: [],
    loading: false,
    error: null,
    view: 'grid',
    sort: 'name',
    order: 'asc',
    filter: 'all',
    nameFilter: '',
    selection: [],
    anchor: null,
    focus: null,
    history: [path],
    index: 0,
    revision: 0,
    scrollTop: 0,
    meta: null,
  };
}

export function emptyViewer(): ViewerState {
  return {
    zoom: 1,
    rotation: 0,
    time: 0,
    quality: null,
    mode: 'auto',
    showInfo: false,
    markdownRendered: true,
    scrollTop: 0,
  };
}

function folderTab(path: string, pinned = false): Tab {
  return {
    id: newId(),
    kind: 'folder',
    title: path ? basename(path) : 'Root',
    pinned,
    panes: [emptyPane(path)],
    activePane: 0,
  };
}

// ---------------------------------------------------------------------------
// Listing cache + request coalescing
// ---------------------------------------------------------------------------

const MAX_LISTINGS = 48;
const listCache = new Map<string, ListResponse>();
const listInflight = new Map<string, { promise: Promise<ListResponse> }>();
/** Listings kept for instant display that must still be refreshed. */
const staleListings = new Set<string>();
const listFetchedAt = new Map<string, number>();
/** A cached listing older than this is refreshed in the background on open. */
const LISTING_FRESH_MS = 10_000;

function listKey(path: string, sort: string, order: string): string {
  return `${path}|${sort}|${order}`;
}

function isAbort(err: unknown): boolean {
  return err instanceof DOMException && err.name === 'AbortError';
}

/**
 * One request per (path, sort, order), shared by every caller.
 *
 * Requests are deliberately *not* abortable: the result is cached, so a listing
 * that was still in flight when the user navigated away is reused for an
 * instant back/forward instead of being thrown away (which is what used to
 * leave a pane spinning forever when a superseded request was cancelled).
 */
async function sharedListing(path: string, sort: SortKey, order: 'asc' | 'desc'): Promise<ListResponse> {
  const key = listKey(path, sort, order);
  const cached = listCache.get(key);
  if (cached) return cached;

  const slot = listInflight.get(key);
  if (slot) return slot.promise;

  const promise = api
    .list(path, sort, order, 'all')
    .then((res) => {
      listCache.set(key, res);
      listFetchedAt.set(key, Date.now());
      staleListings.delete(key);
      if (listCache.size > MAX_LISTINGS) {
        const first = listCache.keys().next().value as string | undefined;
        if (first !== undefined) {
          listCache.delete(first);
          listFetchedAt.delete(first);
        }
      }
      return res;
    })
    .finally(() => {
      // Only forget this slot if a newer request for the same key has not
      // already replaced it.
      if (listInflight.get(key)?.promise === promise) listInflight.delete(key);
    });
  listInflight.set(key, { promise });
  return promise;
}

/**
 * Mark the listings of a directory (and its parent) as needing a refresh. The
 * cached entries stay available so a pane can paint them instantly while the
 * fresh listing loads (stale-while-revalidate); `drop` discards them instead.
 */
export function invalidateListings(path: string, drop = false): void {
  const parent = dirname(path);
  for (const dir of [path, parent]) {
    for (const key of [...listCache.keys()]) {
      if (!key.startsWith(`${dir}|`)) continue;
      if (drop) {
        listCache.delete(key);
        listFetchedAt.delete(key);
        staleListings.delete(key);
      } else {
        staleListings.add(key);
      }
    }
  }
}

export function invalidateAllListings(drop = false): void {
  if (drop) {
    listCache.clear();
    listFetchedAt.clear();
    staleListings.clear();
  } else {
    for (const key of listCache.keys()) staleListings.add(key);
  }
}

/**
 * Copy or move entries into another folder and refresh both the folders the
 * entries came from and the destination.
 */
async function transferEntries(
  paths: string[],
  dest: string,
  mode: TransferMode,
  get: () => WorkspaceState,
): Promise<void> {
  try {
    if (mode === 'copy') {
      await api.copy(paths, dest);
      get().toast(paths.length === 1 ? 'Copied' : `Copied ${paths.length} entries`);
    } else {
      await api.move(paths, dest);
      get().toast(paths.length === 1 ? 'Moved' : `Moved ${paths.length} entries`);
    }
    for (const p of paths) invalidateListings(dirname(p), true);
    invalidateListings(dest, true);
  } catch (e) {
    get().toast(e instanceof Error ? e.message : `${mode} failed`, 'error');
  }
}

function metaOf(listing: ListResponse): Pane['meta'] {
  return {
    name: listing.name,
    parent: listing.parent,
    count: listing.count,
    dirs: listing.dirs,
    files: listing.files,
    total_size: listing.total_size,
    generated_ms: listing.generated_ms,
    cached: listing.cached,
    truncated: listing.truncated,
    dir_ver: listing.dir_ver,
  };
}

// ---------------------------------------------------------------------------
// Scroll memory + coalesced refreshes
// ---------------------------------------------------------------------------

/** Last scroll offset per (tab, pane, directory): back/forward restores it. */
const scrollMemory = new Map<string, number>();
const MAX_SCROLL_MEMORY = 500;

function scrollKey(tabId: string, paneIdx: number, path: string): string {
  return `${tabId}:${paneIdx}:${path}`;
}

function rememberScroll(key: string, top: number): void {
  // Re-insert so the map stays ordered by recency, then drop the stalest.
  scrollMemory.delete(key);
  scrollMemory.set(key, top);
  if (scrollMemory.size > MAX_SCROLL_MEMORY) {
    const first = scrollMemory.keys().next().value as string | undefined;
    if (first !== undefined) scrollMemory.delete(first);
  }
}

const FS_DEBOUNCE_MS = 400;
const FS_MAX_WAIT_MS = 2000;
const fsRefresh = new Map<string, { timer: number; first: number }>();

/**
 * Coalesce filesystem-event refreshes: a burst of writes (Nextcloud syncing a
 * folder, an indexer touching files) must not turn into a request per event.
 */
function scheduleRefresh(tabId: string, paneIdx: number): void {
  const key = `${tabId}:${paneIdx}`;
  const now = Date.now();
  const pending = fsRefresh.get(key);
  const arm = () =>
    window.setTimeout(() => {
      fsRefresh.delete(key);
      useWorkspace.getState().loadPane(tabId, paneIdx);
    }, FS_DEBOUNCE_MS);
  if (pending) {
    if (now - pending.first < FS_MAX_WAIT_MS) {
      window.clearTimeout(pending.timer);
      pending.timer = arm();
    }
    return;
  }
  fsRefresh.set(key, { timer: arm(), first: now });
}

const fileItemsRequested = new Set<string>();

/** Folder sizes are cached for the folders the user actually looked at. */
const MAX_FOLDER_STATS = 600;

function withFolderStats(
  cur: Record<string, FolderStats>,
  path: string,
  stats: FolderStats,
): Record<string, FolderStats> {
  const next = { ...cur, [path]: stats };
  const keys = Object.keys(next);
  if (keys.length > MAX_FOLDER_STATS) {
    for (const k of keys.slice(0, keys.length - MAX_FOLDER_STATS)) {
      delete next[k];
      // Allow the evicted folder to be measured again when it is revisited.
      statsRequested.delete(k);
    }
  }
  return next;
}

// ---------------------------------------------------------------------------
// Immutable helpers
// ---------------------------------------------------------------------------

function findTab(state: WorkspaceState, tabId: string): Tab | undefined {
  return state.tabs.find((t) => t.id === tabId);
}

function patchPane(
  state: WorkspaceState,
  tabId: string,
  paneIdx: number,
  patch: Partial<Pane>,
): WorkspaceState {
  return {
    ...state,
    tabs: state.tabs.map((t) =>
      t.id !== tabId
        ? t
        : {
            ...t,
            panes: t.panes.map((p, i) => (i === paneIdx ? { ...p, ...patch } : p)),
          },
    ),
  };
}

function patchTab(state: WorkspaceState, tabId: string, patch: Partial<Tab>): WorkspaceState {
  return { ...state, tabs: state.tabs.map((t) => (t.id === tabId ? { ...t, ...patch } : t)) };
}

export function activeTab(state: WorkspaceState): Tab | undefined {
  return state.tabs.find((t) => t.id === state.activeId) ?? state.tabs[0];
}

export function activePane(state: WorkspaceState): Pane | undefined {
  const tab = activeTab(state);
  return tab?.panes[tab.activePane];
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

export interface WorkspaceState {
  tabs: Tab[];
  activeId: string;
  closed: Tab[];
  theme: Theme;
  sidebarOpen: boolean;
  hudOpen: boolean;
  paletteOpen: boolean;
  quickLook: { entry: Entry; items: Entry[] } | null;
  contextMenu: { x: number; y: number; entry: Entry } | null;
  infoPanel: { entry: Entry } | null;
  toasts: Toast[];
  favorites: string[];
  thumbSize: number;
  openMediaInNewTab: boolean;
  indexProgress: { indexed: number; total: number; done: boolean };
  folderStats: Record<string, FolderStats>;
  audio: { path: string; name: string; ver: string } | null;
  ready: boolean;
  /** Whether the server refuses mutations (read-only mode). */
  readOnly: boolean;
  /** The entry that is being renamed, if the rename dialog is open. */
  renameTarget: Entry | null;
  /** The entries that are being copied or moved, if the transfer dialog is open. */
  transferTarget: { entries: Entry[]; mode: TransferMode } | null;
  /** The entries that were copied or cut and wait to be pasted. */
  clipboard: { paths: string[]; mode: ClipboardMode } | null;
  /** The entries that are about to be deleted, if the delete dialog is open. */
  deleteTarget: DeleteTarget[] | null;
  /** The entries that are about to be encrypted or decrypted. */
  cryptoTarget: { mode: CryptoMode; entries: Entry[] } | null;
  /** Whether the duplicate finder is open. */
  duplicatesOpen: boolean;

  init: () => void;
  persist: () => void;

  // tabs
  newTab: (path?: string) => void;
  openEntry: (entry: Entry, opts?: { newTab?: boolean; pane?: number; background?: boolean; items?: Entry[] }) => void;
  openPath: (path: string, opts?: { newTab?: boolean; kind?: 'folder' | 'file'; entry?: Entry }) => void;
  closeTab: (id: string) => void;
  closeOtherTabs: (id: string) => void;
  activateTab: (id: string) => void;
  moveTab: (from: number, to: number) => void;
  togglePin: (id: string) => void;
  reopenClosed: () => void;
  setPane: (tabId: string, pane: number) => void;
  toggleSplit: (tabId: string) => void;
  setViewer: (tabId: string, patch: Partial<ViewerState>) => void;
  /** Replace the file shown by a file tab (prev/next inside the opener). */
  showFile: (tabId: string, entry: Entry) => void;
  /** Load the sibling list for a file tab opened without one. */
  ensureFileItems: (tabId: string) => void;

  // navigation
  navigate: (tabId: string, pane: number, path: string, opts?: { push?: boolean }) => void;
  goBack: (tabId: string, pane: number) => void;
  goForward: (tabId: string, pane: number) => void;
  goUp: (tabId: string, pane: number) => void;
  reload: (tabId: string, pane: number) => void;
  loadPane: (tabId: string, pane: number) => Promise<void>;

  // view state
  setView: (tabId: string, pane: number, view: ViewMode) => void;
  setSort: (tabId: string, pane: number, sort: SortKey) => void;
  toggleOrder: (tabId: string, pane: number) => void;
  setFilter: (tabId: string, pane: number, filter: MediaFilter) => void;
  setNameFilter: (tabId: string, pane: number, text: string) => void;
  setThumbSize: (size: number) => void;
  setScrollTop: (tabId: string, pane: number, top: number) => void;

  // selection
  setSelection: (tabId: string, pane: number, selection: string[], anchor?: string | null) => void;
  toggleSelect: (tabId: string, pane: number, path: string) => void;
  selectRange: (tabId: string, pane: number, path: string, order: string[]) => void;
  selectAll: (tabId: string, pane: number, order: string[]) => void;
  clearSelection: (tabId: string, pane: number) => void;

  // ui
  setTheme: (theme: Theme) => void;
  toggleSidebar: () => void;
  toggleHud: () => void;
  setPalette: (open: boolean) => void;
  setQuickLook: (q: { entry: Entry; items: Entry[] } | null) => void;
  setContextMenu: (m: { x: number; y: number; entry: Entry } | null) => void;
  setInfoPanel: (p: { entry: Entry } | null) => void;
  toast: (text: string, kind?: 'info' | 'error') => void;
  dismissToast: (id: number) => void;
  toggleFavorite: (path: string) => void;
  setOpenMediaInNewTab: (v: boolean) => void;
  setAudio: (a: { path: string; name: string; ver: string } | null) => void;

  // mutations (rename / move)
  startRename: (entry: Entry) => void;
  cancelRename: () => void;
  commitRename: (name: string) => Promise<void>;
  startTransfer: (entries: Entry[], mode: TransferMode) => void;
  cancelTransfer: () => void;
  commitTransfer: (dest: string, mode?: TransferMode) => Promise<void>;
  copyEntries: (paths: string[]) => void;
  cutEntries: (paths: string[]) => void;
  pasteInto: (dest: string) => Promise<void>;
  /** Move entries into a folder — used by the drag & drop gesture. */
  movePaths: (paths: string[], dest: string) => Promise<void>;
  /** Ask for the confirmation of a deletion. */
  startDelete: (entries: DeleteTarget[]) => void;
  cancelDelete: () => void;
  /** Delete the entries of the confirmation from the disk. */
  commitDelete: () => Promise<void>;
  /** Ask for the password of an encryption or decryption run. */
  startCrypto: (mode: CryptoMode, entries: Entry[]) => void;
  cancelCrypto: () => void;
  /** Encrypt or decrypt the entries of the dialog with the given password. */
  commitCrypto: (password: string) => Promise<void>;
  /** Open the duplicate finder. */
  openDuplicates: () => void;
  closeDuplicates: () => void;

  // server events
  onFsEvent: (path: string) => void;
  onStatsEvent: (path: string, stats: FolderStats) => void;
  setIndexProgress: (p: { indexed: number; total: number; done: boolean }) => void;
  ensureFolderStats: (paths: string[]) => void;
}

let toastSeq = 0;
const statsRequested = new Set<string>();

function applyTheme(theme: Theme): void {
  const root = document.documentElement;
  if (theme === 'dark') root.classList.add('dark');
  else root.classList.remove('dark');
}

function loadPersisted(): Partial<Persisted> {
  try {
    const raw = localStorage.getItem(LS_KEY);
    if (!raw) return {};
    return JSON.parse(raw) as Partial<Persisted>;
  } catch {
    return {};
  }
}

function savePersisted(state: WorkspaceState): void {
  try {
    const data: Persisted = {
      theme: state.theme,
      favorites: state.favorites,
      thumbSize: state.thumbSize,
      sidebarOpen: state.sidebarOpen,
      hudOpen: state.hudOpen,
      openMediaInNewTab: state.openMediaInNewTab,
      tabs: state.tabs.map((t) => ({
        id: t.id,
        kind: t.kind,
        pinned: t.pinned,
        title: t.title,
        path: t.kind === 'folder' ? (t.panes[t.activePane]?.path ?? '') : (t.filePath ?? ''),
      })),
      activeId: state.activeId,
    };
    localStorage.setItem(LS_KEY, JSON.stringify(data));
  } catch {
    /* storage may be unavailable (private mode / quota) */
  }
}

export const useWorkspace = create<WorkspaceState>((set, get) => ({
  tabs: [],
  activeId: '',
  closed: [],
  theme: 'dark',
  sidebarOpen: true,
  hudOpen: false,
  paletteOpen: false,
  quickLook: null,
  contextMenu: null,
  infoPanel: null,
  toasts: [],
  favorites: [],
  thumbSize: 200,
  openMediaInNewTab: true,
  indexProgress: { indexed: 0, total: 0, done: false },
  folderStats: {},
  audio: null,
  ready: false,
  readOnly: true,
  renameTarget: null,
  transferTarget: null,
  clipboard: null,
  deleteTarget: null,
  cryptoTarget: null,
  duplicatesOpen: false,

  init: () => {
    if (get().ready) return;
    const p = loadPersisted();
    const theme = p.theme === 'light' ? 'light' : 'dark';
    applyTheme(theme);

    let tabs: Tab[] = [];
    if (p.tabs && p.tabs.length > 0) {
      for (const t of p.tabs.slice(0, 24)) {
        if (t.kind === 'file') {
          if (!t.path) continue;
          tabs.push({
            id: t.id || newId(),
            kind: 'file',
            title: t.title || basename(t.path),
            pinned: !!t.pinned,
            panes: [],
            activePane: 0,
            filePath: t.path,
            fileVer: '',
            viewer: emptyViewer(),
          });
        } else {
          const base = folderTab(t.path ?? '');
          base.id = t.id || base.id;
          base.pinned = !!t.pinned;
          base.title = t.title || base.title;
          tabs.push(base);
        }
      }
    }
    if (tabs.length === 0) tabs = [folderTab('')];
    const activeId = tabs.some((t) => t.id === p.activeId) ? (p.activeId as string) : tabs[0].id;

    set({
      ready: true,
      theme,
      tabs,
      activeId,
      favorites: Array.isArray(p.favorites) ? p.favorites : [],
      thumbSize: typeof p.thumbSize === 'number' ? Math.min(420, Math.max(100, p.thumbSize)) : 200,
      sidebarOpen: p.sidebarOpen !== false,
      hudOpen: !!p.hudOpen,
      openMediaInNewTab: p.openMediaInNewTab !== false,
    });

    for (const tab of get().tabs) {
      if (tab.kind === 'folder') void get().loadPane(tab.id, tab.activePane);
    }

    // Seed the index badge from the server: an SSE stream that was opened
    // before the scan finished (or that silently died) would otherwise leave
    // the sidebar progress stuck at zero forever.
    void api
      .stats()
      .then((st) => {
        if (!st) return;
        set({ readOnly: !!st.read_only });
        if (!st.index) return;
        set({
          indexProgress: {
            indexed: st.index.indexed_this_run,
            total: st.index.indexed_this_run,
            done: st.index.complete,
          },
        });
      })
      .catch(() => undefined);
  },

  persist: () => savePersisted(get()),

  // ---------------------------------------------------------------- tabs
  newTab: (path = '') => {
    const tab = folderTab(path);
    set((s) => ({ tabs: [...s.tabs, tab], activeId: tab.id }));
    void get().loadPane(tab.id, 0);
    get().persist();
  },

  openEntry: (entry, opts = {}) => {
    const { newTab = false, background = false } = opts;
    const state = get();
    const tab = activeTab(state);
    const paneIdx = opts.pane ?? tab?.activePane ?? 0;
    if (entry.is_dir) {
      if (newTab || !tab || tab.kind !== 'folder') {
        const t = folderTab(entry.path);
        set((s) => ({ tabs: [...s.tabs, t], activeId: background ? s.activeId : t.id }));
        void get().loadPane(t.id, 0);
      } else {
        get().navigate(tab.id, paneIdx, entry.path);
        if (background) set({ activeId: tab.id });
      }
      get().persist();
      return;
    }

    const wantsNewTab = newTab || state.openMediaInNewTab || !tab || tab.kind !== 'folder';
    if (wantsNewTab) {
      // Re-use an existing tab that already shows this file.
      const existing = state.tabs.find((t) => t.kind === 'file' && t.filePath === entry.path);
      if (existing) {
        set({ activeId: existing.id });
        get().persist();
        return;
      }
      const t: Tab = {
        id: newId(),
        kind: 'file',
        title: entry.name,
        pinned: false,
        panes: [],
        activePane: 0,
        file: entry,
        filePath: entry.path,
        fileVer: entry.ver,
        fileItems: opts.items && opts.items.length > 0 ? opts.items : undefined,
        viewer: emptyViewer(),
      };
      set((s) => ({ tabs: [...s.tabs, t], activeId: background ? s.activeId : t.id }));
      get().persist();
      return;
    }

    // Replace the active folder tab with the file viewer (navigate "into" it).
    const t: Tab = {
      ...tab,
      kind: 'file',
      title: entry.name,
      file: entry,
      filePath: entry.path,
      fileVer: entry.ver,
      fileItems: opts.items && opts.items.length > 0 ? opts.items : undefined,
      viewer: emptyViewer(),
    };
    set((s) => ({ tabs: s.tabs.map((x) => (x.id === tab.id ? t : x)) }));
    get().persist();
  },

  openPath: (path, opts = {}) => {
    const kind = opts.kind ?? 'folder';
    if (kind === 'folder') {
      const state = get();
      const tab = activeTab(state);
      if (opts.newTab || !tab || tab.kind !== 'folder') {
        const t = folderTab(path);
        set((s) => ({ tabs: [...s.tabs, t], activeId: t.id }));
        void get().loadPane(t.id, 0);
      } else {
        get().navigate(tab.id, tab.activePane, path);
      }
      get().persist();
      return;
    }
    const entry: Entry = opts.entry ?? {
      name: basename(path),
      path,
      parent: dirname(path),
      is_dir: false,
      size: 0,
      mtime: 0,
      mtime_ns: 0,
      kind: 'other',
      ver: '',
    };
    get().openEntry(entry, { newTab: opts.newTab ?? true });
  },

  closeTab: (id) => {
    const state = get();
    const idx = state.tabs.findIndex((t) => t.id === id);
    if (idx < 0) return;
    const tab = state.tabs[idx];
    const remaining = state.tabs.filter((t) => t.id !== id);
    if (remaining.length === 0) {
      const fresh = folderTab('');
      set({ tabs: [fresh], activeId: fresh.id, closed: [...state.closed.slice(-19), tab] });
      void get().loadPane(fresh.id, 0);
      get().persist();
      return;
    }
    let nextActive = state.activeId;
    if (state.activeId === id) {
      const next = remaining[Math.min(idx, remaining.length - 1)];
      nextActive = next.id;
    }
    set({ tabs: remaining, activeId: nextActive, closed: [...state.closed.slice(-19), tab] });
    get().persist();
  },

  closeOtherTabs: (id) => {
    const state = get();
    const keep = state.tabs.filter((t) => t.id === id || t.pinned);
    if (keep.length === 0) return;
    const closed = state.tabs.filter((t) => !keep.some((k) => k.id === t.id));
    set({ tabs: keep, activeId: id, closed: [...state.closed.slice(-19), ...closed].slice(-20) });
    get().persist();
  },

  activateTab: (id) => {
    if (!get().tabs.some((t) => t.id === id)) return;
    set({ activeId: id });
    get().persist();
  },

  moveTab: (from, to) => {
    const tabs = [...get().tabs];
    if (from < 0 || from >= tabs.length || to < 0 || to >= tabs.length) return;
    const [moved] = tabs.splice(from, 1);
    tabs.splice(to, 0, moved);
    set({ tabs });
    get().persist();
  },

  togglePin: (id) => {
    set((s) => patchTab(s, id, { pinned: !findTab(s, id)?.pinned }));
    get().persist();
  },

  reopenClosed: () => {
    const state = get();
    const tab = state.closed[state.closed.length - 1];
    if (!tab) return;
    set({ closed: state.closed.slice(0, -1), tabs: [...state.tabs, tab], activeId: tab.id });
    if (tab.kind === 'folder') void get().loadPane(tab.id, tab.activePane);
    get().persist();
  },

  setPane: (tabId, pane) => {
    set((s) => patchTab(s, tabId, { activePane: pane }));
    const tab = findTab(get(), tabId);
    const p = tab?.panes[pane];
    if (tab && p && p.entries.length === 0 && !p.loading) void get().loadPane(tabId, pane);
    get().persist();
  },

  toggleSplit: (tabId) => {
    const state = get();
    const tab = findTab(state, tabId);
    if (!tab || tab.kind !== 'folder') return;
    if (tab.panes.length > 1) {
      const first = tab.panes[0];
      set((s) => patchTab(s, tabId, { panes: [first], activePane: 0 }));
    } else {
      const second = emptyPane(tab.panes[0].path);
      set((s) => patchTab(s, tabId, { panes: [...tab.panes, second], activePane: 1 }));
      void get().loadPane(tabId, 1);
    }
    get().persist();
  },

  setViewer: (tabId, patch) => {
    set((s) => {
      const tab = findTab(s, tabId);
      if (!tab) return s;
      return patchTab(s, tabId, { viewer: { ...(tab.viewer ?? emptyViewer()), ...patch } });
    });
  },

  showFile: (tabId, entry) => {
    set((s) => {
      const tab = findTab(s, tabId);
      if (!tab || tab.kind !== 'file') return s;
      return patchTab(s, tabId, {
        file: entry,
        filePath: entry.path,
        fileVer: entry.ver,
        title: entry.name,
        viewer: emptyViewer(),
      });
    });
    get().persist();
  },

  ensureFileItems: (tabId) => {
    const tab = findTab(get(), tabId);
    if (!tab || tab.kind !== 'file' || !tab.filePath) return;
    if (tab.fileItems && tab.fileItems.length > 0) return;
    if (fileItemsRequested.has(tabId)) return;
    fileItemsRequested.add(tabId);
    void sharedListing(dirname(tab.filePath), 'name', 'asc')
      .then((res) => set((s) => patchTab(s, tabId, { fileItems: res.entries })))
      .catch(() => undefined)
      .finally(() => fileItemsRequested.delete(tabId));
  },

  // ---------------------------------------------------------- navigation
  navigate: (tabId, paneIdx, path, opts = {}) => {
    const state = get();
    const tab = findTab(state, tabId);
    const pane = tab?.panes[paneIdx];
    if (!tab || !pane) return;
    const push = opts.push ?? true;
    let history = pane.history;
    let index = pane.index;
    if (push && history[pane.index] !== path) {
      history = [...history.slice(0, pane.index + 1), path].slice(-100);
      index = history.length - 1;
    }
    set((s) =>
      patchPane(s, tabId, paneIdx, {
        path,
        history,
        index,
        selection: [],
        anchor: null,
        focus: null,
        nameFilter: '',
        scrollTop: scrollMemory.get(scrollKey(tabId, paneIdx, path)) ?? 0,
      }),
    );
    set((s) => patchTab(s, tabId, { title: path ? basename(path) : 'Root' }));
    void get().loadPane(tabId, paneIdx);
    get().persist();
  },

  goBack: (tabId, paneIdx) => {
    const pane = findTab(get(), tabId)?.panes[paneIdx];
    if (!pane || pane.index <= 0) return;
    const index = pane.index - 1;
    const path = pane.history[index];
    set((s) =>
      patchPane(s, tabId, paneIdx, {
        index,
        path,
        selection: [],
        scrollTop: scrollMemory.get(scrollKey(tabId, paneIdx, path)) ?? 0,
      }),
    );
    set((s) => patchTab(s, tabId, { title: path ? basename(path) : 'Root' }));
    void get().loadPane(tabId, paneIdx);
  },

  goForward: (tabId, paneIdx) => {
    const pane = findTab(get(), tabId)?.panes[paneIdx];
    if (!pane || pane.index >= pane.history.length - 1) return;
    const index = pane.index + 1;
    const path = pane.history[index];
    set((s) =>
      patchPane(s, tabId, paneIdx, {
        index,
        path,
        selection: [],
        scrollTop: scrollMemory.get(scrollKey(tabId, paneIdx, path)) ?? 0,
      }),
    );
    set((s) => patchTab(s, tabId, { title: path ? basename(path) : 'Root' }));
    void get().loadPane(tabId, paneIdx);
  },

  goUp: (tabId, paneIdx) => {
    const pane = findTab(get(), tabId)?.panes[paneIdx];
    if (!pane || !pane.path) return;
    get().navigate(tabId, paneIdx, dirname(pane.path));
  },

  reload: (tabId, paneIdx) => {
    const pane = findTab(get(), tabId)?.panes[paneIdx];
    if (!pane) return;
    invalidateListings(pane.path, true);
    void get().loadPane(tabId, paneIdx);
  },

  loadPane: async (tabId, paneIdx) => {
    const pane = findTab(get(), tabId)?.panes[paneIdx];
    if (!pane) return;
    const { path, sort, order } = pane;
    const revision = pane.revision + 1;
    const key = listKey(path, sort, order);
    const cached = listCache.get(key);
    if (cached) {
      // Stale-while-revalidate: paint the cached listing immediately (0 ms) and
      // refresh in the background. A folder that was already visited never
      // shows a spinner again.
      set((s) =>
        patchPane(s, tabId, paneIdx, {
          entries: cached.entries,
          loadedPath: cached.path,
          loading: false,
          error: null,
          revision,
          selection: [],
          anchor: null,
          focus: null,
          meta: metaOf(cached),
        }),
      );
      const fresh = Date.now() - (listFetchedAt.get(key) ?? 0) < LISTING_FRESH_MS;
      if (!staleListings.has(key) && fresh) return;
    }
    set((s) => patchPane(s, tabId, paneIdx, { loading: !cached, error: null, revision }));
    try {
      const listing = await sharedListing(path, sort, order);
      set((s) => {
        const current = findTab(s, tabId)?.panes[paneIdx];
        if (!current || current.revision !== revision) return s;
        return patchPane(s, tabId, paneIdx, {
          entries: listing.entries,
          loadedPath: listing.path,
          loading: false,
          error: null,
          selection: [],
          anchor: null,
          focus: null,
          meta: metaOf(listing),
        });
      });
    } catch (err) {
      if (isAbort(err)) return;
      set((s) => {
        const current = findTab(s, tabId)?.panes[paneIdx];
        if (!current || current.revision !== revision) return s;
        return patchPane(s, tabId, paneIdx, {
          loading: false,
          error: err instanceof Error ? err.message : String(err),
        });
      });
    }
  },

  // ---------------------------------------------------------- view state
  setView: (tabId, pane, view) => {
    set((s) => patchPane(s, tabId, pane, { view, scrollTop: 0 }));
    get().persist();
  },

  setSort: (tabId, pane, sort) => {
    set((s) => patchPane(s, tabId, pane, { sort }));
    void get().loadPane(tabId, pane);
  },

  toggleOrder: (tabId, pane) => {
    const p = findTab(get(), tabId)?.panes[pane];
    if (!p) return;
    set((s) => patchPane(s, tabId, pane, { order: p.order === 'asc' ? 'desc' : 'asc' }));
    void get().loadPane(tabId, pane);
  },

  setFilter: (tabId, pane, filter) => {
    set((s) => patchPane(s, tabId, pane, { filter, selection: [], anchor: null, scrollTop: 0 }));
  },

  setNameFilter: (tabId, pane, text) => {
    set((s) => patchPane(s, tabId, pane, { nameFilter: text }));
  },

  setThumbSize: (size) => {
    set({ thumbSize: Math.min(420, Math.max(100, Math.round(size))) });
    get().persist();
  },

  setScrollTop: (tabId, pane, top) => {
    const p = findTab(get(), tabId)?.panes[pane];
    if (p) rememberScroll(scrollKey(tabId, pane, p.path), top);
    set((s) => patchPane(s, tabId, pane, { scrollTop: top }));
  },

  // ------------------------------------------------------------ selection
  setSelection: (tabId, pane, selection, anchor) => {
    set((s) =>
      patchPane(s, tabId, pane, { selection, anchor: anchor === undefined ? null : anchor }),
    );
  },

  toggleSelect: (tabId, pane, path) => {
    const p = findTab(get(), tabId)?.panes[pane];
    if (!p) return;
    const has = p.selection.includes(path);
    const selection = has ? p.selection.filter((x) => x !== path) : [...p.selection, path];
    set((s) => patchPane(s, tabId, pane, { selection, anchor: path, focus: path }));
  },

  selectRange: (tabId, pane, path, order) => {
    const p = findTab(get(), tabId)?.panes[pane];
    if (!p) return;
    const from = p.anchor ? order.indexOf(p.anchor) : order.indexOf(path);
    const to = order.indexOf(path);
    if (from < 0 || to < 0) {
      set((s) => patchPane(s, tabId, pane, { selection: [path], anchor: path, focus: path }));
      return;
    }
    const [lo, hi] = from <= to ? [from, to] : [to, from];
    const range = order.slice(lo, hi + 1);
    const merged = [...new Set([...p.selection, ...range])];
    set((s) => patchPane(s, tabId, pane, { selection: merged, focus: path }));
  },

  selectAll: (tabId, pane, order) => {
    set((s) => patchPane(s, tabId, pane, { selection: [...order], anchor: null }));
  },

  clearSelection: (tabId, pane) => {
    set((s) => patchPane(s, tabId, pane, { selection: [], anchor: null, focus: null }));
  },

  // ------------------------------------------------------------------- ui
  setTheme: (theme) => {
    applyTheme(theme);
    set({ theme });
    get().persist();
  },

  toggleSidebar: () => {
    set((s) => ({ sidebarOpen: !s.sidebarOpen }));
    get().persist();
  },

  toggleHud: () => {
    set((s) => ({ hudOpen: !s.hudOpen }));
    get().persist();
  },

  setPalette: (open) => set({ paletteOpen: open }),

  setQuickLook: (q) => set({ quickLook: q }),

  setContextMenu: (m) => set({ contextMenu: m }),

  setInfoPanel: (p) => set({ infoPanel: p }),

  toast: (text, kind = 'info') => {
    const id = ++toastSeq;
    set((s) => ({ toasts: [...s.toasts, { id, text, kind }] }));
    setTimeout(() => get().dismissToast(id), kind === 'error' ? 6000 : 2600);
  },

  dismissToast: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),

  toggleFavorite: (path) => {
    set((s) => ({
      favorites: s.favorites.includes(path)
        ? s.favorites.filter((p) => p !== path)
        : [...s.favorites, path],
    }));
    get().persist();
  },

  setOpenMediaInNewTab: (v) => {
    set({ openMediaInNewTab: v });
    get().persist();
  },

  setAudio: (a) => set({ audio: a }),

  // ------------------------------------------------------------- mutations
  startRename: (entry) => set({ renameTarget: entry, contextMenu: null }),

  cancelRename: () => set({ renameTarget: null }),

  commitRename: async (name) => {
    const target = get().renameTarget;
    if (!target) return;
    const trimmed = name.trim();
    set({ renameTarget: null });
    if (!trimmed || trimmed === target.name) return;
    try {
      await api.rename(target.path, trimmed);
      get().toast(`Renamed to ${trimmed}`);
      invalidateListings(dirname(target.path), true);
    } catch (e) {
      get().toast(e instanceof Error ? e.message : 'rename failed', 'error');
    }
  },

  startTransfer: (entries, mode) => set({ transferTarget: { entries, mode }, contextMenu: null }),

  cancelTransfer: () => set({ transferTarget: null }),

  commitTransfer: async (dest, mode) => {
    const target = get().transferTarget;
    if (!target || target.entries.length === 0) return;
    const paths = target.entries.map((t) => t.path);
    const m = mode ?? target.mode;
    set({ transferTarget: null });
    await transferEntries(paths, dest, m, get);
  },

  copyEntries: (paths) => {
    if (paths.length === 0) return;
    set({ clipboard: { paths, mode: 'copy' } });
    get().toast(paths.length === 1 ? 'Copied — paste with Ctrl+V' : `Copied ${paths.length} entries`);
  },

  cutEntries: (paths) => {
    if (paths.length === 0) return;
    set({ clipboard: { paths, mode: 'cut' } });
    get().toast(paths.length === 1 ? 'Cut — paste with Ctrl+V' : `Cut ${paths.length} entries`);
  },

  pasteInto: async (dest) => {
    const clip = get().clipboard;
    if (!clip || clip.paths.length === 0) return;
    set({ clipboard: null });
    await transferEntries(clip.paths, dest, clip.mode === 'cut' ? 'move' : 'copy', get);
  },

  movePaths: async (paths, dest) => {
    if (paths.length === 0) return;
    await transferEntries(paths, dest, 'move', get);
  },

  // ----------------------------------------------------------- deletion
  startDelete: (entries) => set({ deleteTarget: entries.length ? entries : null, contextMenu: null }),

  cancelDelete: () => set({ deleteTarget: null }),

  commitDelete: async () => {
    const target = get().deleteTarget;
    if (!target || target.length === 0) return;
    const paths = target.map((t) => t.path);
    set({ deleteTarget: null });
    try {
      const res = await api.delete(paths);
      const gone = new Set(res.deleted);
      for (const p of res.deleted) invalidateListings(dirname(p), true);
      // The deleted entries must not stay selected.
      set((s) => ({
        tabs: s.tabs.map((t) => ({
          ...t,
          panes: t.panes.map((p) => ({
            ...p,
            selection: p.selection.filter((x) => !gone.has(x)),
            focus: p.focus && gone.has(p.focus) ? null : p.focus,
          })),
        })),
      }));
      if (res.failed.length) {
        get().toast(
          `${res.deleted.length} deleted, ${res.failed.length} failed: ${res.failed[0].error}`,
          'error',
        );
      } else {
        get().toast(res.deleted.length === 1 ? 'Deleted' : `Deleted ${res.deleted.length} entries`);
      }
    } catch (e) {
      get().toast(e instanceof Error ? e.message : 'delete failed', 'error');
    }
  },

  // ----------------------------------------------------------- encryption
  startCrypto: (mode, entries) =>
    set({ cryptoTarget: entries.length ? { mode, entries } : null, contextMenu: null }),

  cancelCrypto: () => set({ cryptoTarget: null }),

  commitCrypto: async (password) => {
    const target = get().cryptoTarget;
    if (!target || target.entries.length === 0) return;
    const paths = target.entries.map((e) => e.path);
    set({ cryptoTarget: null });
    try {
      const res =
        target.mode === 'encrypt'
          ? await api.encrypt(paths, password)
          : await api.decrypt(paths, password);
      const done = target.mode === 'encrypt' ? (res.encrypted ?? []) : (res.decrypted ?? []);
      for (const d of done) invalidateListings(dirname(d.output), true);
      if (res.failed.length) {
        get().toast(
          `${done.length} done, ${res.failed.length} failed: ${res.failed[0].error}`,
          'error',
        );
      } else if (done.length) {
        const label = target.mode === 'encrypt' ? 'Encrypted' : 'Decrypted';
        get().toast(done.length === 1 ? `${label} ${done[0].output}` : `${label} ${done.length} entries`);
      }
    } catch (e) {
      get().toast(e instanceof Error ? e.message : 'the operation failed', 'error');
    }
  },

  openDuplicates: () => set({ duplicatesOpen: true }),

  closeDuplicates: () => set({ duplicatesOpen: false }),

  // -------------------------------------------------------- server events
  onFsEvent: (path) => {
    const state = get();
    const parent = dirname(path);
    let visible = false;
    for (const tab of state.tabs) {
      // Only refresh panes the user can actually see; background tabs keep
      // their cached listing and revalidate when they are re-opened.
      if (tab.kind !== 'folder' || tab.id !== state.activeId) continue;
      tab.panes.forEach((p, i) => {
        if (p.path !== path && p.path !== parent) return;
        visible = true;
        scheduleRefresh(tab.id, i);
      });
    }
    if (!visible) return;
    invalidateListings(path);
    statsRequested.delete(path);
  },

  onStatsEvent: (path, stats) => {
    set((s) => ({ folderStats: withFolderStats(s.folderStats, path, stats) }));
  },

  setIndexProgress: (p) => set({ indexProgress: p }),

  ensureFolderStats: (paths) => {
    const state = get();
    const wanted = paths.filter(
      (p) => !statsRequested.has(p) && !state.folderStats[p]?.pending && !state.folderStats[p],
    );
    if (wanted.length === 0) return;
    for (const p of wanted) statsRequested.add(p);
    void (async () => {
      for (const p of wanted) {
        try {
          const stats = await api.folderStats(p);
          set((s) => ({ folderStats: withFolderStats(s.folderStats, p, stats) }));
        } catch {
          statsRequested.delete(p);
        }
      }
    })();
  },
}));

// Re-export helpers used by components.
export { joinPath };
