// Writes pre-compressed `.br` and `.gz` siblings for every embedded asset so the
// Rust binary can serve them straight from `rust-embed` with zero runtime cost.
import { readdirSync, readFileSync, writeFileSync, statSync } from 'node:fs';
import { join, extname } from 'node:path';
import { brotliCompressSync, gzipSync, constants } from 'node:zlib';

const dist = new URL('../dist/', import.meta.url).pathname;
const skip = new Set(['.br', '.gz', '.png', '.jpg', '.jpeg', '.webp', '.gif', '.ico', '.woff2', '.woff']);

function walk(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p));
    else out.push(p);
  }
  return out;
}

let n = 0;
for (const file of walk(dist)) {
  const ext = extname(file).toLowerCase();
  if (skip.has(ext)) continue;
  const raw = readFileSync(file);
  if (raw.length < 512) continue;
  writeFileSync(
    `${file}.br`,
    brotliCompressSync(raw, {
      params: { [constants.BROTLI_PARAM_QUALITY]: 11 },
    }),
  );
  writeFileSync(`${file}.gz`, gzipSync(raw, { level: 9 }));
  n++;
}
console.log(`compressed ${n} assets (.br + .gz)`);
