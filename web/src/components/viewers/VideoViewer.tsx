import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronLeft,
  ChevronRight,
  Download,
  FlipHorizontal2,
  FlipVertical2,
  Gauge,
  Loader2,
  Maximize,
  Minimize,
  Pause,
  PictureInPicture2,
  Play,
  Repeat,
  RotateCcw,
  RotateCw,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import type { Entry, ProbeInfo, StreamMode } from '../../types';
import { api, url } from '../../lib/api';
import { clamp, formatDuration } from '../../lib/format';
import { isIdentity, transformCss, useTransform } from '../../lib/transforms';
import { useViewerState } from '../../hooks/useViewerState';

interface Props {
  entry: Entry;
  tabId?: string;
  items?: Entry[];
  onNavigate?: (entry: Entry) => void;
  onClose?: () => void;
}

const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2];
const QUALITIES = ['2160p', '1080p', '720p', '480p'];
const VOL_KEY = 'fastbrowse.volume';

type Tier = 'direct' | 'remux' | 'transcode';

export const VideoViewer: React.FC<Props> = ({ entry, tabId, items, onNavigate, onClose }) => {
  const [viewer, patch] = useViewerState(tabId);
  // Rotate / mirror / tilt / loop are remembered per file.
  const [xf, patchXf, resetXf] = useTransform(entry.path);
  const [probe, setProbe] = useState<ProbeInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [buffered, setBuffered] = useState(0);
  const [volume, setVolume] = useState(() => {
    const v = Number(localStorage.getItem(VOL_KEY));
    return Number.isFinite(v) && v >= 0 ? clamp(v, 0, 1) : 1;
  });
  const [muted, setMuted] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [fullscreen, setFullscreen] = useState(false);
  const [showQuality, setShowQuality] = useState(false);
  const [stalled, setStalled] = useState(false);
  const [srcKey, setSrcKey] = useState('');
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const seekTarget = useRef(0);
  const resumeTime = useRef(viewer.time);

  const plan = probe?.playback;
  const tier: Tier = plan?.tier ?? 'direct';
  const mode: StreamMode = viewer.mode === 'auto' ? (plan?.mode ?? 'auto') : viewer.mode;
  const quality = viewer.quality ?? plan?.recommended_q ?? '720p';

  const index = useMemo(
    () => (items ? items.filter((e) => !e.is_dir).findIndex((e) => e.path === entry.path) : -1),
    [items, entry.path],
  );

  const go = useCallback(
    (delta: number) => {
      if (!onNavigate || !items || items.length === 0 || index < 0) return;
      const files = items.filter((e) => !e.is_dir);
      const next = files[(index + delta + files.length) % files.length];
      if (next) onNavigate(next);
    },
    [onNavigate, items, index],
  );

  const src = useMemo(() => {
    if (!plan) return '';
    if (mode === 'auto' && tier === 'direct') return url.raw(entry.path, entry.ver);
    if (mode === 'remux' || (mode === 'auto' && tier === 'remux')) {
      return url.stream(entry.path, entry.ver, seekTarget.current, 'remux');
    }
    return url.stream(entry.path, entry.ver, seekTarget.current, 'transcode', quality);
  }, [plan, mode, tier, quality, entry.path, entry.ver, srcKey]);

  useEffect(() => {
    const ctrl = new AbortController();
    setProbe(null);
    setError(null);
    // A new file starts from the beginning.
    seekTarget.current = 0;
    resumeTime.current = 0;
    setTime(0);
    void api
      .probe(entry.path, ctrl.signal)
      .then((p) => {
        setProbe(p);
        setDuration(p.duration_ms ? p.duration_ms / 1000 : 0);
      })
      .catch((e) => setError(e instanceof Error ? e.message : String(e)));
    return () => ctrl.abort();
  }, [entry.path]);

  // Re-apply the stored position when the source changes (tab switch / remux).
  useEffect(() => {
    const v = videoRef.current;
    if (!v || !src) return;
    const apply = () => {
      if (seekTarget.current > 0) {
        try {
          v.currentTime = seekTarget.current;
        } catch {
          /* not seekable yet */
        }
      }
      if (resumeTime.current > 0 && tier === 'direct') {
        try {
          v.currentTime = resumeTime.current;
        } catch {
          /* ignore */
        }
        resumeTime.current = 0;
      }
      v.playbackRate = speed;
    };
    if (v.readyState >= 1) apply();
    else v.addEventListener('loadedmetadata', apply, { once: true });
  }, [src, tier, speed]);

  useEffect(() => {
    const v = videoRef.current;
    if (v) v.volume = volume;
  }, [volume]);

  const persistTime = useCallback(
    (t: number) => {
      patch({ time: t });
    },
    [patch],
  );

  const seek = useCallback(
    (next: number) => {
      const t = clamp(next, 0, Math.max(0, duration || 0));
      setTime(t);
      const v = videoRef.current;
      if (!v) return;
      if (tier === 'direct' || mode === 'auto') {
        v.currentTime = t;
      } else {
        // Remux / transcode streams are not seekable: restart FFmpeg at ?t=.
        seekTarget.current = t;
        setSrcKey(`${t}`);
        v.load();
        void v.play().catch(() => undefined);
      }
      persistTime(t);
    },
    [duration, tier, mode, persistTime],
  );

  const togglePlay = useCallback(() => {
    const v = videoRef.current;
    if (!v) return;
    if (v.paused) void v.play().catch(() => undefined);
    else v.pause();
  }, []);

  const step = useCallback(
    (delta: number) => {
      seek((videoRef.current?.currentTime ?? time) + delta);
    },
    [seek, time],
  );

  const toggleFullscreen = useCallback(() => {
    const el = wrapRef.current;
    if (!el) return;
    if (document.fullscreenElement) void document.exitFullscreen();
    else void el.requestFullscreen().catch(() => undefined);
  }, []);

  useEffect(() => {
    const onFs = () => setFullscreen(!!document.fullscreenElement);
    document.addEventListener('fullscreenchange', onFs);
    return () => document.removeEventListener('fullscreenchange', onFs);
  }, []);

  const onKeyDown = (e: React.KeyboardEvent) => {
    switch (e.key) {
      case ' ':
      case 'k':
      case 'K':
        e.preventDefault();
        togglePlay();
        break;
      case 'ArrowLeft':
        e.preventDefault();
        if (onNavigate && !e.shiftKey) go(-1);
        else step(-5);
        break;
      case 'ArrowRight':
        e.preventDefault();
        if (onNavigate && !e.shiftKey) go(1);
        else step(5);
        break;
      case 'j':
      case 'J':
        e.preventDefault();
        step(-10);
        break;
      case 'l':
      case 'L':
        e.preventDefault();
        step(10);
        break;
      case 'f':
      case 'F':
        e.preventDefault();
        toggleFullscreen();
        break;
      case 'm':
      case 'M':
        e.preventDefault();
        setMuted((m) => !m);
        break;
      case 'Escape':
        onClose?.();
        break;
      default:
        break;
    }
  };

  const badge =
    tier === 'direct'
      ? { label: 'Direct', cls: 'bg-emerald-500/20 text-emerald-400' }
      : tier === 'remux'
        ? { label: 'Remux', cls: 'bg-sky-500/20 text-sky-400' }
        : { label: `Transcode ${plan?.hwaccel ?? 'CPU'}`, cls: 'bg-amber-500/20 text-amber-400' };

  return (
    <div
      ref={wrapRef}
      tabIndex={0}
      onKeyDown={onKeyDown}
      className="group relative flex h-full min-h-0 w-full flex-col bg-black text-zinc-100 outline-none"
    >
      <div className="relative flex min-h-0 flex-1 items-center justify-center">
        {src ? (
          <video
            ref={videoRef}
            src={src}
            autoPlay
            playsInline
            muted={muted}
            poster={url.thumb(entry.path, entry.ver, 'lg', 'high')}
            onPlay={() => setPlaying(true)}
            onPause={() => {
              setPlaying(false);
              persistTime(videoRef.current?.currentTime ?? 0);
            }}
            onTimeUpdate={(e) => setTime(e.currentTarget.currentTime)}
            onDurationChange={(e) => setDuration(e.currentTarget.duration || 0)}
            onProgress={(e) => {
              const b = e.currentTarget.buffered;
              if (b.length > 0) setBuffered(b.end(b.length - 1));
            }}
            onWaiting={() => setStalled(true)}
            onPlaying={() => setStalled(false)}
            onCanPlay={() => setStalled(false)}
            onError={() => setError('Playback failed — try switching the mode below.')}
            onEnded={() => {
              if (xf.loop) seek(0);
            }}
            onClick={togglePlay}
            loop={xf.loop}
            style={{ transform: transformCss(xf) }}
            className="h-full w-full cursor-pointer object-contain"
          />
        ) : (
          <div className="flex items-center gap-2 text-sm text-zinc-400">
            <Loader2 size={16} className="animate-spin" /> negotiating playback…
          </div>
        )}

        {stalled && src ? (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <div className="flex items-center gap-2 rounded-full bg-black/70 px-3 py-1.5 text-xs">
              <Loader2 size={14} className="animate-spin" /> buffering…
            </div>
          </div>
        ) : null}

        {error ? (
          <div className="absolute bottom-20 left-1/2 -translate-x-1/2 rounded bg-rose-600/90 px-3 py-1 text-xs">
            {error}
          </div>
        ) : null}

        {/* Top bar (always visible: it carries the close button) */}
        <div className="pointer-events-none absolute inset-x-0 top-0 flex items-center gap-2 bg-gradient-to-b from-black/80 to-transparent px-3 py-2 text-xs">
          <span className="min-w-0 flex-1 truncate">{entry.name}</span>
          <span className={`rounded px-1.5 py-0.5 text-[10px] font-semibold ${badge.cls}`} title={plan?.reason}>
            {badge.label}
          </span>
          {probe?.video_codec ? (
            <span className="hidden text-[10px] text-zinc-400 sm:inline">
              {probe.video_codec.toUpperCase()}
              {probe.audio_codec ? ` / ${probe.audio_codec.toUpperCase()}` : ''}
              {probe.hdr ? ' · HDR' : ''}
            </span>
          ) : null}
          <a
            href={url.raw(entry.path, entry.ver, true)}
            download={entry.name}
            className="pointer-events-auto rounded p-1 hover:bg-white/10"
            title="Download original"
          >
            <Download size={14} />
          </a>
          {onClose ? (
            <button
              type="button"
              onClick={onClose}
              className="pointer-events-auto rounded p-1 text-zinc-300 hover:bg-rose-600 hover:text-white"
              title="Close (Esc)"
              aria-label="Close viewer"
            >
              <X size={15} />
            </button>
          ) : null}
        </div>

        {onNavigate && items && items.length > 1 ? (
          <>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                go(-1);
              }}
              className="absolute left-3 top-1/2 z-10 -translate-y-1/2 rounded-full bg-black/45 p-2.5 text-zinc-100 shadow-lg transition-colors hover:bg-black/80"
              title="Previous file (←)"
              aria-label="Previous file"
            >
              <ChevronLeft size={20} />
            </button>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                go(1);
              }}
              className="absolute right-3 top-1/2 z-10 -translate-y-1/2 rounded-full bg-black/45 p-2.5 text-zinc-100 shadow-lg transition-colors hover:bg-black/80"
              title="Next file (→)"
              aria-label="Next file"
            >
              <ChevronRight size={20} />
            </button>
          </>
        ) : null}
      </div>

      {/* Control bar */}
      <div className="shrink-0 bg-zinc-950/95 px-3 py-2">
        <div
          className="group/bar relative mb-1.5 h-2 w-full cursor-pointer rounded bg-zinc-700"
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            seek(((e.clientX - r.left) / r.width) * (duration || 0));
          }}
        >
          <div
            className="absolute inset-y-0 left-0 rounded bg-zinc-500"
            style={{ width: `${duration ? (buffered / duration) * 100 : 0}%` }}
          />
          <div
            className="absolute inset-y-0 left-0 rounded bg-sky-500"
            style={{ width: `${duration ? (time / duration) * 100 : 0}%` }}
          />
          <div
            className="absolute top-1/2 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white shadow"
            style={{ left: `${duration ? (time / duration) * 100 : 0}%` }}
          />
        </div>

        <div className="flex items-center gap-2 text-xs">
          <button type="button" onClick={togglePlay} className="rounded p-1.5 hover:bg-white/10" title="Play/Pause (Space)">
            {playing ? <Pause size={16} /> : <Play size={16} />}
          </button>
          <span className="tabular-nums text-zinc-400">
            {formatDuration(time * 1000)} / {formatDuration((duration || 0) * 1000)}
          </span>

          <div className="ml-auto flex flex-wrap items-center justify-end gap-1">
            <button
              type="button"
              onClick={() => patchXf({ loop: !xf.loop })}
              className={`rounded p-1.5 hover:bg-white/10 ${xf.loop ? 'text-sky-400' : 'text-zinc-400'}`}
              title="Loop playback"
            >
              <Repeat size={14} />
            </button>
            <button
              type="button"
              onClick={() => patchXf({ rotate: xf.rotate + 3 })}
              className="rounded p-1.5 hover:bg-white/10"
              title="Rotate left"
            >
              <RotateCcw size={14} />
            </button>
            <button
              type="button"
              onClick={() => patchXf({ rotate: xf.rotate + 1 })}
              className="rounded p-1.5 hover:bg-white/10"
              title="Rotate right"
            >
              <RotateCw size={14} />
            </button>
            <button
              type="button"
              onClick={() => patchXf({ flipH: !xf.flipH })}
              className={`rounded p-1.5 hover:bg-white/10 ${xf.flipH ? 'text-sky-400' : ''}`}
              title="Mirror horizontally"
            >
              <FlipHorizontal2 size={14} />
            </button>
            <button
              type="button"
              onClick={() => patchXf({ flipV: !xf.flipV })}
              className={`rounded p-1.5 hover:bg-white/10 ${xf.flipV ? 'text-sky-400' : ''}`}
              title="Mirror vertically"
            >
              <FlipVertical2 size={14} />
            </button>
            <label className="flex items-center gap-1 px-1 text-[11px] text-zinc-400" title="Tilt (-45°…45°)">
              <span className="hidden sm:inline">Tilt</span>
              <input
                type="range"
                min={-45}
                max={45}
                step={1}
                value={xf.tilt}
                onChange={(e) => patchXf({ tilt: Number(e.target.value) })}
                className="h-1 w-14 accent-sky-500"
              />
              <span className="w-7 tabular-nums">{xf.tilt}°</span>
            </label>
            {!isIdentity(xf) ? (
              <button
                type="button"
                onClick={resetXf}
                className="rounded px-1.5 py-1 text-[11px] text-zinc-400 hover:bg-white/10 hover:text-zinc-100"
                title="Reset rotation / mirror / tilt / loop"
              >
                Reset
              </button>
            ) : null}
            <button
              type="button"
              onClick={() => {
                const next = SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length];
                setSpeed(next);
                if (videoRef.current) videoRef.current.playbackRate = next;
              }}
              className="flex items-center gap-1 rounded px-2 py-1 hover:bg-white/10"
              title="Playback speed"
            >
              <Gauge size={13} /> {speed}x
            </button>

            <button
              type="button"
              onClick={() => setMuted((m) => !m)}
              className="rounded p-1.5 hover:bg-white/10"
              title="Mute (M)"
            >
              {muted || volume === 0 ? <VolumeX size={15} /> : <Volume2 size={15} />}
            </button>
            <input
              type="range"
              min={0}
              max={1}
              step={0.02}
              value={muted ? 0 : volume}
              onChange={(e) => {
                const v = Number(e.target.value);
                setVolume(v);
                setMuted(false);
                localStorage.setItem(VOL_KEY, String(v));
              }}
              className="h-1 w-20 accent-sky-500"
            />

            <div className="relative">
              <button
                type="button"
                onClick={() => setShowQuality((s) => !s)}
                className="rounded px-2 py-1 hover:bg-white/10"
                title="Playback mode / quality"
              >
                {tier === 'transcode' ? quality : tier === 'remux' ? 'Remux' : 'Auto'}
              </button>
              {showQuality ? (
                <div className="absolute bottom-full right-0 z-30 mb-1 w-44 rounded-lg border border-zinc-700 bg-zinc-900 p-1 shadow-xl">
                  <div className="px-2 py-1 text-[10px] uppercase tracking-wider text-zinc-500">Mode</div>
                  {(['auto', 'remux', 'transcode'] as StreamMode[]).map((m) => (
                    <button
                      key={m}
                      type="button"
                      onClick={() => {
                        patch({ mode: m });
                        seekTarget.current = time;
                        setSrcKey(`${m}-${time}`);
                        setShowQuality(false);
                      }}
                      className={`block w-full rounded px-2 py-1 text-left capitalize hover:bg-zinc-800 ${
                        viewer.mode === m ? 'text-sky-400' : ''
                      }`}
                    >
                      {m}
                    </button>
                  ))}
                  <div className="mt-1 px-2 py-1 text-[10px] uppercase tracking-wider text-zinc-500">Quality</div>
                  {QUALITIES.map((q) => (
                    <button
                      key={q}
                      type="button"
                      onClick={() => {
                        patch({ quality: q, mode: 'transcode' });
                        seekTarget.current = time;
                        setSrcKey(`${q}-${time}`);
                        setShowQuality(false);
                      }}
                      className={`block w-full rounded px-2 py-1 text-left hover:bg-zinc-800 ${
                        quality === q && viewer.mode === 'transcode' ? 'text-sky-400' : ''
                      }`}
                    >
                      {q}
                    </button>
                  ))}
                </div>
              ) : null}
            </div>

            <button
              type="button"
              onClick={() => {
                const v = videoRef.current;
                if (!v) return;
                if (document.pictureInPictureElement) void document.exitPictureInPicture();
                else void v.requestPictureInPicture().catch(() => undefined);
              }}
              className="rounded p-1.5 hover:bg-white/10"
              title="Picture in Picture"
            >
              <PictureInPicture2 size={15} />
            </button>
            <button
              type="button"
              onClick={toggleFullscreen}
              className="rounded p-1.5 hover:bg-white/10"
              title="Fullscreen (F)"
            >
              {fullscreen ? <Minimize size={15} /> : <Maximize size={15} />}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
