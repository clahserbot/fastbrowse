# fastbrowse

Ultra-fast, self-hosted media & file explorer: **one static Rust binary** (`axum` + `tokio`)
with an embedded **React + TypeScript + Vite + Tailwind** frontend.

* **Sub-50 ms directory navigation** — listings are served from a WAL-mode SQLite index plus an
  in-memory LRU; recursive folder sizes never block a listing.
* **Sub-100 ms photo opening** — thumbnails and 2048 px WebP previews come from a three-tier cache
  (browser → RAM → sharded disk) with request coalescing.
* **Every video plays** — direct play, zero-CPU remux, or hardware/ultrafast transcode, chosen
  automatically from a cached `ffprobe` plan (iOS `.mov`/HEVC/HDR, `.mkv`, ProRes, WMV …).
* **60–120 fps scrolling over 50 000+ entries** — strictly virtualised grid/gallery/list with a
  priority thumbnail queue and `AbortController` cancellation of off-screen work.
* **Zero server starvation** — interactive requests run on an unthrottled lane; thumbnail work is
  confined to separate high/low priority pools and is cancelled the moment the client aborts.

---

## 1. Dependencies (Ubuntu 22.04 / 24.04)

```bash
sudo apt update
sudo apt install -y \
  build-essential pkg-config curl ca-certificates git \
  ffmpeg \
  libturbojpeg0-dev \
  libheif-dev libheif1 heif-examples \
  libde265-dev libaom-dev libx265-dev \
  mesa-va-drivers vainfo intel-media-va-driver-non-free \
  libva2 libva-dev
```

* `ffmpeg` / `ffprobe` are **required** for video thumbnails, sprites, probing, remuxing and
  transcoding. Verify with `ffmpeg -version` and `ffprobe -version`.
* `libturbojpeg0-dev` is optional but strongly recommended: `build.rs` detects it and links the
  **static** `libturbojpeg.a`, enabling shrink-on-load JPEG decoding (the downscale happens inside
  the IDCT). Measured on a 12 MP photo: `sm` thumbnail 40 ms vs ~95 ms, `md` 47 ms vs ~120 ms,
  `lg` 85 ms vs ~190 ms — and with a *higher* quality result (Lanczos3 from the reduced decode
  scores 44–49 dB against a full-resolution reference, where the old full-decode + bilinear path
  scored 36–41 dB). Without the library the build still succeeds and falls back to the portable
  `zune-jpeg` decoder automatically.
* `libheif-dev` is optional and only needed for the native `heif` cargo feature
  (`CARGO_FEATURES=heif ./build.sh`); without it HEIC/HEIF is decoded through `heif-convert`
  (from `heif-examples`) or FFmpeg.
* `mesa-va-drivers` + `vainfo` provide VAAPI on Intel/AMD GPUs; `intel-media-va-driver-non-free`
  adds QSV/VAAPI profiles for newer Intel iGPUs. NVIDIA users need the proprietary driver
  (`nvidia-utils-XXX` → `nvidia-smi`).
* SQLite is bundled (`rusqlite` `bundled` feature) and TLS uses `rustls`, so **no** `libsqlite3-dev`
  and **no** `libssl-dev` are required.

### Rust + Node

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"
rustup toolchain install stable      # rustc >= 1.82

# Node.js 20 LTS (frontend build only — the runtime binary needs neither)
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt install -y nodejs
```

---

## 2. Build

```bash
./build.sh                         # web/dist + optimised binary -> ./target/release/fastbrowse
CARGO_FEATURES=heif ./build.sh     # same, with native libheif HEIC decoding
SKIP_WEB=1 ./build.sh              # backend only (reuses existing web/dist)
```

`build.sh` runs `npm run build` in `web/` (type-checks with `tsc --noEmit`, then Vite), pre-compresses
`web/dist` into `.br`/`.gz` siblings (Node's built-in zlib — no extra packages), and then runs
`cargo build --release`. The release profile uses `opt-level = 3`, `lto = "thin"`,
`codegen-units = 1`, `strip = true` and `panic = "abort"`, and the frontend `dist/` is embedded with
`rust-embed` (pre-compressed `.br`/`.gz` variants are served when the client accepts them).

---

## 3. Run

```bash
./target/release/fastbrowse --root /srv/media
```

```
fastbrowse 1.0.0
Ultra-fast self-hosted media & file explorer

