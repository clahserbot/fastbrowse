import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronLeft,
  ChevronRight,
  Download,
  FlipHorizontal2,
  FlipVertical2,
  Info,
  Loader2,
  Maximize2,
  RotateCcw,
  RotateCw,
  Sparkles,
  X,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import type { Entry, ProbeInfo } from '../../types';
import { api, url } from '../../lib/api';
import { cachedThumb, loadThumb, prefetchThumb } from '../../lib/thumbLoader';
import { clamp, formatBytes, formatDateTime, hasThumb, isImageKind, thumbSizeFor } from '../../lib/format';
import { isIdentity, transformCss, useTransform } from '../../lib/transforms';
import { useViewerState } from '../../hooks/useViewerState';
import { Thumb } from '../Thumb';

interface Props {
  entry: Entry;
  items: Entry[];
  tabId?: string;
  onNavigate?: (entry: Entry) => void;
  onClose?: () => void;
}

const PREFETCH_OFFSETS = [-1, 1, 2];

function isPhoto(e: Entry): boolean {
  return !e.is_dir && isImageKind(e.kind);
}

const Histogram: React.FC<{ src: string }> = ({ src }) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    let alive = true;
    const img = new Image();
    img.onload = () => {
      if (!alive) return;
      const c = document.createElement('canvas');
      c.width = 128;
      c.height = 96;
      const ctx = c.getContext('2d');
      if (!ctx) return;
      ctx.drawImage(img, 0, 0, 128, 96);
      let data: Uint8ClampedArray;
      try {
        data = ctx.getImageData(0, 0, 128, 96).data;
      } catch {
        return;
      }
      const r = new Uint32Array(256);
      const g = new Uint32Array(256);
      const b = new Uint32Array(256);
      for (let i = 0; i < data.length; i += 4) {
        r[data[i]]++;
        g[data[i + 1]]++;
        b[data[i + 2]]++;
      }
      let max = 1;
      for (let i = 1; i < 255; i++) max = Math.max(max, r[i], g[i], b[i]);
      const out = canvasRef.current;
      const octx = out?.getContext('2d');
      if (!out || !octx) return;
      const w = out.width;
      const h = out.height;
      octx.clearRect(0, 0, w, h);
      const draw = (hist: Uint32Array, color: string) => {
        octx.beginPath();
        octx.moveTo(0, h);
        for (let i = 0; i < 256; i++) {
          const v = Math.min(1, hist[i] / max);
          octx.lineTo((i / 255) * w, h - v * (h - 2));
        }
        octx.lineTo(w, h);
        octx.closePath();
        octx.fillStyle = color;
        octx.fill();
      };
      octx.globalCompositeOperation = 'screen';
      draw(r, 'rgba(248,113,113,0.75)');
      draw(g, 'rgba(74,222,128,0.75)');
      draw(b, 'rgba(96,165,250,0.75)');
      octx.globalCompositeOperation = 'source-over';
    };
    img.src = src;
    return () => {
      alive = false;
    };
  }, [src]);

  return <canvas ref={canvasRef} width={248} height={72} className="h-[72px] w-full rounded bg-zinc-900/60" />;
};

