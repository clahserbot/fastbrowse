import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { Copy, Download, Eye, FileCode, Loader2, Search, X } from 'lucide-react';
import hljs from 'highlight.js/lib/common';
import { marked } from 'marked';
import type { Entry } from '../../types';
import { copyText, url } from '../../lib/api';
import { extOf, formatBytes } from '../../lib/format';
import { useViewerState } from '../../hooks/useViewerState';
import { useWorkspace } from '../../store/workspace';

interface Props {
  entry: Entry;
  tabId?: string;
}

const FULL_LIMIT = 2 * 1024 * 1024; // files up to 2 MB are loaded whole
const TAIL_BYTES = 512 * 1024; // huge logs start from the tail
const HIGHLIGHT_LIMIT = 256 * 1024;
const MAX_LINES = 400_000;

marked.setOptions({ gfm: true, breaks: false });

const LANG_BY_EXT: Record<string, string> = {
  rs: 'rust',
  ts: 'typescript',
  tsx: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  py: 'python',
  go: 'go',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  cc: 'cpp',
  hpp: 'cpp',
  sh: 'bash',
  bash: 'bash',
  zsh: 'bash',
  sql: 'sql',
  json: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  toml: 'ini',
  ini: 'ini',
  xml: 'xml',
  html: 'xml',
  htm: 'xml',
  css: 'css',
  scss: 'scss',
  md: 'markdown',
  csv: 'plaintext',
  log: 'plaintext',
  txt: 'plaintext',
};

async function fetchText(
  path: string,
  range: { start: number; end: number } | null,
  signal: AbortSignal,
): Promise<{ text: string; partial: boolean }> {
  const headers: Record<string, string> = {};
  if (range) headers.range = `bytes=${range.start}-${range.end}`;
  const res = await fetch(url.raw(path), { headers, signal, credentials: 'same-origin' });
  if (!res.ok && res.status !== 206) throw new Error(`${res.status} ${res.statusText}`);
  const text = await res.text();
  return { text, partial: res.status === 206 };
}

