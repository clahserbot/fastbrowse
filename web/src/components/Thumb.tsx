import React, { useCallback, useEffect, useRef, useState } from 'react';
import type { Entry, ThumbSize } from '../types';
import { url } from '../lib/api';
import { cachedThumb, loadThumb, prefetchThumb } from '../lib/thumbLoader';
import { hasThumb } from '../lib/format';
import { EntryIcon } from './Icon';

interface Props {
  entry: Entry;
  size: ThumbSize;
  /** Distance metric: smaller loads sooner. */
  priority?: number;
  /** Folder collages are background work unless the tile is on screen. */
  folderPriority?: 'high' | 'low';
  className?: string;
  /** Enable the 5-frame hover scrub sprite on videos. */
  scrub?: boolean;
  /** Rendered when there is no thumbnail at all (documents, archives …). */
  iconSize?: number;
}

const SPRITE_FRAMES = 5;

export const Thumb: React.FC<Props> = ({
  entry,
  size,
  priority = 0,
  folderPriority = 'high',
  className = '',
  scrub = true,
  iconSize = 28,
}) => {
  const supported = hasThumb(entry);
  // Priority changes on every scroll; keeping it in a ref means scrolling never
  // tears down and re-queues a load that is already in flight.
  const priorityRef = useRef(priority);
  priorityRef.current = priority;
  // Same for the folder lane: flipping it would change the URL and restart the
  // request every time the first visible row changes.
  const folderPriorityRef = useRef(folderPriority);
  folderPriorityRef.current = folderPriority;

  const src = !supported
    ? null
    : entry.is_dir
      ? url.folderThumb(entry.path, entry.ver, folderPriorityRef.current)
      : url.thumb(entry.path, entry.ver, size, 'high');

  const [blob, setBlob] = useState<string | null>(() => (src ? cachedThumb(src) : null));
  const [failed, setFailed] = useState(false);
  const [sprite, setSprite] = useState<string | null>(null);
  const [frame, setFrame] = useState(0);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const aliveRef = useRef(true);
  const spriteCtrl = useRef<AbortController | null>(null);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      spriteCtrl.current?.abort();
      spriteCtrl.current = null;
    };
  }, []);

  useEffect(() => {
    // A new source (file changed under the tile) invalidates any hover sprite.
    spriteCtrl.current?.abort();
    spriteCtrl.current = null;
    setSprite(null);
    setFrame(0);
    if (!src) {
      setBlob(null);
      return;
    }
    const hit = cachedThumb(src);
    if (hit) {
      setBlob(hit);
      setFailed(false);
      return;
    }
    setBlob(null);
    setFailed(false);
    const ctrl = new AbortController();
    let alive = true;
    loadThumb(src, priorityRef.current, ctrl.signal).then(
      (b) => {
        if (alive) {
          setBlob(b);
          setFailed(false);
        }
      },
      (err) => {
        if (!alive) return;
        if (err instanceof DOMException && err.name === 'AbortError') return;
        setFailed(true);
      },
    );
    return () => {
      alive = false;
      ctrl.abort();
    };
  }, [src]);

  const canScrub = scrub && entry.kind === 'video' && !failed;

  const onEnter = useCallback(() => {
    if (!canScrub) return;
    const u = url.sprite(entry.path, entry.ver);
    const hit = cachedThumb(u);
    if (hit) {
      setSprite(hit);
      return;
    }
    // One sprite request per tile: hovering repeatedly never stacks fetches, and
    // unmounting the tile (scrolling away) aborts the request, which also
    // cancels the server-side FFmpeg job.
    if (spriteCtrl.current) return;
    const ctrl = new AbortController();
    spriteCtrl.current = ctrl;
    loadThumb(u, 5, ctrl.signal)
      .then(
        (b) => {
          if (aliveRef.current && !ctrl.signal.aborted) setSprite(b);
        },
        () => undefined,
      )
      .finally(() => {
        if (spriteCtrl.current === ctrl) spriteCtrl.current = null;
      });
  }, [canScrub, entry.path, entry.ver]);

  const onMove = useCallback((e: React.MouseEvent<HTMLDivElement>) => {
    const box = boxRef.current;
    if (!box) return;
    const r = box.getBoundingClientRect();
    const rel = Math.min(0.999, Math.max(0, (e.clientX - r.left) / Math.max(1, r.width)));
    setFrame(Math.floor(rel * SPRITE_FRAMES));
  }, []);

  if (!supported || failed) {
    return (
      <div
        className={`flex items-center justify-center bg-zinc-200/60 dark:bg-zinc-800/60 ${className}`}
        title={entry.name}
      >
        <EntryIcon entry={entry} size={iconSize} />
      </div>
    );
  }

  return (
    <div
      ref={boxRef}
      className={`relative overflow-hidden bg-zinc-200/60 dark:bg-zinc-800/60 ${className}`}
      onMouseEnter={onEnter}
      onMouseMove={canScrub ? onMove : undefined}
      onMouseLeave={() => setFrame(0)}
    >
      {blob ? (
        <img
          src={blob}
          alt=""
          draggable={false}
          decoding="async"
          className="h-full w-full object-cover"
        />
      ) : (
        <div className="h-full w-full animate-pulse bg-zinc-300/40 dark:bg-zinc-700/30" />
      )}
      {sprite && frame > 0 ? (
        <div
          className="absolute inset-0 bg-no-repeat"
          style={{
            backgroundImage: `url(${sprite})`,
            backgroundSize: `${SPRITE_FRAMES * 100}% 100%`,
            backgroundPositionX: `${(frame / (SPRITE_FRAMES - 1)) * 100}%`,
          }}
        />
      ) : null}
    </div>
  );
};

/** Warm the thumb cache for neighbours (filmstrip / next photo prefetch). */
export function prefetchEntryThumb(entry: Entry, size: ThumbSize): void {
  if (!hasThumb(entry) || entry.is_dir) return;
  prefetchThumb(url.thumb(entry.path, entry.ver, size, 'high'));
}
