import React, { useEffect } from 'react';
import { X } from 'lucide-react';
import { useWorkspace } from '../store/workspace';
import { FileViewer } from './viewers/FileViewer';

/** macOS-style QuickLook overlay (Spacebar). */
export const QuickLook: React.FC = () => {
  const quickLook = useWorkspace((s) => s.quickLook);
  const setQuickLook = useWorkspace((s) => s.setQuickLook);

  useEffect(() => {
    if (!quickLook) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setQuickLook(null);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [quickLook, setQuickLook]);

  if (!quickLook) return null;

  return (
    <div
      className="fixed inset-0 z-40 flex items-center justify-center bg-black/60 p-6 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setQuickLook(null);
      }}
    >
      <div className="relative flex h-[min(86vh,1000px)] w-[min(92vw,1400px)] flex-col overflow-hidden rounded-xl border border-zinc-700 bg-zinc-950 shadow-2xl">
        <div className="absolute right-2 top-2 z-20">
          <button
            type="button"
            onClick={() => setQuickLook(null)}
            className="rounded-full bg-black/60 p-1.5 text-zinc-200 hover:bg-black"
            title="Close (Esc)"
          >
            <X size={14} />
          </button>
        </div>
        <div className="min-h-0 flex-1">
          <FileViewer
            entry={quickLook.entry}
            items={quickLook.items}
            onNavigate={(next) => setQuickLook({ entry: next, items: quickLook.items })}
            onClose={() => setQuickLook(null)}
          />
        </div>
      </div>
    </div>
  );
};
