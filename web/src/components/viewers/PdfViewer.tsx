import React from 'react';
import { Download, FileText } from 'lucide-react';
import type { Entry } from '../../types';
import { url } from '../../lib/api';
import { formatBytes } from '../../lib/format';

interface Props {
  entry: Entry;
}

export const PdfViewer: React.FC<Props> = ({ entry }) => {
  const src = url.raw(entry.path, entry.ver);
  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-zinc-900">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-zinc-800 px-2 text-xs text-zinc-200">
        <FileText size={14} className="text-rose-400" />
        <span className="min-w-0 flex-1 truncate" title={entry.path}>
          {entry.name}
          <span className="ml-2 text-zinc-500">{formatBytes(entry.size)}</span>
        </span>
        <a
          href={url.raw(entry.path, entry.ver, true)}
          download={entry.name}
          className="rounded p-1.5 hover:bg-zinc-800"
          title="Download"
        >
          <Download size={14} />
        </a>
      </div>
      <iframe title={entry.name} src={src} className="min-h-0 w-full flex-1 border-0 bg-white" />
    </div>
  );
};
