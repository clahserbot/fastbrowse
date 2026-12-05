#!/usr/bin/env python3
"""Check that a tiled HEIC thumbnail was stitched without visible seams."""
import subprocess
import sys

path = sys.argv[1]
raw = subprocess.run(
    ["ffmpeg", "-hide_banner", "-loglevel", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
    capture_output=True, check=True,
).stdout
# the size comes from ffmpeg
probe = subprocess.run(
    ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", path],
    capture_output=True, check=True, text=True,
).stdout.strip()
w, h = (int(v) for v in probe.split(",")[:2])
print(f"{path}: {w}x{h}, {len(raw)} bytes")

cols, rows = 5, 7


def col_diffs():
    out = []
    for x in range(1, w):
        total = 0
        for y in range(0, h, 3):
            i = (y * w + x) * 3
            j = (y * w + x - 1) * 3
            total += abs(raw[i] - raw[j]) + abs(raw[i + 1] - raw[j + 1]) + abs(raw[i + 2] - raw[j + 2])
        out.append(total / (len(range(0, h, 3)) * 3))
    return out


d = col_diffs()
bounds = [int(i * w / cols) for i in range(1, cols)]
interior = [v for i, v in enumerate(d, start=1) if i not in bounds]
print("column boundary x:", bounds)
print("mean |diff| at boundaries:", [round(d[b - 1], 2) for b in bounds])
print("mean |diff| elsewhere:", round(sum(interior) / len(interior), 2))

r = []
for y in range(1, h):
    total = 0
    for x in range(0, w, 3):
        i = (y * w + x) * 3
        j = ((y - 1) * w + x) * 3
        total += abs(raw[i] - raw[j]) + abs(raw[i + 1] - raw[j + 1]) + abs(raw[i + 2] - raw[j + 2])
    r.append(total / (len(range(0, w, 3)) * 3))
rbounds = [int(i * h / rows) for i in range(1, rows)]
rinterior = [v for i, v in enumerate(r, start=1) if i not in rbounds]
print("row boundary y:", rbounds)
print("mean |diff| at boundaries:", [round(r[b - 1], 2) for b in rbounds])
print("mean |diff| elsewhere:", round(sum(rinterior) / len(rinterior), 2))
