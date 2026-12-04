import React, { useEffect, useMemo, useState } from 'react';
import { Archive, ChevronRight, Download, File, Folder, Loader2, Search } from 'lucide-react';
import type { ArchiveEntry, Entry } from '../../types';
import { api, url } from '../../lib/api';
import { formatBytes, formatDate } from '../../lib/format';

interface Props {
  entry: Entry;
}

function depthOf(path: string): number {
  return path.split('/').filter(Boolean).length - 1;
}

export const ArchiveViewer: React.FC<Props> = ({ entry }) => {
  const [entries, setEntries] = useState<ArchiveEntry[] | null>(null);
  const [format, setFormat] = useState('');
  const [truncated, setTruncated] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  useEffect(() => {
    const ctrl = new AbortController();
    setEntries(null);
    setError(null);
    void api
      .archiveList(entry.path, ctrl.signal)
      .then((res) => {
        setEntries(res.entries);
        setFormat(res.format);
        setTruncated(res.truncated);
      })
      .catch((e) => {
        if (e instanceof DOMException && e.name === 'AbortError') return;
        setError(e instanceof Error ? e.message : String(e));
      });
    return () => ctrl.abort();
  }, [entry.path]);

  const visible = useMemo(() => {
    if (!entries) return [];
    const q = query.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((e) => e.path.toLowerCase().includes(q));
  }, [entries, query]);

  const totals = useMemo(() => {
    let files = 0;
    let size = 0;
    for (const e of entries ?? []) {
      if (!e.is_dir) {
        files += 1;
        size += e.size;
      }
    }
    return { files, size };
  }, [entries]);

  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-white dark:bg-[#0d1016]">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-zinc-200 px-2 text-xs dark:border-zinc-800">
        <Archive size={14} className="text-amber-400" />
        <span className="min-w-0 flex-1 truncate" title={entry.path}>
          {entry.name}
          <span className="ml-2 text-zinc-500">
            {format ? `${format.toUpperCase()} · ` : ''}
            {totals.files.toLocaleString()} files · {formatBytes(totals.size)}
          </span>
        </span>
        <div className="relative">
          <Search size={12} className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-zinc-400" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter…"
            className="w-44 rounded border border-zinc-300 bg-transparent py-1 pl-6 pr-2 outline-none focus:border-sky-500 dark:border-zinc-700"
          />
        </div>
        <a
          href={url.raw(entry.path, entry.ver, true)}
          download={entry.name}
          className="rounded p-1.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
          title="Download archive"
        >
          <Download size={14} />
        </a>
      </div>

      <div className="min-h-0 flex-1 overflow-auto">
        {error ? (
          <div className="p-4 text-xs text-rose-500">{error}</div>
        ) : !entries ? (
          <div className="flex h-full items-center justify-center gap-2 text-xs text-zinc-500">
            <Loader2 size={14} className="animate-spin" /> reading archive…
          </div>
        ) : (
          <>
            <div className="sticky top-0 z-10 grid grid-cols-[minmax(0,1fr)_100px_140px] border-b border-zinc-200 bg-zinc-100/90 px-3 py-1 text-[11px] font-medium text-zinc-500 backdrop-blur dark:border-zinc-800 dark:bg-zinc-900/90">
              <span>Name</span>
              <span className="text-right">Size</span>
              <span className="text-right">Modified</span>
            </div>
            {visible.map((e) => (
              <div
                key={e.path}
                className="grid grid-cols-[minmax(0,1fr)_100px_140px] items-center border-b border-zinc-100 px-3 py-1 text-xs hover:bg-zinc-100 dark:border-zinc-800/60 dark:hover:bg-zinc-800/50"
              >
                <span
                  className="flex min-w-0 items-center gap-1.5 truncate"
                  style={{ paddingLeft: Math.min(depthOf(e.path), 12) * 14 }}
                  title={e.path}
                >
                  {e.is_dir ? (
                    <Folder size={13} className="shrink-0 text-sky-400" />
                  ) : (
                    <File size={13} className="shrink-0 text-zinc-400" />
                  )}
                  <span className="truncate">{e.name || e.path}</span>
                </span>
                <span className="text-right tabular-nums text-zinc-500">
                  {e.is_dir ? '—' : formatBytes(e.size)}
                </span>
                <span className="text-right tabular-nums text-zinc-500">{formatDate(e.mtime)}</span>
              </div>
            ))}
            {truncated ? (
              <div className="flex items-center gap-1 px-3 py-2 text-[11px] text-amber-500">
                <ChevronRight size={12} /> Listing truncated — download the archive to inspect everything.
              </div>
            ) : null}
          </>
        )}
      </div>
    </div>
  );
};