Options:
  -r, --root <PATH>            Root directory to serve [required]
  -a, --address <IP>           Bind IP [default: 0.0.0.0]
  -p, --port <PORT>            Bind port [default: 8080]
      --cache-dir <PATH>       Persistent L2 disk cache + SQLite index [default: /var/cache/fastbrowse]
      --ram-cache-mb <N>       L1 in-memory LRU budget in MiB [default: 256]
      --disk-cache-gb <N>      L2 disk cache quota in GiB [default: 10]
      --thumb-workers <N>      Max concurrent CPU/FFmpeg thumbnail workers [default: max(2, cpus/2)]
      --prewarm                Low-priority background indexer / thumbnail pre-warmer
      --tls-self-signed        HTTPS + HTTP/2 with an auto-generated certificate
      --tls-cert <PATH>        PEM certificate chain (use with --tls-key)
      --tls-key <PATH>         PEM private key
      --read-only [<BOOL>]     Prohibit mutations [default: true]
      --hwaccel <auto|vaapi|nvdec|qsv|none>  Hardware decode/transcode probe [default: auto]
```

### TLS / HTTP/2

```bash
# self-signed (accept the warning once) — HTTP/2 multiplexing, no 6-connection limit
./target/release/fastbrowse -r /srv/media --tls-self-signed -p 8443

