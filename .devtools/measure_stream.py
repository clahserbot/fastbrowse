#!/usr/bin/env python3
"""Measure the /api/stream startup latency and throughput of the live pipeline."""
import sys
import time
import urllib.request


def measure(url, label, want=3_000_000, timeout=60):
    req = urllib.request.Request(url, headers={"x-client-hevc": "0"})
    t0 = time.time()
    first_byte = None
    first_moof = None
    total = 0
    buf = b""
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            status = r.status
            ctype = r.headers.get("Content-Type")
            while total < want:
                chunk = r.read(65536)
                if not chunk:
                    break
                if first_byte is None:
                    first_byte = time.time() - t0
                buf += chunk
                if first_moof is None and b"moof" in buf:
                    first_moof = time.time() - t0
                total += len(chunk)
    except Exception as e:  # noqa: BLE001
        print(f"{label}: ERROR {type(e).__name__}: {e}")
        return
    dur = time.time() - t0
    print(
        f"{label}: status={status} ct={ctype} ttfb={first_byte:.3f}s "
        f"first_moof={first_moof if first_moof is None else round(first_moof, 3)}s "
        f"bytes={total} in {dur:.2f}s -> {total / 1048576 / dur:.2f} MiB/s"
    )


if __name__ == "__main__":
    base = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8099"
    path = sys.argv[2] if len(sys.argv) > 2 else "real.mov"
    measure(f"{base}/api/stream?path={path}&mode=auto", f"{path} auto")
    measure(f"{base}/api/stream?path={path}&mode=transcode", f"{path} transcode")
    measure(f"{base}/api/stream?path={path}&mode=remux", f"{path} remux")
