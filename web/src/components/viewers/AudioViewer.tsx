import React from 'react';
import { Disc3, Download, ListMusic } from 'lucide-react';
import type { Entry } from '../../types';
import { url } from '../../lib/api';
import { formatBytes } from '../../lib/format';
import { useWorkspace } from '../../store/workspace';

interface Props {
  entry: Entry;
}

export const AudioViewer: React.FC<Props> = ({ entry }) => {
  const setAudio = useWorkspace((s) => s.setAudio);

  return (
    <div className="flex h-full min-h-0 w-full flex-col items-center justify-center gap-6 bg-zinc-950 p-6 text-zinc-100">
      <div className="h-56 w-56 overflow-hidden rounded-2xl bg-zinc-900 shadow-2xl">
        <img
          src={url.thumb(entry.path, entry.ver, 'lg', 'high')}
          alt=""
          onError={(e) => {
            (e.currentTarget as HTMLImageElement).style.display = 'none';
          }}
          className="h-full w-full object-cover"
        />
        <div className="pointer-events-none -mt-56 flex h-56 w-56 items-center justify-center">
          <Disc3 size={64} className="text-zinc-700" />
        </div>
      </div>

      <div className="text-center">
        <div className="text-lg font-medium">{entry.name}</div>
        <div className="mt-1 text-xs text-zinc-500">{formatBytes(entry.size)}</div>
      </div>

      <audio controls autoPlay src={url.raw(entry.path, entry.ver)} className="w-[min(520px,90%)]">
        <track kind="captions" />
      </audio>

      <div className="flex items-center gap-2 text-xs">
        <button
          type="button"
          onClick={() => setAudio({ path: entry.path, name: entry.name, ver: entry.ver })}
          className="flex items-center gap-1.5 rounded-full border border-zinc-700 px-3 py-1.5 hover:bg-zinc-800"
        >
          <ListMusic size={13} /> Keep playing in mini player
        </button>
        <a
          href={url.raw(entry.path, entry.ver, true)}
          download={entry.name}
          className="flex items-center gap-1.5 rounded-full border border-zinc-700 px-3 py-1.5 hover:bg-zinc-800"
        >
          <Download size={13} /> Download
        </a>
      </div>
    </div>
  );
};
