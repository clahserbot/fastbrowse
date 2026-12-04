import React, { useState } from 'react';
import { Pin, Plus, X } from 'lucide-react';
import { useWorkspace } from '../store/workspace';
import { EntryIcon } from './Icon';

export const TabBar: React.FC = () => {
  const tabs = useWorkspace((s) => s.tabs);
  const activeId = useWorkspace((s) => s.activeId);
  const activateTab = useWorkspace((s) => s.activateTab);
  const closeTab = useWorkspace((s) => s.closeTab);
  const closeOtherTabs = useWorkspace((s) => s.closeOtherTabs);
  const togglePin = useWorkspace((s) => s.togglePin);
  const moveTab = useWorkspace((s) => s.moveTab);
  const newTab = useWorkspace((s) => s.newTab);
  const reopenClosed = useWorkspace((s) => s.reopenClosed);
  const closedCount = useWorkspace((s) => s.closed.length);
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [overIdx, setOverIdx] = useState<number | null>(null);

  return (
    <div
      className="flex h-9 shrink-0 items-center gap-0.5 border-b border-zinc-200 bg-zinc-200/70 px-1.5 dark:border-zinc-800 dark:bg-zinc-900/80"
      onAuxClick={(e) => {
        if (e.button === 1 && e.target === e.currentTarget) newTab('');
      }}
    >
      <div className="flex min-w-0 flex-1 items-center gap-0.5 overflow-x-auto no-scrollbar">
        {tabs.map((tab, i) => {
          const active = tab.id === activeId;
          return (
            <div
              key={tab.id}
              role="tab"
              aria-selected={active}
              tabIndex={0}
              draggable
              onDragStart={(e) => {
                setDragIdx(i);
                e.dataTransfer.effectAllowed = 'move';
              }}
              onDragOver={(e) => {
                e.preventDefault();
                setOverIdx(i);
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (dragIdx !== null && dragIdx !== i) moveTab(dragIdx, i);
                setDragIdx(null);
                setOverIdx(null);
              }}
              onDragEnd={() => {
                setDragIdx(null);
                setOverIdx(null);
              }}
              onClick={(e) => {
                if (e.button !== 0) return;
                activateTab(tab.id);
              }}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  closeTab(tab.id);
                }
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') activateTab(tab.id);
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                activateTab(tab.id);
                const choice = window.prompt(
                  `${tab.title}\n\nType: pin, close, others` + (closedCount ? ', reopen' : ''),
                  'close',
                );
                if (choice === 'pin') togglePin(tab.id);
                else if (choice === 'others') closeOtherTabs(tab.id);
                else if (choice === 'reopen') reopenClosed();
                else if (choice === 'close') closeTab(tab.id);
              }}
              title={tab.kind === 'folder' ? (tab.panes[tab.activePane]?.path ?? '/') : tab.filePath}
              className={`group relative flex h-7 max-w-[220px] min-w-[110px] shrink-0 cursor-pointer select-none items-center gap-1.5 rounded-md px-2 text-xs transition-colors ${
                active
                  ? 'bg-white text-zinc-900 shadow-sm dark:bg-zinc-800 dark:text-zinc-100'
                  : 'text-zinc-600 hover:bg-zinc-300/60 dark:text-zinc-400 dark:hover:bg-zinc-800/60'
              } ${overIdx === i && dragIdx !== null && dragIdx !== i ? 'ring-1 ring-sky-500' : ''}`}
            >
              <span className="shrink-0">
                {tab.kind === 'file' && tab.file ? (
                  <EntryIcon entry={tab.file} size={14} />
                ) : (
                  <EntryIcon entry={{ kind: 'other', is_dir: true, name: tab.title }} size={14} />
                )}
              </span>
              <span className="min-w-0 flex-1 truncate">{tab.title}</span>
              {tab.pinned ? (
                <button
                  type="button"
                  title="Unpin tab"
                  className="shrink-0 text-sky-500"
                  onClick={(e) => {
                    e.stopPropagation();
                    togglePin(tab.id);
                  }}
                >
                  <Pin size={12} />
                </button>
              ) : (
                <button
                  type="button"
                  title="Close tab (Ctrl/Cmd+W)"
                  className="shrink-0 rounded p-0.5 opacity-0 transition-opacity hover:bg-zinc-300 dark:hover:bg-zinc-700 group-hover:opacity-100"
                  onClick={(e) => {
                    e.stopPropagation();
                    closeTab(tab.id);
                  }}
                >
                  <X size={12} />
                </button>
              )}
            </div>
          );
        })}
      </div>
      <button
        type="button"
        title="New tab"
        onClick={() => newTab('')}
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-zinc-500 hover:bg-zinc-300/70 dark:text-zinc-400 dark:hover:bg-zinc-800"
      >
        <Plus size={15} />
      </button>
    </div>
  );
};
