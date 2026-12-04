#!/usr/bin/env bash
#
# fastbrowse build script.
#
#   1. builds the React/TypeScript frontend into web/dist
#   2. embeds it into the Rust binary (rust-embed) and compiles the optimised
#      release build
#   3. prints the path of ./target/release/fastbrowse
#
# Environment:
#   CARGO_FEATURES   extra cargo features (e.g. "heif" for native libheif decoding)
#   SKIP_WEB=1       reuse the existing web/dist
#   PROFILE=debug    build the unoptimised binary instead
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

info() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# --------------------------------------------------------------------------
# Toolchain discovery (node may live outside PATH on servers)
# --------------------------------------------------------------------------
if ! command -v npm >/dev/null 2>&1; then
  for candidate in /opt/node/bin /usr/local/node/bin /usr/lib/node_modules/.bin "$HOME/.nvm/versions/node/$(ls "$HOME/.nvm/versions/node" 2>/dev/null | tail -1)/bin"; do
    if [ -x "$candidate/npm" ]; then
      PATH="$candidate:$PATH"
      break
    fi
  done
fi
export PATH

command -v cargo >/dev/null 2>&1 || die "cargo not found — install Rust: https://rustup.rs"

# --------------------------------------------------------------------------
# 1. Frontend
# --------------------------------------------------------------------------
if [ "${SKIP_WEB:-0}" = "1" ] && [ -f web/dist/index.html ]; then
  info "SKIP_WEB=1 — reusing existing web/dist"
else
  command -v npm >/dev/null 2>&1 || die "npm not found — install Node.js 20+ (https://nodejs.org)"
  info "Building frontend ($(node --version), npm $(npm --version))"
  if [ ! -d web/node_modules ]; then
    (cd web && npm ci --no-audit --no-fund 2>/dev/null || npm install --no-audit --no-fund)
  fi
  (cd web && npm run build)

  # Pre-compress the bundle so the embedded assets are served as `.br` / `.gz`
  # straight from the binary (see `src/assets.rs`). Uses Node's built-in zlib,
  # so no extra system packages are needed.
  if [ "${PRECOMPRESS:-1}" = "1" ]; then
    info "Pre-compressing web/dist (.br / .gz)"
    node -e '
      const fs = require("fs"), path = require("path"), zlib = require("zlib");
      const walk = (d) => fs.readdirSync(d, { withFileTypes: true })
        .flatMap((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]));
      for (const f of walk(process.argv[1])) {
        if (/\.(br|gz)$/.test(f)) continue;
        const buf = fs.readFileSync(f);
        fs.writeFileSync(f + ".br", zlib.brotliCompressSync(buf, {
          params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 },
        }));
        fs.writeFileSync(f + ".gz", zlib.gzipSync(buf, { level: 9 }));
      }
    ' web/dist
  fi
fi

[ -f web/dist/index.html ] || die "web/dist/index.html is missing — the frontend build failed"

# --------------------------------------------------------------------------
# 2. Backend (release profile embeds web/dist through rust-embed)
# --------------------------------------------------------------------------
FEATURES="${CARGO_FEATURES:-}"
CARGO_ARGS=(build)
if [ "${PROFILE:-release}" = "release" ]; then
  CARGO_ARGS+=(--release)
fi
if [ -n "$FEATURES" ]; then
  CARGO_ARGS+=(--features "$FEATURES")
fi

info "Compiling fastbrowse (${CARGO_ARGS[*]})"
cargo "${CARGO_ARGS[@]}"

# --------------------------------------------------------------------------
# 3. Result
# --------------------------------------------------------------------------
if [ "${PROFILE:-release}" = "release" ]; then
  BIN="$ROOT/target/release/fastbrowse"
else
  BIN="$ROOT/target/debug/fastbrowse"
fi
[ -x "$BIN" ] || die "expected binary not found: $BIN"

info "Built $BIN ($(du -h "$BIN" | cut -f1))"
printf '\nRun it with:\n  %s --root /srv/media\n' "$BIN"
