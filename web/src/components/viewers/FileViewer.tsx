import React, { useEffect, useState } from 'react';
import { Download, Loader2 } from 'lucide-react';
import type { Entry, ProbeInfo } from '../../types';
import { api, url } from '../../lib/api';
import { basename, dirname, isImageKind, isTextKind } from '../../lib/format';
import { EntryIcon } from '../Icon';
import { PhotoViewer } from './PhotoViewer';
import { VideoViewer } from './VideoViewer';
import { TextViewer } from './TextViewer';
import { AudioViewer } from './AudioViewer';
import { ArchiveViewer } from './ArchiveViewer';
import { PdfViewer } from './PdfViewer';

interface Props {
  entry?: Entry;
  /** Used when the tab was restored from localStorage without an Entry. */
  path?: string;
  tabId?: string;
  items?: Entry[];
  onNavigate?: (entry: Entry) => void;
  onClose?: () => void;
}

function entryFromProbe(p: ProbeInfo): Entry {
  return {
    name: p.name || basename(p.path),
    path: p.path,
    parent: dirname(p.path),
    is_dir: false,
    size: p.size,
    mtime: p.mtime,
    mtime_ns: p.mtime * 1_000_000,
    kind: p.kind,
    ver: p.ver,
    width: p.width,
    height: p.height,
    duration_ms: p.duration_ms,
    video_codec: p.video_codec,
    audio_codec: p.audio_codec,
    pix_fmt: p.pix_fmt,
    live: p.live,
  };
}

export const FileViewer: React.FC<Props> = ({ entry, path, tabId, items = [], onNavigate, onClose }) => {
  const [resolved, setResolved] = useState<Entry | null>(entry ?? null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (entry) {
      setResolved(entry);
      setError(null);
      return;
    }
    if (!path) return;
    const ctrl = new AbortController();
    setResolved(null);
    setError(null);
    void api
      .probe(path, ctrl.signal)
      .then((p) => setResolved(entryFromProbe(p)))
      .catch((e) => {
        if (e instanceof DOMException && e.name === 'AbortError') return;
        setError(e instanceof Error ? e.message : String(e));
      });
    return () => ctrl.abort();
  }, [entry, path]);

  if (!resolved) {
    return (
      <div className="flex h-full min-h-0 w-full items-center justify-center gap-2 bg-zinc-950 text-xs text-zinc-400">
        {error ? <span className="text-rose-500">{error}</span> : <><Loader2 size={14} className="animate-spin" /> opening…</>}
      </div>
    );
  }

  const e = resolved;
  if (isImageKind(e.kind)) return <PhotoViewer entry={e} items={items} tabId={tabId} onNavigate={onNavigate} onClose={onClose} />;
  if (e.kind === 'video') return <VideoViewer entry={e} tabId={tabId} items={items} onNavigate={onNavigate} onClose={onClose} />;
  if (isTextKind(e.kind)) return <TextViewer entry={e} tabId={tabId} />;
  if (e.kind === 'audio') return <AudioViewer entry={e} />;
  if (e.kind === 'archive') return <ArchiveViewer entry={e} />;
  if (e.kind === 'pdf') return <PdfViewer entry={e} />;

  return (
    <div className="flex h-full min-h-0 w-full flex-col items-center justify-center gap-3 bg-zinc-950 text-zinc-200">
      <EntryIcon entry={e} size={56} />
      <div className="text-sm font-medium">{e.name}</div>
      <div className="text-xs text-zinc-500">No inline preview for this file type.</div>
      <a
        href={url.raw(e.path, e.ver, true)}
        download={e.name}
        className="flex items-center gap-1.5 rounded-full border border-zinc-700 px-3 py-1.5 text-xs hover:bg-zinc-800"
      >
        <Download size={13} /> Download
      </a>
    </div>
  );
};
