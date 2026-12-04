import React from 'react';
import { X } from 'lucide-react';
import { useWorkspace } from '../store/workspace';

export const Toasts: React.FC = () => {
  const toasts = useWorkspace((s) => s.toasts);
  const dismiss = useWorkspace((s) => s.dismissToast);
  if (toasts.length === 0) return null;
  return (
    <div className="pointer-events-none fixed bottom-4 left-1/2 z-[60] flex -translate-x-1/2 flex-col items-center gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={`pointer-events-auto flex items-center gap-2 rounded-full px-3 py-1.5 text-xs shadow-lg ${
            t.kind === 'error'
              ? 'bg-rose-600 text-white'
              : 'border border-zinc-300 bg-white text-zinc-800 dark:border-zinc-700 dark:bg-zinc-900 dark:text-zinc-100'
          }`}
        >
          <span>{t.text}</span>
          <button type="button" onClick={() => dismiss(t.id)} className="opacity-60 hover:opacity-100">
            <X size={12} />
          </button>
        </div>
      ))}
    </div>
  );
};
