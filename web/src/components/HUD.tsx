import React, { useEffect, useState } from 'react';
import { Activity, Cpu, HardDrive, Layers } from 'lucide-react';
import type { ServerStats } from '../types';
import { api, lastLatency } from '../lib/api';
import { formatBytes } from '../lib/format';
import { useWorkspace } from '../store/workspace';

function pct(v: number): string {
  return `${(v * 100).toFixed(v > 0.99 ? 1 : 0)}%`;
}

export const HUD: React.FC = () => {
  const open = useWorkspace((s) => s.hudOpen);
  const [stats, setStats] = useState<ServerStats | null>(null);
  const [latency, setLatency] = useState(0);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    let timer: number | undefined;
    const tick = async () => {
      try {
        const s = await api.stats();
        if (!alive) return;
        setStats(s);
        setLatency(lastLatency.ms);
      } catch {
        /* HUD is best effort */
      }
      if (alive) timer = window.setTimeout(tick, 1000);
    };
    void tick();
    return () => {
      alive = false;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [open]);

  if (!open) return null;

  const lanes = stats?.lanes ?? [];
  const high = lanes.find((l) => l.lane === 'high');
  const low = lanes.find((l) => l.lane === 'low');

  return (
    <div className="pointer-events-none fixed bottom-3 right-3 z-40 w-64 rounded-lg border border-zinc-300/80 bg-white/90 p-2.5 text-[11px] shadow-xl backdrop-blur dark:border-zinc-700 dark:bg-zinc-900/90">
      <div className="mb-1.5 flex items-center gap-1.5 font-semibold text-zinc-700 dark:text-zinc-200">
        <Activity size={13} className="text-sky-500" />
        fastbrowse
        <span className="ml-auto font-normal text-zinc-400">{latency} ms</span>
      </div>
      {stats ? (
        <div className="space-y-1">
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1 text-zinc-500">
              <Layers size={11} /> L1 RAM
            </span>
            <span className="tabular-nums">
              {pct(stats.l1.hit_rate)} · {stats.l1.entries.toLocaleString()} blobs
            </span>
          </div>
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1 text-zinc-500">
              <HardDrive size={11} /> L2 disk
            </span>
            <span className="tabular-nums">
              {pct(stats.l2.hit_rate)} · {formatBytes(stats.l2.bytes, 0)}
            </span>
          </div>
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1 text-zinc-500">
              <Cpu size={11} /> workers
            </span>
            <span className="tabular-nums">
              {(high?.active ?? 0) + (low?.active ?? 0)} active · {(high?.queued ?? 0) + (low?.queued ?? 0)} queued
            </span>
          </div>
          <div className="flex items-center justify-between">
            <span className="text-zinc-500">coalesced</span>
            <span className="tabular-nums">{stats.jobs.coalesced.toLocaleString()}</span>
          </div>
          <div className="flex items-center justify-between">
            <span className="text-zinc-500">indexed</span>
            <span className="tabular-nums">{stats.index.files.toLocaleString()} files</span>
          </div>
          <div className="flex items-center justify-between">
            <span className="text-zinc-500">hw accel</span>
            <span className="truncate">{stats.hwaccel.label}</span>
          </div>
          <div className="mt-1 h-1 w-full overflow-hidden rounded bg-zinc-200 dark:bg-zinc-800">
            <div
              className="h-full bg-sky-500"
              style={{
                width: `${Math.min(
                  100,
                  stats.l2.quota_bytes > 0 ? (stats.l2.bytes / stats.l2.quota_bytes) * 100 : 0,
                )}%`,
              }}
            />
          </div>
          <div className="flex justify-between text-[10px] text-zinc-400">
            <span>disk cache</span>
            <span>{formatBytes(stats.l2.quota_bytes, 0)}</span>
          </div>
        </div>
      ) : (
        <div className="text-zinc-500">connecting…</div>
      )}
    </div>
  );
};
