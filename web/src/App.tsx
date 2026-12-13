import React, { useEffect, useMemo, useRef } from 'react';
import { TabBar } from './components/TabBar';
import { Sidebar } from './components/Sidebar';
import { Toolbar } from './components/Toolbar';
import { Breadcrumbs } from './components/Breadcrumbs';
import { Explorer } from './components/Explorer';
import { CommandPalette } from './components/CommandPalette';
import { ContextMenu } from './components/ContextMenu';
import { RenameDialog } from './components/RenameDialog';
import { TransferDialog } from './components/TransferDialog';
import { DeleteDialog } from './components/DeleteDialog';
import { CryptoDialog } from './components/CryptoDialog';
import { DuplicatesDialog } from './components/DuplicatesDialog';
import { QuickLook } from './components/QuickLook';
import { HUD } from './components/HUD';
import { Toasts } from './components/Toasts';
import { InfoPanel } from './components/InfoPanel';
import { AudioMiniPlayer } from './components/AudioMiniPlayer';
import { FileViewer } from './components/viewers/FileViewer';
import { useServerEvents } from './hooks/useEvents';
import { useWorkspace } from './store/workspace';

/** Folder tabs kept mounted at once (the active one is always included). */
const MAX_MOUNTED_TABS = 4;

export const App: React.FC = () => {
  const tabs = useWorkspace((s) => s.tabs);
  const activeId = useWorkspace((s) => s.activeId);
  const ready = useWorkspace((s) => s.ready);
  const init = useWorkspace((s) => s.init);
  const sidebarOpen = useWorkspace((s) => s.sidebarOpen);
  const infoPanel = useWorkspace((s) => s.infoPanel);
  const setInfoPanel = useWorkspace((s) => s.setInfoPanel);
  const setPane = useWorkspace((s) => s.setPane);
  const showFile = useWorkspace((s) => s.showFile);
  const closeTab = useWorkspace((s) => s.closeTab);
  const ensureFileItems = useWorkspace((s) => s.ensureFileItems);

  useServerEvents();

  useEffect(() => {
    init();
  }, [init]);

  // File tabs opened from a restored session (or from a context menu) do not
  // know their siblings yet: load them so prev/next arrows and the filmstrip work.
  useEffect(() => {
    for (const tab of tabs) {
      if (tab.kind === 'file') ensureFileItems(tab.id);
    }
  }, [tabs, ensureFileItems]);

  // Global shortcuts.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const target = e.target as HTMLElement | null;
      const typing =
        !!target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      const s = useWorkspace.getState();
      const key = e.key.toLowerCase();

      if (mod && key === 'k') {
        e.preventDefault();
        s.setPalette(!s.paletteOpen);
        return;
      }
      if (mod && e.shiftKey && key === 't') {
        e.preventDefault();
        s.reopenClosed();
        return;
      }
      if (mod && key === 'w') {
        e.preventDefault();
        if (s.activeId) s.closeTab(s.activeId);
        return;
      }
      if (mod && /^[0-9]$/.test(key)) {
        e.preventDefault();
        const idx = key === '0' ? s.tabs.length - 1 : Number(key) - 1;
        const tab = s.tabs[idx];
        if (tab) s.activateTab(tab.id);
        return;
      }
      if (typing) return;
      if (e.shiftKey && !mod && key === 'p') {
        e.preventDefault();
        s.toggleHud();
        return;
      }
      if (mod && e.key === '\\') {
        e.preventDefault();
        const tab = s.tabs.find((t) => t.id === s.activeId);
        if (tab?.kind === 'folder') s.toggleSplit(tab.id);
        return;
      }
      if (e.key === 'Escape') {
        if (s.renameTarget) s.cancelRename();
        else if (s.transferTarget) s.cancelTransfer();
        else if (s.deleteTarget) s.cancelDelete();
        else if (s.duplicatesOpen) s.closeDuplicates();
        else if (s.quickLook) s.setQuickLook(null);
        else if (s.paletteOpen) s.setPalette(false);
        else if (s.contextMenu) s.setContextMenu(null);
        else if (s.infoPanel) s.setInfoPanel(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  // Only the most recently used tabs stay mounted. Hidden tabs keep their
  // state in the store (selection, scroll offset, sort), so re-mounting one is
  // instant, while a long-lived session with dozens of tabs cannot pile up
  // virtualisers, observers and thumbnails. File tabs are never unmounted so
  // video playback and image zoom survive a tab switch.
  const recentRef = useRef<string[]>([]);
  const mounted = useMemo(() => {
    const order = [activeId, ...recentRef.current.filter((id) => id !== activeId)];
    recentRef.current = order;
    return new Set([...order.slice(0, MAX_MOUNTED_TABS), ...tabs.filter((t) => t.kind === 'file').map((t) => t.id)]);
  }, [activeId, tabs]);

  if (!ready) return null;

  return (
    <div className="flex h-full min-h-0 w-full flex-col overflow-hidden">
      <TabBar />
      <div className="flex min-h-0 flex-1">
        {sidebarOpen ? <Sidebar /> : null}

        <main className="flex min-h-0 min-w-0 flex-1">
          {tabs.map((tab) => {
            const active = tab.id === activeId;
            return (
              <div
                key={tab.id}
                className={`min-h-0 min-w-0 flex-1 ${active ? 'flex' : 'hidden'}`}
                aria-hidden={!active}
              >
                {!mounted.has(tab.id) ? null : tab.kind === 'folder' ? (
                  <div className="flex min-h-0 min-w-0 flex-1">
                    {tab.panes.map((pane, i) => (
                      <div
                        key={i}
                        onMouseDown={() => {
                          if (tab.activePane !== i) setPane(tab.id, i);
                        }}
                        className={`flex min-h-0 min-w-0 flex-1 flex-col ${
                          i > 0 ? 'border-l border-zinc-300 dark:border-zinc-800' : ''
                        }`}
                      >
                        <Toolbar tabId={tab.id} paneIdx={i} />
                        <Breadcrumbs tabId={tab.id} paneIdx={i} path={pane.path} />
                        <Explorer tabId={tab.id} paneIdx={i} />
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="flex min-h-0 min-w-0 flex-1">
                    <FileViewer
                      entry={tab.file}
                      path={tab.filePath}
                      tabId={tab.id}
                      items={tab.fileItems}
                      onNavigate={(next) => showFile(tab.id, next)}
                      onClose={() => closeTab(tab.id)}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </main>

        {infoPanel ? <InfoPanel entry={infoPanel.entry} onClose={() => setInfoPanel(null)} /> : null}
      </div>

      <AudioMiniPlayer />
      <QuickLook />
      <CommandPalette />
      <ContextMenu />
      <RenameDialog />
      <TransferDialog />
      <DeleteDialog />
      <CryptoDialog />
      <DuplicatesDialog />
      <HUD />
      <Toasts />
    </div>
  );
};

export default App;