export const TextViewer: React.FC<Props> = ({ entry, tabId }) => {
  const [viewer, patch] = useViewerState(tabId);
  const toast = useWorkspace((s) => s.toast);
  const [text, setText] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<'full' | 'tail'>('full');
  const [query, setQuery] = useState('');
  const parentRef = useRef<HTMLDivElement | null>(null);
  const preRef = useRef<HTMLPreElement | null>(null);

  const big = entry.size > FULL_LIMIT;

  const load = useCallback(
    (tail: boolean, signal: AbortSignal) => {
      setLoading(true);
      setError(null);
      const range = tail && entry.size > TAIL_BYTES ? { start: entry.size - TAIL_BYTES, end: entry.size - 1 } : null;
      fetchText(entry.path, range, signal)
        .then(({ text: body }) => {
          setText(body);
          setMode(tail ? 'tail' : 'full');
          setLoading(false);
        })
        .catch((e) => {
          if (e instanceof DOMException && e.name === 'AbortError') return;
          setError(e instanceof Error ? e.message : String(e));
          setLoading(false);
        });
    },
    [entry.path, entry.size],
  );

  useEffect(() => {
    const ctrl = new AbortController();
    load(big, ctrl.signal);
    return () => ctrl.abort();
  }, [load, big]);

  const lines = useMemo(() => {
    const all = text.split('\n');
    return all.length > MAX_LINES ? all.slice(all.length - MAX_LINES) : all;
  }, [text]);

  const matches = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return null;
    const idx: number[] = [];
    for (let i = 0; i < lines.length; i++) if (lines[i].toLowerCase().includes(q)) idx.push(i);
    return idx;
  }, [lines, query]);

  const rows = matches ?? lines;
  const isMarkdown = entry.kind === 'markdown';
  const rendered = isMarkdown && viewer.markdownRendered;
  const small = text.length <= HIGHLIGHT_LIMIT && rows.length <= 5000;

  const html = useMemo(() => {
    if (rendered) return marked.parse(text, { async: false }) as string;
    if (!small) return null;
    const lang = LANG_BY_EXT[extOf(entry.name)];
    try {
      if (lang && lang !== 'plaintext' && hljs.getLanguage(lang)) {
        return hljs.highlight(text, { language: lang, ignoreIllegals: true }).value;
      }
      return hljs.highlightAuto(text).value;
    } catch {
      return null;
    }
  }, [rendered, small, text, entry.name]);

  const virtualizer = useVirtualizer({
    count: html ? 0 : rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 20,
    overscan: 40,
  });

  useEffect(() => {
    if (matches && matches.length > 0) virtualizer.scrollToIndex(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [matches]);

  const copy = () => {
    void copyText(text).then((ok) => toast(ok ? 'Copied to clipboard' : 'Copy failed', ok ? 'info' : 'error'));
  };

  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-white dark:bg-[#0d1016]">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-zinc-200 px-2 text-xs dark:border-zinc-800">
        <FileCode size={14} className="text-sky-400" />
        <span className="min-w-0 flex-1 truncate" title={entry.path}>
          {entry.name}
          <span className="ml-2 text-zinc-500">
            {formatBytes(entry.size)} · {lines.length.toLocaleString()} lines
          </span>
        </span>

        <div className="relative">
          <Search size={12} className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-zinc-400" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter lines…"
            className="w-44 rounded border border-zinc-300 bg-transparent py-1 pl-6 pr-6 outline-none focus:border-sky-500 dark:border-zinc-700"
          />
          {query ? (
            <button
              type="button"
              onClick={() => setQuery('')}
              className="absolute right-1.5 top-1/2 -translate-y-1/2 text-zinc-400 hover:text-zinc-600"
            >
              <X size={12} />
            </button>
          ) : null}
        </div>
        {matches ? (
          <span className="tabular-nums text-zinc-500">
            {matches.length.toLocaleString()} match{matches.length === 1 ? '' : 'es'}
          </span>
        ) : null}

        {isMarkdown ? (
          <button
            type="button"
            onClick={() => patch({ markdownRendered: !viewer.markdownRendered })}
            className="flex items-center gap-1 rounded px-2 py-1 hover:bg-zinc-100 dark:hover:bg-zinc-800"
          >
            <Eye size={13} /> {viewer.markdownRendered ? 'Source' : 'Rendered'}
          </button>
        ) : null}
        <button type="button" onClick={copy} className="flex items-center gap-1 rounded px-2 py-1 hover:bg-zinc-100 dark:hover:bg-zinc-800">
          <Copy size={13} /> Copy
        </button>
        <a
          href={url.raw(entry.path, entry.ver, true)}
          download={entry.name}
          className="rounded p-1.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
          title="Download"
        >
          <Download size={14} />
        </a>
      </div>

      {mode === 'tail' ? (
        <div className="flex shrink-0 items-center gap-2 border-b border-amber-500/30 bg-amber-500/10 px-3 py-1 text-[11px] text-amber-600 dark:text-amber-400">
          <span>
            Large file — showing the last {formatBytes(Math.min(entry.size, TAIL_BYTES))} (tail).
          </span>
          <button
            type="button"
            onClick={() => {
              const ctrl = new AbortController();
              load(false, ctrl.signal);
            }}
            className="rounded border border-amber-500/40 px-1.5 py-0.5 hover:bg-amber-500/20"
          >
            Load from start
          </button>
        </div>
      ) : null}

      <div ref={parentRef} className="min-h-0 flex-1 overflow-auto">
        {loading ? (
          <div className="flex h-full items-center justify-center gap-2 text-xs text-zinc-500">
            <Loader2 size={14} className="animate-spin" /> loading…
          </div>
        ) : error ? (
          <div className="p-4 text-xs text-rose-500">{error}</div>
        ) : rendered && html ? (
          <div className="md-body mx-auto max-w-4xl px-6 py-6 text-sm" dangerouslySetInnerHTML={{ __html: html }} />
        ) : html ? (
          <div className="flex font-mono text-[12.5px] leading-5">
            <div className="select-none border-r border-zinc-200 px-3 text-right text-zinc-400 dark:border-zinc-800" aria-hidden>
              {rows.map((_, i) => (
                <div key={i}>{matches ? matches[i] + 1 : i + 1}</div>
              ))}
            </div>
            <pre
              ref={preRef}
              className="min-w-0 flex-1 overflow-x-auto px-3"
              dangerouslySetInnerHTML={{ __html: html }}
            />
          </div>
        ) : (
          <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }} className="font-mono text-[12.5px]">
            {virtualizer.getVirtualItems().map((vi) => {
              const idx = vi.index;
              const lineNo = matches ? matches[idx] + 1 : idx + 1;
              return (
                <div
                  key={vi.key}
                  style={{ position: 'absolute', top: 0, left: 0, height: 20, transform: `translateY(${vi.start}px)` }}
                  className="flex w-full leading-5 hover:bg-zinc-100 dark:hover:bg-zinc-800/60"
                >
                  <span className="w-14 shrink-0 select-none border-r border-zinc-200 pr-2 text-right text-zinc-400 dark:border-zinc-800">
                    {lineNo}
                  </span>
                  <span className="whitespace-pre px-3">{rows[idx]}</span>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
};