# real certificate
./target/release/fastbrowse -r /srv/media --tls-cert /etc/ssl/fullchain.pem --tls-key /etc/ssl/privkey.pem -p 443
```

Plain HTTP (no TLS flags) is fully supported and uses HTTP/1.1 keep-alive.

### Wrapper script — `/usr/bin/browse`

```bash
sudo tee /usr/bin/browse >/dev/null <<'EOF'
#!/usr/bin/env bash
# fastbrowse launcher.
#   browse                     serve /srv/media on :8080
#   browse /data/photos        serve another root
#   browse /data --prewarm --tls-self-signed   extra flags pass straight through
#   browse --help              fastbrowse's own help
# Env overrides: PORT, CACHE_DIR, RAM_CACHE_MB, DISK_CACHE_GB, HWACCEL
set -euo pipefail
BIN=/opt/fastbrowse/target/release/fastbrowse
if [ $# -gt 0 ] && [ "${1#-}" = "$1" ]; then
  ROOT="$1"; shift
else
  ROOT=/srv/media
fi
exec "$BIN" \
  --root "$ROOT" \
  --address 0.0.0.0 \
  --port "${PORT:-8080}" \
  --cache-dir "${CACHE_DIR:-/var/cache/fastbrowse}" \
  --ram-cache-mb "${RAM_CACHE_MB:-256}" \
  --disk-cache-gb "${DISK_CACHE_GB:-10}" \
  --hwaccel "${HWACCEL:-auto}" \
  --read-only \
  "$@"
EOF
sudo chmod +x /usr/bin/browse
```

### systemd service — `/etc/systemd/system/fastbrowse.service`

```ini
[Unit]
Description=fastbrowse — ultra-fast media & file explorer
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=www-data
Group=www-data
# Adjust to the account that can read your media.
ExecStart=/opt/fastbrowse/target/release/fastbrowse \
    --root /srv/media \
    --address 0.0.0.0 \
    --port 8080 \
    --cache-dir /var/cache/fastbrowse \
    --ram-cache-mb 512 \
    --disk-cache-gb 20 \
    --thumb-workers 6 \
    --hwaccel auto \
    --read-only \
    --prewarm
Restart=on-failure
RestartSec=3
LimitNOFILE=65535
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=/var/cache/fastbrowse
ReadOnlyPaths=/srv/media
# Optional GPU access for VAAPI / NVENC:
# SupplementaryGroups=render video
# DeviceAllow=/dev/dri/renderD128 rw

[Install]
WantedBy=multi-user.target
```

```bash
sudo install -d -o www-data -g www-data /var/cache/fastbrowse
sudo systemctl daemon-reload && sudo systemctl enable --now fastbrowse
journalctl -u fastbrowse -f
```

---

## 4. Hardware acceleration

`--hwaccel auto` probes VAAPI → NVDEC/NVENC → QSV at startup and falls back to CPU
(`libx264 -preset ultrafast -tune zerolatency`). The detected encoder shows up in `/api/stats` and in
the performance HUD (`Shift + P`).

```bash
# what FFmpeg can use
ffmpeg -hide_banner -hwaccels
ffmpeg -hide_banner -encoders 2>/dev/null | grep -E 'h264_(vaapi|nvenc|qsv)|hevc_(vaapi|nvenc|qsv)'

# Intel / AMD VAAPI
vainfo | head -30
ls -l /dev/dri/renderD*

# NVIDIA
nvidia-smi
ffmpeg -hide_banner -f lavfi -i testsrc2=size=1280x720:rate=30 -t 2 \
       -c:v h264_nvenc -f null - && echo "NVENC OK"

# Quick end-to-end VAAPI check
ffmpeg -hide_banner -f lavfi -i testsrc2=size=1280x720:rate=30 -t 2 \
       -vaapi_device /dev/dri/renderD128 -vf 'format=nv12,hwupload' \
       -c:v h264_vaapi -f null - && echo "VAAPI OK"
```

The `www-data` user must be in the `render` (and `video`) group for `/dev/dri` access.

---

## 5. Architecture

```
src/
  main.rs        startup: CLI → state → HTTP server + background workers
  cli.rs         clap interface
  security.rs    canonicalisation + `starts_with(canonical_root)` on every endpoint
  state.rs       shared AppState (caches, lanes, index, watcher, hwaccel)
  lanes.rs       priority lanes, cancellation tokens, drop guards
  cache.rs       L1 (moka) + L2 (sharded disk, atomic rename) + singleflight
  index.rs       SQLite WAL index, notify watcher, background indexer
  util.rs        natural sort, mime, hashing, helpers
  types.rs       JSON contracts shared with the frontend
  assets.rs      rust-embed frontend serving (br/gzip, immutable caching)
  server.rs      axum router, HTTP/1.1 + TLS/HTTP/2 (axum-server + rustls)
  api/           fs.rs (list/tree/search/folder-stats/events/stats),
                 media.rs (thumb/sprite/folder-thumb/preview/probe/meta-batch/archive-list),
                 stream.rs (raw + remux/transcode), download.rs (streaming tar/zip)
  media/         image.rs (RAW preview → shrink-on-load → ffmpeg), video.rs (ffprobe, thumbs,
                 sprites, remux, transcode), folder.rs (2×2 mosaic), archive.rs (peek + zip/tar)
web/             React + TS + Vite + Tailwind + Zustand + @tanstack/react-virtual
```

### Work lanes

| Lane | Traffic | Budget |
| --- | --- | --- |
| 0 — interactive | `/api/list`, `/api/tree`, `/api/search`, `/api/probe`, `/api/raw`, `/api/stream`, active `/api/preview` | unthrottled — never waits for thumbnails |
| 1 — high | visible viewport thumbnails (`/api/thumb?priority=high`) | bounded pool sized from `--thumb-workers` |
| 2 — low | folder collages, hover sprites, folder sizing, `--prewarm` | separate bounded pool |

Lanes 1 and 2 are independent pools, so background work can never occupy the slots viewport
thumbnails need. Every job carries a cancellation token: when the browser aborts a fetch the queued
job is dropped before it starts, and a running `ffmpeg` child is killed immediately
(`kill_on_drop(true)`). N concurrent requests for the same uncached key execute **exactly one** job
(singleflight) and share the result.

### Caching

| Tier | Store | Key | Notes |
| --- | --- | --- | --- |
| L0 | browser | `?v=<mtime_ns>_<size>` | `Cache-Control: public, max-age=31536000, immutable` + `ETag` |
| L1 | `moka` RAM | listing / probe / thumb key | hot listings, ffprobe results, folder sizes, WebP < 64 KB, `--ram-cache-mb` budget |
| L2 | sharded disk | `blake3(path \| mtime_ns \| size \| variant)` | `<cache-dir>/ab/cd/<hash>.webp`, written to `<hash>.tmp.<pid>` then `rename()`, LRU eviction at `--disk-cache-gb` |

### Index & watcher

SQLite in WAL mode (`journal_mode=WAL`, `synchronous=NORMAL`, `mmap_size=268435456`) at
`<cache-dir>/index.db` stores `(path, parent_path, name, is_dir, size, mtime_ns, media_type, width,
height, duration_ms, video_codec, audio_codec, pix_fmt, recursive_size, recursive_count)`.
A `notify` (`inotify`) watcher updates changed entries incrementally, and `/api/list` performs a cheap
directory-`mtime` check. Recursive folder sizes are computed in the background and delivered via
`/api/folder-stats` and the `/api/events` SSE stream — a listing never waits for them.

Watcher events are filtered so that serving traffic can never invalidate its own caches:

* `IN_OPEN` / `IN_ACCESS` / `IN_CLOSE_NOWRITE` are dropped — opening a file for a thumbnail or a
  stream changes nothing a listing or a probe can observe.
* `IN_ATTRIB` (atime bumps from `readdir`, `chmod`, `touch`) is forwarded but compared against the
  index first: only a real `size`/`mtime`/`is_dir` difference invalidates anything, so `touch` still
  refreshes cache keys while a directory read does not.
* Bursts are collapsed per path (one index write + one invalidation per distinct path) before
  touching SQLite, so a log file or a sync client inside the root cannot stall the server.
* Only the affected directory and its ancestors are invalidated — a root-level change no longer
  drops every cached listing.
* If `--cache-dir` lives inside `--root`, it is hidden from listings, never indexed and never
  watched, so the server cannot feed on its own thumbnails.

### Listing pipeline

A cold listing of a 50 000-entry directory costs ~230 ms of `stat()` (I/O bound — parallel `stat`
measured *slower* on overlayfs and network mounts, so it stays sequential), ~120 ms of sorting and
~0 ms of index enrichment. Warm listings are served from L1 in ~10 ms. JSON responses are gzipped
at level 1 (`Accept-Encoding: gzip`), which takes a 20 000-entry page from 3.8 MB to 141 KB and the
end-to-end response from ~50 ms to ~35 ms; media, SSE and archive streams are never compressed.

### Media engine

* **Images** (`.jpg .jpeg .png .webp .gif .bmp .tiff .tif .avif .svg .ico .jxl`, `.heic .heif`,
  camera RAW `.dng .cr2 .cr3 .nef .arw .raf .orf .rw2 .pef .srw`) — tier 1 extracts the embedded JPEG
  preview of RAW files, tier 2 shrink-on-load decoding (`zune-jpeg` DCT scaling + `fast_image_resize`
  AVX2/NEON on `spawn_blocking`), tier 3 FFmpeg/`heif-convert` fallback. EXIF orientation is always
  applied. Output is WebP: thumbs `sm=240`, `md=400`, `lg=640` (q≈78) and lightbox `preview=2048`
  (q=85).
* **Videos** (`.mp4 .mov .mkv .avi .webm .m4v .flv .wmv .3gp .ts .mts .m2ts .ogv .vob`) — thumbnails use
  input keyframe seeking (`-ss` before `-i`, `-skip_frame nokey`) with an automatic `-ss 0` fallback
  and preserved rotation metadata; hover sprites are 5 keyframes stitched into one horizontal WebP.
* **Playback tiers** — `direct` (zero-copy `ServeFile` with `206 Partial Content`), `remux`
  (`-c:v copy -c:a aac` into fragmented MP4), `transcode` (VAAPI/NVENC/QSV or
  `libx264 -preset ultrafast`), all seekable through `?t=<seconds>`.

---

## 6. HTTP API

| Endpoint | Description |
| --- | --- |
| `GET /api/list?path=&sort=name\|size\|mtime\|type\|duration&order=asc\|desc&filter=&limit=&offset=` | Fast JSON listing, natural numeric sort (`IMG_2` before `IMG_10`) |
| `GET /api/tree?path=` | Subdirectories only (sidebar) |
| `GET /api/search?q=&scope=&type=all\|image\|video\|audio\|doc&limit=` | Fuzzy search over the SQLite index |
| `GET /api/thumb?path=&size=sm\|md\|lg&priority=high\|low&v=` | Cached WebP thumbnail (image, video frame, audio cover) |
| `GET /api/video-sprite?path=&v=` | 5-frame hover scrub sprite |
| `GET /api/folder-thumb?path=&priority=high\|low&v=` | 2×2 folder mosaic |
| `GET /api/folder-stats?path=` | Async recursive size + file/folder counts |
| `GET /api/preview?path=&w=2048&v=` | Screen-fitted WebP lightbox preview |
| `GET /api/probe?path=` | Cached EXIF/dimensions/duration/codecs/bitrate + playback plan |
| `POST /api/meta-batch` | `{ "paths": [...] }` → dimensions/duration for the justified gallery |
| `GET /api/archive-list?path=` | Read-only `.zip` / `.tar` / `.tar.gz` contents |
| `GET /api/raw?path=&v=&download=1` | Zero-copy stream with full Range support |
| `GET /api/stream?path=&t=0&mode=auto\|remux\|transcode&q=1080p\|720p\|480p\|2160p` | Fragmented MP4 live stream |
| `POST /api/download-archive` | `{ "paths": [...], "format": "zip"\|"tar" }` streaming, no temp files |
| `POST /api/rename` | `{ "path": "...", "name": "..." }` renames a file or a folder inside the root |
| `POST /api/move` | `{ "paths": [...], "dest": "..." }` moves files and folders into a folder of the root |
| `POST /api/copy` | `{ "paths": [...], "dest": "..." }` copies files and folders into a folder of the root |
| `POST /api/delete` | `{ "paths": [...] }` deletes files and folders from disk inside the root |
| `POST /api/encrypt` | `{ "paths": [...], "password": "..." }` encrypts files and folders into `<name>.age` / `<name>.tar.age` |
| `POST /api/decrypt` | `{ "paths": [...], "password": "..." }` decrypts `.age` files and folder archives again |
| `GET /api/duplicates?path=&kind=all\|image\|video\|audio\|doc` | Byte-identical file groups (size prefilter + BLAKE3) |
| `GET /api/stats` | Live telemetry (L1/L2 hit rates, lanes, queue depth, index, hwaccel) |
| `GET /api/events` | Server-sent events: `fs`, `index`, `stats` |

Every path is canonicalised and must satisfy `canonical_path.starts_with(canonical_root)`, so
`../` and symlink escapes are rejected on all endpoints. With `--read-only` (default) no mutating
route exists at all.

`/api/rename`, `/api/move`, `/api/copy`, `/api/delete`, `/api/encrypt` and `/api/decrypt` are the only mutating routes and they are
refused while `--read-only` is on (the UI hides the rename, copy, move, delete and encrypt actions then). All
of them are confined to the served root: the new name may not contain a path separator, an existing
entry is never
overwritten, and a folder cannot be moved or copied into itself or into one of its own subfolders.
A copy that would collide with an existing name gets a free one instead
(`photo.jpg` -> `photo (copy).jpg` -> `photo (copy 2).jpg`).

`/api/delete` removes the entries from disk (files and whole folders) and drops them from the index.
The root itself can never be deleted and every failure is reported per path
(`{ "deleted": [...], "failed": [{ "path": "...", "error": "..." }] }`).

### Encryption

`/api/encrypt` writes a standard [age](https://age-encryption.org/v1) file next to the original. The
data is encrypted with XChaCha20-Poly1305, the password is stretched with scrypt (work factor 2^17 =
128 MiB) and the file is streamed in both directions, so a 100 GB video costs no more memory than a
text file. A folder is packed into a tar stream first and ends up as `<name>.tar.age`; decrypting it
unpacks the folder again, and every archive entry is checked — an entry that tries to escape the
destination folder aborts the whole extraction.

The encrypted copy stays on the device, `age -d file.age` opens it with any other implementation, and
a wrong password fails without writing anything. The encrypted file and the decrypted plaintext are
written owner-only (`0600`), and an existing file is never overwritten
(`photo.jpg` -> `photo (decrypted).jpg`). The original is left untouched by the encryption — delete
it yourself once the encrypted copy is there.

---

## 7. Frontend

* **Tabs** — folders *and* files in independent tabs; per-tab scroll position, view mode, sort,
  selection, zoom and playback position are preserved; middle-click / `Ctrl`+click opens a new tab;
  drag to reorder, pin, `Ctrl/Cmd+W`, `Ctrl/Cmd+Shift+T`, `Ctrl/Cmd+1..9`; optional split pane
  (`Ctrl/Cmd+\`).
* **Navigation** — lazy directory tree with keyboard support, favourites (localStorage), media-type
  filters, smart breadcrumbs with sibling dropdowns, per-tab history (`Alt+←/→`), command palette
  (`Ctrl/Cmd+K`).
* **Explorer** — square grid, justified gallery and detailed list; continuous thumbnail slider
  (100–420 px, `Ctrl/Cmd`+wheel); `@tanstack/react-virtual` rows with a priority thumbnail queue and
  `AbortController` cancellation; rubber-band and `Shift`/`Ctrl` multi-select (`Ctrl+A` selects all);
  floating batch actions (copy to…, move to…, cut, paste, streaming ZIP/TAR download, open in tabs,
  copy paths); drag & drop of a selection onto a folder tile or onto a folder of the tree moves it
  there; right-click context menu.
* **Viewers** — progressive photo viewer (cached thumb → 2048 px WebP → original), zoom/pan/rotate,
  EXIF + histogram, filmstrip and neighbour prefetch, Live Photo playback; universal video player
  with tier badge, quality/mode selector, seeking in remux/transcode mode, speed, PiP, volume memory;
  code/text/Markdown viewer with virtualised tail loading for huge logs; PDF; persistent mini audio
  player; archive tree; macOS-style QuickLook on `Space`.
* **Performance HUD** — `Shift + P` shows L1/L2 hit ratios, active workers, queue depth, indexed
  files, detected hardware acceleration and the last request latency.

### Frontend development

```bash
cd web
npm install
npm run dev          # Vite dev server on :5173, /api proxied to 127.0.0.1:8080
npm run typecheck    # tsc --noEmit
npm run build        # production bundle in web/dist (embedded by build.sh)
```

Run `cargo run -- --root /srv/media` in another terminal for the API.

---

## 8. Notes & troubleshooting

* **First run is slower** — the indexer walks `--root` in the background; `/api/list` is fast
  immediately, and `--prewarm` additionally pre-generates thumbnails at low priority.
* **Permissions** — run as a user that can read the media; the cache dir must be writable.
* **HEIC** — install `libheif-dev` and build with `CARGO_FEATURES=heif` for the fastest native
  shrink-on-load path; otherwise `heif-convert` / FFmpeg is used automatically.
* **iOS videos** — `.mov` with HEVC plays directly on Safari (and Chrome/Edge with hardware HEVC),
  otherwise it is remuxed or transcoded automatically.
* **Logs** — `RUST_LOG=fastbrowse=debug` for verbose tracing.
