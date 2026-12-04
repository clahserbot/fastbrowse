import { useEffect } from 'react';
import { useWorkspace } from '../store/workspace';

/**
 * Live server events (SSE): filesystem changes invalidate the affected listing,
 * background folder sizing results land in the store, and index progress feeds
 * the sidebar badge. Reconnects with exponential backoff.
 */
export function useServerEvents(): void {
  const onFsEvent = useWorkspace((s) => s.onFsEvent);
  const onStatsEvent = useWorkspace((s) => s.onStatsEvent);
  const setIndexProgress = useWorkspace((s) => s.setIndexProgress);

  useEffect(() => {
    let es: EventSource | null = null;
    let closed = false;
    let retry = 1000;
    let timer: number | undefined;

    const parse = <T,>(ev: Event): T | null => {
      try {
        return JSON.parse((ev as MessageEvent).data as string) as T;
      } catch {
        return null;
      }
    };

    const connect = () => {
      if (closed) return;
      es = new EventSource('/api/events');
      es.addEventListener('fs', (ev) => {
        const d = parse<{ path: string }>(ev);
        if (d) onFsEvent(d.path);
      });
      es.addEventListener('stats', (ev) => {
        const d = parse<{ path: string; size: number; files: number; dirs: number }>(ev);
        if (d) {
          onStatsEvent(d.path, {
            path: d.path,
            size: d.size,
            files: d.files,
            dirs: d.dirs,
            pending: false,
            computed_ms: Date.now(),
          });
        }
      });
      es.addEventListener('index', (ev) => {
        const d = parse<{ indexed: number; total: number; done: boolean }>(ev);
        if (d) setIndexProgress(d);
      });
      es.onopen = () => {
        retry = 1000;
      };
      es.onerror = () => {
        es?.close();
        es = null;
        if (!closed) {
          timer = window.setTimeout(connect, retry);
          retry = Math.min(retry * 2, 30_000);
        }
      };
    };

    connect();
    return () => {
      closed = true;
      if (timer !== undefined) window.clearTimeout(timer);
      es?.close();
    };
  }, [onFsEvent, onStatsEvent, setIndexProgress]);
}
