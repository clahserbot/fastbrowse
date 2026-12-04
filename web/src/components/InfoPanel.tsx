import React, { useEffect, useState } from 'react';
import { Camera, Film, Folder, Loader2, X } from 'lucide-react';
import type { Entry, ProbeInfo } from '../types';
import { api } from '../lib/api';
import {
  formatBitrate,
  formatBytes,
  formatDateTime,
  formatDuration,
  kindLabel,
} from '../lib/format';
import { useWorkspace } from '../store/workspace';

interface Props {
  entry: Entry;
  onClose: () => void;
}

const Row: React.FC<{ label: string; value: React.ReactNode }> = ({ label, value }) =>
  value === undefined || value === null || value === '' ? null : (
    <div className="grid grid-cols-[92px_minmax(0,1fr)] gap-2 py-0.5 text-xs">
      <span className="text-zinc-500">{label}</span>
      <span className="min-w-0 break-words">{value}</span>
    </div>
  );

export const InfoPanel: React.FC<Props> = ({ entry, onClose }) => {
  const [probe, setProbe] = useState<ProbeInfo | null>(null);
  const [loading, setLoading] = useState(false);
  const folderStats = useWorkspace((s) => s.folderStats[entry.path]);
  const ensureFolderStats = useWorkspace((s) => s.ensureFolderStats);

  useEffect(() => {
    if (entry.is_dir) {
      ensureFolderStats([entry.path]);
      setProbe(null);
      return;
    }
    const ctrl = new AbortController();
    setLoading(true);
    void api
      .probe(entry.path, ctrl.signal)
      .then(setProbe)
      .catch(() => setProbe(null))
      .finally(() => setLoading(false));
    return () => ctrl.abort();
  }, [entry.path, entry.is_dir, ensureFolderStats]);

  const exif = probe?.exif;

  return (
    <aside className="flex w-72 shrink-0 flex-col border-l border-zinc-200 bg-white/80 dark:border-zinc-800 dark:bg-zinc-900/60">
      <div className="flex h-9 items-center justify-between border-b border-zinc-200 px-3 text-xs font-semibold dark:border-zinc-800">
        <span className="flex items-center gap-1.5">
          {entry.is_dir ? <Folder size={13} className="text-sky-400" /> : <Camera size={13} className="text-emerald-400" />}
          Info
        </span>
        <button type="button" onClick={onClose} className="rounded p-1 hover:bg-zinc-200 dark:hover:bg-zinc-800">
          <X size={13} />
        </button>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        <div className="mb-2 break-words text-sm font-medium">{entry.name}</div>
        <div className="mb-3 break-all text-[11px] text-zinc-500">/{entry.path}</div>

        <div className="divide-y divide-zinc-200/70 dark:divide-zinc-800/70">
          <Row label="Kind" value={kindLabel(entry)} />
          {entry.is_dir ? (
            <>
              <Row label="Size" value={folderStats ? formatBytes(folderStats.size) : loading ? '…' : '—'} />
              <Row label="Files" value={folderStats ? folderStats.files.toLocaleString() : '—'} />
              <Row label="Folders" value={folderStats ? folderStats.dirs.toLocaleString() : '—'} />
            </>
          ) : (
            <>
              <Row label="Size" value={formatBytes(entry.size)} />
              <Row label="Modified" value={formatDateTime(entry.mtime)} />
              <Row
                label="Dimensions"
                value={probe?.width && probe?.height ? `${probe.width} × ${probe.height}` : entry.width && entry.height ? `${entry.width} × ${entry.height}` : undefined}
              />
              <Row label="Duration" value={probe?.duration_ms ? formatDuration(probe.duration_ms) : entry.duration_ms ? formatDuration(entry.duration_ms) : undefined} />
              <Row label="Bitrate" value={probe?.bit_rate ? formatBitrate(probe.bit_rate) : undefined} />
              <Row label="Frame rate" value={probe?.frame_rate ? `${probe.frame_rate.toFixed(2)} fps` : undefined} />
              <Row label="Video codec" value={probe?.video_codec ?? entry.video_codec} />
              <Row label="Audio codec" value={probe?.audio_codec ?? entry.audio_codec} />
              <Row label="Pixel format" value={probe?.pix_fmt ?? entry.pix_fmt} />
              <Row label="HDR" value={probe?.hdr ? 'Yes' : undefined} />
              <Row label="Rotation" value={probe?.rotation ? `${probe.rotation}°` : undefined} />
              <Row
                label="Audio"
                value={
                  probe?.audio_channels
                    ? `${probe.audio_channels} ch · ${probe.audio_sample_rate ?? '?'} Hz`
                    : undefined
                }
              />
              <Row label="Live Photo" value={probe?.live ?? entry.live} />
              {probe?.playback ? (
                <Row
                  label="Playback"
                  value={
                    <span className="inline-flex items-center gap-1">
                      <Film size={11} className="text-violet-400" />
                      {probe.playback.tier} · {probe.playback.hwaccel}
                    </span>
                  }
                />
              ) : null}
              {probe?.playback ? <Row label="Reason" value={probe.playback.reason} /> : null}
            </>
          )}
        </div>

        {exif ? (
          <div className="mt-3">
            <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">EXIF</div>
            <div className="divide-y divide-zinc-200/70 dark:divide-zinc-800/70">
              <Row label="Camera" value={exif.camera} />
              <Row label="Lens" value={exif.lens} />
              <Row label="Taken" value={exif.taken} />
              <Row label="ISO" value={exif.iso} />
              <Row label="Aperture" value={exif.aperture} />
              <Row label="Shutter" value={exif.shutter} />
              <Row label="Focal" value={exif.focal} />
              <Row
                label="GPS"
                value={exif.gps ? `${exif.gps[0].toFixed(5)}, ${exif.gps[1].toFixed(5)}` : undefined}
              />
            </div>
          </div>
        ) : null}

        {loading ? (
          <div className="mt-3 flex items-center gap-2 text-xs text-zinc-500">
            <Loader2 size={13} className="animate-spin" /> probing…
          </div>
        ) : null}
      </div>
    </aside>
  );
};