export const PhotoViewer: React.FC<Props> = ({ entry, items, tabId, onNavigate, onClose }) => {
  const [viewer, patch] = useViewerState(tabId);
  // Rotate / mirror / tilt are remembered per file (they survive tab switches
  // and reloads); zoom and pan stay per viewer session.
  const [xf, patchXf, resetXf] = useTransform(entry.path);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const [thumb, setThumb] = useState<string | null>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [original, setOriginal] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [probe, setProbe] = useState<ProbeInfo | null>(null);
  const [livePlaying, setLivePlaying] = useState(false);
  const [showInfo, setShowInfo] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const pointers = useRef<Map<number, { x: number; y: number }>>(new Map());
  const pinchDist = useRef<number | null>(null);
  const dragStart = useRef<{ x: number; y: number; px: number; py: number } | null>(null);
  const stripRef = useRef<HTMLDivElement | null>(null);

  const photos = useMemo(() => items.filter((e) => hasThumb(e) && !e.is_dir), [items]);
  const files = useMemo(() => items.filter((e) => !e.is_dir), [items]);
  const index = useMemo(() => files.findIndex((e) => e.path === entry.path), [files, entry.path]);

  const go = useCallback(
    (delta: number) => {
      if (!onNavigate || files.length === 0) return;
      const next = files[(index + delta + files.length) % files.length];
      if (next) onNavigate(next);
    },
    [onNavigate, files, index],
  );

  // Stage 1: the already-cached thumbnail paints immediately (zero black flash).
  useEffect(() => {
    setOriginal(false);
    setError(null);
    setPan({ x: 0, y: 0 });
    patch({ zoom: 1 });
    const t = url.thumb(entry.path, entry.ver, 'lg', 'high');
    const hit = cachedThumb(t);
    if (hit) {
      setThumb(hit);
      return;
    }
    setThumb(null);
    const ctrl = new AbortController();
    let alive = true;
    loadThumb(t, 0, ctrl.signal).then(
      (b) => alive && setThumb(b),
      () => undefined,
    );
    return () => {
      alive = false;
      ctrl.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entry.path, entry.ver]);

  // Stage 2: the 2048px WebP preview.
  useEffect(() => {
    const p = url.preview(entry.path, entry.ver, 2048);
    const hit = cachedThumb(p);
    if (hit) {
      setPreview(hit);
      return;
    }
    setPreview(null);
    const ctrl = new AbortController();
    let alive = true;
    loadThumb(p, 0, ctrl.signal).then(
      (b) => {
        if (alive) {
          setPreview(b);
          setError(null);
        }
      },
      (err) => {
        if (!alive) return;
        if (err instanceof DOMException && err.name === 'AbortError') return;
        setError(err instanceof Error ? err.message : String(err));
      },
    );
    return () => {
      alive = false;
      ctrl.abort();
    };
  }, [entry.path, entry.ver]);

  // Background prefetch of the neighbours so flipping is instantaneous.
  useEffect(() => {
    if (!onNavigate) return;
    for (const off of PREFETCH_OFFSETS) {
      const n = files[index + off];
      if (!n) continue;
      if (isPhoto(n)) {
        prefetchThumb(url.thumb(n.path, n.ver, 'lg', 'high'), 50);
        const p = url.preview(n.path, n.ver, 2048);
        if (!cachedThumb(p)) {
          void loadThumb(p, 1_000_000, new AbortController().signal).catch(() => undefined);
        }
      } else if (hasThumb(n) && !n.is_dir) {
        prefetchThumb(url.thumb(n.path, n.ver, 'lg', 'high'), 60);
      }
    }
  }, [files, index, onNavigate]);

  // Metadata (EXIF, Live Photo pairing).
  useEffect(() => {
    if (!showInfo && !entry.live) return;
    const ctrl = new AbortController();
    void api
      .probe(entry.path, ctrl.signal)
      .then(setProbe)
      .catch(() => setProbe(null));
    return () => ctrl.abort();
  }, [entry.path, entry.live, showInfo]);

  // Live zoom for the wheel handler (non-passive so the page never scrolls).
  const zoomRef = useRef(viewer.zoom);
  zoomRef.current = viewer.zoom;

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const factor = Math.exp(-e.deltaY * 0.0016);
      const rect = el.getBoundingClientRect();
      const cx = e.clientX - (rect.left + rect.width / 2);
      const cy = e.clientY - (rect.top + rect.height / 2);
      const cur = zoomRef.current;
      const next = clamp(cur * factor, 0.2, 16);
      const ratio = next / cur;
      setPan((p) => ({ x: cx - (cx - p.x) * ratio, y: cy - (cy - p.y) * ratio }));
      patch({ zoom: next });
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [patch]);

  // Container size: a quarter-turn swaps the fit constraints so the rotated
  // photo still fits on screen instead of being clipped.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setBox({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    setBox({ w: el.clientWidth, h: el.clientHeight });
    return () => ro.disconnect();
  }, []);

  const onPointerDown = (e: React.PointerEvent) => {
    // A gesture that starts on a control (the prev/next arrows) belongs to
    // that control. Capturing the pointer here would retarget the follow-up
    // click to the container and the button would never fire.
    const target = e.target as Element | null;
    if (target?.closest?.('button, a, input, select, textarea, label')) return;
    pointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    if (pointers.current.size === 2) {
      const [a, b] = [...pointers.current.values()];
      pinchDist.current = Math.hypot(a.x - b.x, a.y - b.y);
      return;
    }
    dragStart.current = { x: e.clientX, y: e.clientY, px: pan.x, py: pan.y };
  };

  const onPointerMove = (e: React.PointerEvent) => {
    const prev = pointers.current.get(e.pointerId);
    if (!prev) return;
    pointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pointers.current.size === 2 && pinchDist.current) {
      const [a, b] = [...pointers.current.values()];
      const dist = Math.hypot(a.x - b.x, a.y - b.y);
      const ratio = dist / pinchDist.current;
      pinchDist.current = dist;
      patch({ zoom: clamp(viewer.zoom * ratio, 0.2, 16) });
      return;
    }
    const d = dragStart.current;
    if (d && viewer.zoom > 1) {
      setPan({ x: d.px + (e.clientX - d.x), y: d.py + (e.clientY - d.y) });
    }
  };

  const onPointerUp = (e: React.PointerEvent) => {
    pointers.current.delete(e.pointerId);
    if (pointers.current.size < 2) pinchDist.current = null;
    const d = dragStart.current;
    dragStart.current = null;
    if (d && viewer.zoom <= 1 && onNavigate) {
      const dx = e.clientX - d.x;
      if (Math.abs(dx) > 90 && Math.abs(e.clientY - d.y) < 60) go(dx < 0 ? 1 : -1);
    }
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    switch (e.key) {
      case 'ArrowLeft':
        e.preventDefault();
        go(-1);
        break;
      case 'ArrowRight':
        e.preventDefault();
        go(1);
        break;
      case '+':
      case '=':
        patch({ zoom: clamp(viewer.zoom * 1.25, 0.2, 16) });
        break;
      case '-':
        patch({ zoom: clamp(viewer.zoom / 1.25, 0.2, 16) });
        break;
      case '0':
        patch({ zoom: 1 });
        setPan({ x: 0, y: 0 });
        break;
      case 'r':
      case 'R':
        patchXf({ rotate: xf.rotate + (e.shiftKey ? 3 : 1) });
        break;
      case 'i':
      case 'I':
        setShowInfo((s) => !s);
        break;
      case 'Escape':
        onClose?.();
        break;
      default:
        break;
    }
  };

  // Keep the filmstrip centred on the current photo.
  useEffect(() => {
    const el = stripRef.current?.querySelector<HTMLElement>('[data-current="true"]');
    el?.scrollIntoView({ block: 'nearest', inline: 'center' });
  }, [entry.path]);

  const live = probe?.live ?? entry.live;
  const displaySrc = original ? url.raw(entry.path, entry.ver) : (preview ?? thumb);
  const loading = !preview && !error;

  return (
    <div className="flex h-full min-h-0 w-full flex-col bg-zinc-950 text-zinc-100" tabIndex={0} onKeyDown={onKeyDown}>
      <div className="flex h-9 shrink-0 items-center gap-1 overflow-x-auto whitespace-nowrap border-b border-zinc-800 bg-zinc-900/80 px-2 text-xs">
        <span className="min-w-0 flex-1 truncate" title={entry.path}>
          {entry.name}
          <span className="ml-2 text-zinc-500">
            {index >= 0 ? `${index + 1} / ${files.length}` : ''}
            {probe?.width && probe?.height ? ` · ${probe.width}×${probe.height}` : ''}
            {` · ${formatBytes(entry.size)}`}
          </span>
        </span>
        {live ? (
          <button
            type="button"
            onMouseDown={() => setLivePlaying(true)}
            onMouseUp={() => setLivePlaying(false)}
            onMouseLeave={() => setLivePlaying(false)}
            onTouchStart={() => setLivePlaying(true)}
            onTouchEnd={() => setLivePlaying(false)}
            className={`flex items-center gap-1 rounded px-2 py-1 ${
              livePlaying ? 'bg-amber-500 text-black' : 'bg-amber-500/20 text-amber-400'
            }`}
            title="Hold to play the Live Photo clip"
          >
            <Sparkles size={12} /> LIVE
          </button>
        ) : null}
        <button
          type="button"
          onClick={() => patch({ zoom: clamp(viewer.zoom / 1.25, 0.2, 16) })}
          className="rounded p-1.5 hover:bg-zinc-800"
          title="Zoom out (-)"
        >
          <ZoomOut size={14} />
        </button>
        <span className="w-12 text-center tabular-nums text-zinc-400">{Math.round(viewer.zoom * 100)}%</span>
        <button
          type="button"
          onClick={() => patch({ zoom: clamp(viewer.zoom * 1.25, 0.2, 16) })}
          className="rounded p-1.5 hover:bg-zinc-800"
          title="Zoom in (+)"
        >
          <ZoomIn size={14} />
        </button>
        <button
          type="button"
          onClick={() => {
            patch({ zoom: 1 });
            setPan({ x: 0, y: 0 });
          }}
          className="rounded px-2 py-1 hover:bg-zinc-800"
          title="Fit to screen (0)"
        >
          Fit
        </button>
        <button
          type="button"
          onClick={() => patchXf({ rotate: xf.rotate + 3 })}
          className="shrink-0 rounded p-1.5 hover:bg-zinc-800"
          title="Rotate left (Shift+R)"
        >
          <RotateCcw size={14} />
        </button>
        <button
          type="button"
          onClick={() => patchXf({ rotate: xf.rotate + 1 })}
          className="shrink-0 rounded p-1.5 hover:bg-zinc-800"
          title="Rotate right (R)"
        >
          <RotateCw size={14} />
        </button>
        <button
          type="button"
          onClick={() => patchXf({ flipH: !xf.flipH })}
          className={`shrink-0 rounded p-1.5 hover:bg-zinc-800 ${xf.flipH ? 'text-sky-400' : ''}`}
          title="Mirror horizontally"
        >
          <FlipHorizontal2 size={14} />
        </button>
        <button
          type="button"
          onClick={() => patchXf({ flipV: !xf.flipV })}
          className={`shrink-0 rounded p-1.5 hover:bg-zinc-800 ${xf.flipV ? 'text-sky-400' : ''}`}
          title="Mirror vertically"
        >
          <FlipVertical2 size={14} />
        </button>
        <label className="flex shrink-0 items-center gap-1 px-1 text-[11px] text-zinc-400" title="Tilt (-45°…45°)">
          <span>Tilt</span>
          <input
            type="range"
            min={-45}
            max={45}
            step={1}
            value={xf.tilt}
            onChange={(e) => patchXf({ tilt: Number(e.target.value) })}
            className="h-1 w-16 accent-sky-500"
          />
          <span className="w-8 tabular-nums">{xf.tilt}°</span>
        </label>
        {!isIdentity(xf) ? (
          <button
            type="button"
            onClick={resetXf}
            className="shrink-0 rounded px-2 py-1 text-[11px] text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
            title="Reset rotation / mirror / tilt"
          >
            Reset
          </button>
        ) : null}
        <button
          type="button"
          onClick={() => setOriginal((o) => !o)}
          className={`flex items-center gap-1 rounded px-2 py-1 ${
            original ? 'bg-sky-500 text-white' : 'hover:bg-zinc-800'
          }`}
          title="Load the untouched original for pixel peeping"
        >
          <Maximize2 size={13} /> {original ? 'Original' : '100%'}
        </button>
        <a
          href={url.raw(entry.path, entry.ver, true)}
          download={entry.name}
          className="rounded p-1.5 hover:bg-zinc-800"
          title="Download original"
        >
          <Download size={14} />
        </a>
        <button
          type="button"
          onClick={() => setShowInfo((s) => !s)}
          className={`shrink-0 rounded p-1.5 hover:bg-zinc-800 ${showInfo ? 'text-sky-400' : ''}`}
          title="EXIF / histogram (I)"
        >
          <Info size={14} />
        </button>
        {onClose ? (
          <button
            type="button"
            onClick={onClose}
            className="ml-1 shrink-0 rounded p-1.5 text-zinc-400 hover:bg-rose-600 hover:text-white"
            title="Close (Esc)"
            aria-label="Close viewer"
          >
            <X size={15} />
          </button>
        ) : null}
      </div>

      <div className="relative flex min-h-0 flex-1">
        <div
          ref={containerRef}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onDoubleClick={() => {
            const next = viewer.zoom > 1 ? 1 : 2.5;
            patch({ zoom: next });
            if (next === 1) setPan({ x: 0, y: 0 });
          }}
          style={{ touchAction: 'none' }}
          className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden"
        >
          {displaySrc ? (
            <img
              src={displaySrc}
              alt={entry.name}
              draggable={false}
              onError={() => {
                if (original) {
                  setOriginal(false);
                  setError('This format cannot be shown natively — keeping the WebP preview.');
                }
              }}
              style={{
                transform: `translate(${pan.x}px, ${pan.y}px) scale(${viewer.zoom}) ${transformCss(xf)}`,
                transformOrigin: 'center center',
                willChange: 'transform',
                // After a quarter-turn the box is swapped, so the fit limits swap too.
                maxWidth: xf.rotate % 2 === 1 && box.h > 0 ? `${box.h}px` : '100%',
                maxHeight: xf.rotate % 2 === 1 && box.w > 0 ? `${box.w}px` : '100%',
              }}
              className={`max-h-full max-w-full select-none object-contain transition-opacity duration-150 ${
                preview || original ? 'opacity-100' : 'opacity-90'
              }`}
            />
          ) : null}

          {live && livePlaying ? (
            <video
              src={url.raw(live)}
              autoPlay
              loop
              muted
              playsInline
              className="absolute inset-0 h-full w-full object-contain"
            />
          ) : null}

          {loading ? (
            <div className="pointer-events-none absolute bottom-3 left-3 flex items-center gap-2 rounded-full bg-black/60 px-2 py-1 text-[11px] text-zinc-300">
              <Loader2 size={12} className="animate-spin" /> decoding…
            </div>
          ) : null}
          {error ? (
            <div className="absolute bottom-3 left-1/2 -translate-x-1/2 rounded-full bg-rose-600/90 px-3 py-1 text-xs">
              {error}
            </div>
          ) : null}

          {onNavigate ? (
            <>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  go(-1);
                }}
                className="absolute left-3 top-1/2 z-10 -translate-y-1/2 rounded-full bg-black/45 p-2.5 text-zinc-100 shadow-lg transition-colors hover:bg-black/80"
                title="Previous (←)"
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
                title="Next (→)"
                aria-label="Next file"
              >
                <ChevronRight size={20} />
              </button>
            </>
          ) : null}
        </div>

        {showInfo ? (
          <aside className="w-72 shrink-0 overflow-y-auto border-l border-zinc-800 bg-zinc-900/90 p-3 text-xs">
            <div className="mb-2 font-semibold">EXIF</div>
            {displaySrc ? (
              <div className="mb-3">
                <Histogram src={displaySrc} />
                <div className="mt-1 text-[10px] text-zinc-500">RGB histogram of the displayed image</div>
              </div>
            ) : null}
            <dl className="space-y-1">
              {[
                ['Camera', probe?.exif?.camera],
                ['Lens', probe?.exif?.lens],
                ['Taken', probe?.exif?.taken],
                ['ISO', probe?.exif?.iso],
                ['Aperture', probe?.exif?.aperture],
                ['Shutter', probe?.exif?.shutter],
                ['Focal', probe?.exif?.focal],
                ['Modified', formatDateTime(entry.mtime)],
                ['Size', formatBytes(entry.size)],
                ['Path', `/${entry.path}`],
              ]
                .filter(([, v]) => !!v)
                .map(([k, v]) => (
                  <div key={k as string} className="grid grid-cols-[80px_minmax(0,1fr)] gap-2">
                    <dt className="text-zinc-500">{k}</dt>
                    <dd className="break-words">{v}</dd>
                  </div>
                ))}
            </dl>
          </aside>
        ) : null}
      </div>

      {onNavigate && photos.length > 1 ? (
        <div
          ref={stripRef}
          className="flex h-20 shrink-0 items-center gap-1 overflow-x-auto border-t border-zinc-800 bg-zinc-900/80 px-2"
        >
          {photos.map((p) => (
            <button
              key={p.path}
              type="button"
              data-current={p.path === entry.path ? 'true' : 'false'}
              onClick={() => onNavigate(p)}
              className={`h-14 w-14 shrink-0 overflow-hidden rounded ${
                p.path === entry.path ? 'ring-2 ring-sky-400' : 'opacity-60 hover:opacity-100'
              }`}
              title={p.name}
            >
              <Thumb entry={p} size={thumbSizeFor(56)} priority={Math.abs(photos.indexOf(p) - photos.indexOf(entry)) * 10} scrub={false} className="h-full w-full" iconSize={16} />
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
};
