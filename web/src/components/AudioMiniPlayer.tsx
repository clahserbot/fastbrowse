import React, { useRef } from 'react';
import { Disc3, X } from 'lucide-react';
import { url } from '../lib/api';
import { useWorkspace } from '../store/workspace';

/** Persistent mini audio player that survives tab switches. */
export const AudioMiniPlayer: React.FC = () => {
  const audio = useWorkspace((s) => s.audio);
  const setAudio = useWorkspace((s) => s.setAudio);
  const ref = useRef<HTMLAudioElement | null>(null);

  if (!audio) return null;

  return (
    <div className="flex h-12 shrink-0 items-center gap-3 border-t border-zinc-200 bg-white px-3 dark:border-zinc-800 dark:bg-zinc-900">
      <Disc3 size={18} className="shrink-0 text-sky-400" />
      <span className="w-56 min-w-0 truncate text-xs" title={audio.path}>
        {audio.name}
      </span>
      <audio
        ref={ref}
        src={url.raw(audio.path, audio.ver)}
        controls
        autoPlay
        className="h-9 min-w-0 flex-1"
      >
        <track kind="captions" />
      </audio>
      <button
        type="button"
        onClick={() => setAudio(null)}
        className="rounded p-1.5 hover:bg-zinc-200 dark:hover:bg-zinc-800"
        title="Close player"
      >
        <X size={14} />
      </button>
    </div>
  );
};
