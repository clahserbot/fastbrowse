import React, { useEffect, useRef } from 'react';
import {
  Copy,
  Download,
  ExternalLink,
  Eye,
  FolderInput,
  Info,
  Link2,
  Lock,
  MoveRight,
  PanelRightOpen,
  Pencil,
  Trash2,
  Unlock,
} from 'lucide-react';
import type { Entry } from '../types';
import { copyText, url } from '../lib/api';
import { basename } from '../lib/format';
import { useWorkspace } from '../store/workspace';

export const ContextMenu: React.FC = () => {
  const menu = useWorkspace((s) => s.contextMenu);
  const setContextMenu = useWorkspace((s) => s.setContextMenu);
  const openEntry = useWorkspace((s) => s.openEntry);
  const setQuickLook = useWorkspace((s) => s.setQuickLook);
  const setInfoPanel = useWorkspace((s) => s.setInfoPanel);
  const toast = useWorkspace((s) => s.toast);
  const tabs = useWorkspace((s) => s.tabs);
  const activeId = useWorkspace((s) => s.activeId);
  const readOnly = useWorkspace((s) => s.readOnly);
  const startRename = useWorkspace((s) => s.startRename);
  const startTransfer = useWorkspace((s) => s.startTransfer);
  const startDelete = useWorkspace((s) => s.startDelete);
  const startCrypto = useWorkspace((s) => s.startCrypto);
  const ref = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!menu) return;
    const close = () => setContextMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('mousedown', close);
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', close);
    return () => {
      window.removeEventListener('mousedown', close);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', close);
    };
  }, [menu, setContextMenu]);

  if (!menu) return null;
  const { entry, x, y } = menu;
  const activeTab = tabs.find((t) => t.id === activeId);
  const siblings =
    activeTab?.kind === 'folder' ? (activeTab.panes[activeTab.activePane]?.entries ?? []) : [];
  // Right-clicking inside a multi-selection acts on the whole selection.
  const paneSelection = activeTab?.kind === 'folder' ? (activeTab.panes[activeTab.activePane]?.selection ?? []) : [];
  const multi = paneSelection.length > 1 && paneSelection.includes(entry.path);
  const targets: Entry[] = multi
    ? paneSelection
        .map((p) => siblings.find((s) => s.path === p))
        .filter((e): e is Entry => !!e)
    : [entry];

  const w = 232;
  const h = 340;
  const left = Math.min(x, window.innerWidth - w - 8);
  const top = Math.min(y, window.innerHeight - h - 8);

  const run = (fn: () => void) => {
    setContextMenu(null);
    fn();
  };

  const directUrl = `${window.location.origin}${url.raw(entry.path, entry.ver)}`;

  const item = (label: string, icon: React.ReactNode, fn: () => void, shortcut?: string) => (
    <button
      type="button"
      onClick={() => run(fn)}
      className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-zinc-100 dark:hover:bg-zinc-800"
    >
      {icon}
      <span className="flex-1">{label}</span>
      {shortcut ? <span className="text-[10px] text-zinc-400">{shortcut}</span> : null}
    </button>
  );

  return (
    <div
      ref={ref}
      style={{ left, top, width: w }}
      onMouseDown={(e) => e.stopPropagation()}
      className="fixed z-50 rounded-lg border border-zinc-200 bg-white p-1 shadow-2xl dark:border-zinc-700 dark:bg-zinc-900"
    >
      <div className="truncate border-b border-zinc-200 px-2 py-1 text-[11px] font-medium text-zinc-500 dark:border-zinc-800">
        {basename(entry.path) || 'Root'}
      </div>
      {item('Open', <ExternalLink size={13} />, () => openEntry(entry), 'Enter')}
      {item('Open in New Tab', <PanelRightOpen size={13} />, () => openEntry(entry, { newTab: true }), 'Ctrl+Click')}
      {entry.is_dir ? null : item('QuickLook', <Eye size={13} />, () => setQuickLook({ entry, items: siblings }), 'Space')}
      <div className="my-1 h-px bg-zinc-200 dark:bg-zinc-800" />
      {item('Copy Direct URL', <Link2 size={13} />, () => {
        void copyText(directUrl).then((ok) => toast(ok ? 'URL copied' : 'Copy failed', ok ? 'info' : 'error'));
      })}
      {item('Copy Path', <Copy size={13} />, () => {
        void copyText(entry.path).then((ok) => toast(ok ? 'Path copied' : 'Copy failed', ok ? 'info' : 'error'));
      })}
      {entry.is_dir
        ? null
        : item('Download Original', <Download size={13} />, () => {
            const a = document.createElement('a');
            a.href = url.raw(entry.path, entry.ver, true);
            a.download = entry.name;
            document.body.appendChild(a);
            a.click();
            a.remove();
          })}
      {item('Show File / EXIF Info', <Info size={13} />, () => setInfoPanel({ entry }))}
      {readOnly ? null : (
        <>
          <div className="my-1 h-px bg-zinc-200 dark:bg-zinc-800" />
          {item('Rename…', <Pencil size={13} />, () => startRename(entry), 'F2')}
          {item(multi ? `Copy ${targets.length} selected to…` : 'Copy to…', <FolderInput size={13} />, () =>
            startTransfer(targets, 'copy'),
          )}
          {item(multi ? `Move ${targets.length} selected to…` : 'Move to…', <MoveRight size={13} />, () =>
            startTransfer(targets, 'move'),
          )}
          {item(multi ? `Encrypt ${targets.length} selected` : 'Encrypt…', <Lock size={13} />, () =>
            startCrypto('encrypt', targets),
          )}
          {targets.every((t) => t.name.endsWith('.age'))
            ? item(multi ? `Decrypt ${targets.length} selected` : 'Decrypt…', <Unlock size={13} />, () =>
                startCrypto('decrypt', targets),
              )
            : null}
        </>
      )}
      <div className="my-1 h-px bg-zinc-200 dark:bg-zinc-800" />
      {readOnly ? (
        <button
          type="button"
          disabled
          title="The server runs in read-only mode"
          className="flex w-full cursor-not-allowed items-center gap-2 rounded px-2 py-1.5 text-left text-xs text-zinc-400"
        >
          <Trash2 size={13} />
          <span className="flex-1">Delete</span>
          <span className="text-[10px]">read-only</span>
        </button>
      ) : (
        item(
          multi ? `Delete ${targets.length} selected` : 'Delete…',
          <Trash2 size={13} />,
          () => startDelete(targets.map((t) => ({ path: t.path, name: t.name, is_dir: t.is_dir }))),
          'Del',
        )
      )}
    </div>
  );
};
