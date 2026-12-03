#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Helpers for measure.sh (Rex viewer gates G2, G3).

    measure_lib.py sample --pids 12,34 --seconds 300 [--interval 5]
        CPU seconds each pid used between the first and last sample (ps cputime, 10 ms steps)
        and macOS `footprint` (physical footprint, not RSS) at the end. One JSON object.

    measure_lib.py footprint --pids 12,34
        footprint bytes per pid now.

    measure_lib.py burst --bytes 20000000 --seconds 60
        Print BYTES of mixed text and escape sequences spread over SECONDS (the load of G2).
        Deterministic. Ends with the line BURST-DONE.
"""
from __future__ import annotations

import argparse
import json
import random
import re
import subprocess
import sys
import time


def cpu_seconds(pid: int) -> float | None:
    r = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True)
    t = r.stdout.strip()
    if not t:
        return None
    parts = t.split(":")
    secs = 0.0
    for p in parts:
        secs = secs * 60 + float(p)
    return secs


def footprint_bytes(pid: int) -> int | None:
    r = subprocess.run(["footprint", "-f", "bytes", "--noCategories", "-p", str(pid)], capture_output=True, text=True)
    m = re.search(r"Footprint:\s*([\d.]+)\s*(\w+)", r.stdout)
    if not m:
        return None
    n = float(m.group(1))
    unit = m.group(2).lower()
    scale = {"bytes": 1, "b": 1, "kb": 1024, "mb": 1024**2, "gb": 1024**3}.get(unit, 1)
    return int(n * scale)


def sample(pids: list[int], seconds: float, interval: float) -> dict:
    first = {p: cpu_seconds(p) for p in pids}
    t0 = time.monotonic()
    time.sleep(max(0.0, seconds))
    last = {p: cpu_seconds(p) for p in pids}
    wall = time.monotonic() - t0
    out = {"wall_s": round(wall, 2), "pids": {}}
    for p in pids:
        a, b = first[p], last[p]
        out["pids"][str(p)] = {
            "cpu_s": None if a is None or b is None else round(b - a, 3),
            "cpu_pct_of_one_core": None if a is None or b is None else round(100 * (b - a) / wall, 3),
            "footprint_bytes": footprint_bytes(p),
        }
    return out


def burst(total: int, seconds: float) -> None:
    rnd = random.Random(7)
    words = ["alpha", "bravo", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet", "kilo", "lima",
             "mike", "november", "oscar", "papa", "quebec", "romeo", "sierra", "tango", "uniform", "victor"]
    chunk_target = 8192
    chunks = max(1, total // chunk_target)
    per_chunk = seconds / chunks
    sent = 0
    start = time.monotonic()
    out = sys.stdout
    for i in range(chunks):
        buf = []
        size = 0
        while size < chunk_target:
            kind = rnd.random()
            line = " ".join(rnd.choice(words) for _ in range(rnd.randint(4, 14)))
            if kind < 0.3:
                line = f"\x1b[38;5;{rnd.randint(1, 255)}m{line}\x1b[0m"
            elif kind < 0.4:
                line = f"\x1b[1;{rnd.randint(31, 37)}m{line}\x1b[22;39m\x1b[K"
            elif kind < 0.45:
                line = f"{line}\x1b[2K\r{line[::-1]}"
            elif kind < 0.48:
                line = f"\x1b[s\x1b[H{line[:20]}\x1b[u{line}"
            s = line + "\r\n"
            buf.append(s)
            size += len(s)
        out.write("".join(buf))
        out.flush()
        sent += size
        due = start + (i + 1) * per_chunk
        delay = due - time.monotonic()
        if delay > 0:
            time.sleep(delay)
    out.write(f"\r\nBURST-DONE bytes={sent} secs={time.monotonic() - start:.1f}\r\n")
    out.flush()


def main() -> int:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("sample")
    p.add_argument("--pids", required=True)
    p.add_argument("--seconds", type=float, required=True)
    p.add_argument("--interval", type=float, default=5)
    p = sub.add_parser("footprint")
    p.add_argument("--pids", required=True)
    p = sub.add_parser("burst")
    p.add_argument("--bytes", type=int, default=20_000_000)
    p.add_argument("--seconds", type=float, default=60)
    a = ap.parse_args()
    if a.cmd == "sample":
        print(json.dumps(sample([int(x) for x in a.pids.split(",") if x], a.seconds, a.interval)))
    elif a.cmd == "footprint":
        print(json.dumps({x: footprint_bytes(int(x)) for x in a.pids.split(",") if x}))
    else:
        burst(a.bytes, a.seconds)
    return 0


if __name__ == "__main__":
    sys.exit(main())
