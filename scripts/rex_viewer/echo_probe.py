#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Echo latency probe for the Rex viewer's gate G1 (openspec/changes/rex-viewer-over-herdr-core).

    echo_probe.py serve [--log FILE]
        The program in the pane. Raw tty; for each `x` byte it reads it overwrites one line with
        `M<n>` (n counts bytes read). With --log it records CLOCK_MONOTONIC ns when the byte
        arrived and when the marker was written, one JSON line per byte.

    echo_probe.py winch [--log FILE]
        Gate G5's program: draws its size and a full-width ruler on every SIGWINCH.

    echo_probe.py rex --sock PATH --session SID --block BID [--samples N]
        Path (a) and (b): one Rex control connection (rex.control.v1, WebSocket over the
        unix socket) stays open. Per sample: type one byte with terminal.write, then poll
        terminal.format on the same connection until marker n shows. The timestamp is when the
        response holding the marker arrives. GUI paint is not part of it.

    echo_probe.py herdr --socket PATH --pane PANE [--samples N] [--mode wait|read]
        Path (c): herdr's API on one connection. `wait` = pane.send_input then
        pane.wait_for_output (the plan's path); `read` = pane.send_input then poll pane.read
        (same polling idea as the Rex driver, so the two are comparable).

Every driver prints one JSON summary: n, median/p95/p99/min/max in ms, plus the raw samples
under "ms" when --raw is given.
"""
from __future__ import annotations

import argparse
import base64
import json
import os
import re
import socket
import statistics
import struct
import sys
import time

MARK = re.compile(r"M(\d{6})")


# --------------------------------------------------------------------------- program


def serve(log_path: str | None) -> int:
    import termios
    import tty

    fd = sys.stdin.fileno()
    old = termios.tcgetattr(fd)
    log = open(log_path, "a", buffering=1) if log_path else None
    tty.setraw(fd)
    n = 0
    out = sys.stdout.buffer
    try:
        out.write(b"\r\nprobe ready\r\n")
        out.flush()
        while True:
            data = os.read(fd, 4096)
            if not data:
                return 0
            t_in = time.monotonic_ns()
            for b in data:
                if b == 3:  # ctrl+c ends it
                    return 0
                if b != 0x78:  # only the drivers' `x` counts; a stray reply byte must not shift n
                    continue
                n += 1
                out.write(b"\r\x1b[2KM%06d" % n)
                out.flush()
                if log:
                    log.write(json.dumps({"n": n, "in_ns": t_in, "out_ns": time.monotonic_ns()}) + "\n")
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)


def winch(log_path: str | None) -> int:
    """The program for gate G5: on every SIGWINCH it draws `WS<rows>x<cols>` and a ruler of exactly
    <cols> `#`, so a screen that is narrower than the program's size shows the ruler wrapped."""
    import signal

    log = open(log_path, "a", buffering=1) if log_path else None

    def show(*_args):
        sz = os.get_terminal_size(sys.stdout.fileno())
        t = time.monotonic_ns()
        sys.stdout.write("\r\nWS%dx%d\r\n%s\r\n" % (sz.lines, sz.columns, "#" * sz.columns))
        sys.stdout.flush()
        if log:
            log.write(json.dumps({"rows": sz.lines, "cols": sz.columns, "ns": t}) + "\n")

    signal.signal(signal.SIGWINCH, show)
    show()
    while True:
        time.sleep(3600)


# --------------------------------------------------------------------------- websocket


class Ws:
    """The least WebSocket client the Rex control connection needs: text frames, no
    compression (never offered), ping/pong, close."""

    def __init__(self, sock_path: str, path: str, subprotocol: str):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(sock_path)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (f"GET {path} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
               f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: {subprotocol}\r\n\r\n")
        self.s.sendall(req.encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.s.recv(4096)
            if not chunk:
                raise ConnectionError("handshake closed")
            head += chunk
        head, _, rest = head.partition(b"\r\n\r\n")
        if b" 101 " not in head.split(b"\r\n")[0]:
            raise ConnectionError(f"upgrade refused: {head[:200]!r}")
        self.buf = rest

    def _need(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.s.recv(65536)
            if not chunk:
                raise ConnectionError("closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def send(self, text: str) -> None:
        data = text.encode()
        hdr = bytearray([0x81])
        n = len(data)
        if n < 126:
            hdr.append(0x80 | n)
        elif n < 65536:
            hdr += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            hdr += bytes([0x80 | 127]) + struct.pack(">Q", n)
        mask = os.urandom(4)
        hdr += mask
        self.s.sendall(bytes(hdr) + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def recv(self) -> str:
        msg = b""
        while True:
            b0, b1 = self._need(2)
            op, fin = b0 & 0x0F, b0 & 0x80
            n = b1 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._need(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._need(8))[0]
            payload = self._need(n)
            if op == 0x8:
                raise ConnectionError(f"server closed: {payload[2:100]!r}")
            if op == 0x9:  # ping -> pong (masked, empty or echoed)
                mask = os.urandom(4)
                self.s.sendall(bytes([0x8A, 0x80 | len(payload)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))
                continue
            if op == 0xA:
                continue
            msg += payload
            if fin:
                return msg.decode()


class RexConn:
    def __init__(self, sock_path: str):
        self.ws = Ws(sock_path, "/api/control", "rex.control.v1")
        self.ws.send(json.dumps({"type": "hello", "api_revision": 31,
                                 "client": {"kind": "other", "name": "echo_probe", "version": "1"}}))
        w = json.loads(self.ws.recv())
        if w.get("type") != "welcome":
            raise ConnectionError(f"no welcome: {w}")
        self.n = 0

    def call(self, method: str, payload: dict) -> dict:
        self.n += 1
        rid = str(self.n)
        self.ws.send(json.dumps({"type": "request", "id": rid, "method": method, "payload": payload}))
        while True:
            m = json.loads(self.ws.recv())
            if m.get("type") == "response" and m.get("id") == rid:
                if "error" in m:
                    raise RuntimeError(f"{method}: {m['error']}")
                return m.get("payload") or {}


def summarize(ms: list[float], raw: bool) -> dict:
    ms_sorted = sorted(ms)
    q = lambda p: ms_sorted[min(len(ms_sorted) - 1, int(p * len(ms_sorted)))]  # noqa: E731
    out = {"n": len(ms), "median_ms": round(statistics.median(ms), 3), "p95_ms": round(q(0.95), 3),
           "p99_ms": round(q(0.99), 3), "min_ms": round(ms_sorted[0], 3), "max_ms": round(ms_sorted[-1], 3),
           "mean_ms": round(statistics.fmean(ms), 3)}
    if raw:
        out["ms"] = [round(x, 3) for x in ms]
    return out


def drive_rex(a: argparse.Namespace) -> int:
    c = RexConn(a.sock)
    c.call("session.attach", {"session_id": a.session})
    base = {"session_id": a.session, "block_id": a.block}
    fmt = lambda: c.call("com.superlogical.terminal.format", {**base, "args": {"trim": True}}).get("content", "")  # noqa: E731
    # sync with the probe's counter: type one byte, wait for it
    c.call("com.superlogical.terminal.write", {**base, "args": {"data": "x"}})
    seen = 0
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        m = MARK.findall(fmt())
        if m:
            seen = int(m[-1])
            break
    else:
        print(json.dumps({"error": "probe marker never appeared"}))
        return 1
    ms, polls = [], []
    for _ in range(a.samples + a.warmup):
        want = seen + 1
        t0 = time.monotonic_ns()
        c.call("com.superlogical.terminal.write", {**base, "args": {"data": "x"}})
        k = 0
        while True:
            k += 1
            m = MARK.findall(fmt())
            if m and int(m[-1]) >= want:
                t1 = time.monotonic_ns()
                seen = int(m[-1])
                break
            if time.monotonic_ns() - t0 > 5e9:
                print(json.dumps({"error": f"timeout waiting for marker {want}", "last": m[-1:] }))
                return 1
        ms.append((t1 - t0) / 1e6)
        polls.append(k)
        if a.gap:
            time.sleep(a.gap)
    ms, polls = ms[a.warmup:], polls[a.warmup:]
    res = summarize(ms, a.raw)
    res["polls_per_sample_median"] = statistics.median(polls)
    print(json.dumps(res))
    return 0


def drive_herdr(a: argparse.Namespace) -> int:
    n = [0]

    def call(method: str, params: dict) -> dict:
        # herdr answers one request per connection and closes it, so each call connects anew
        n[0] += 1
        s = socket.socket(socket.AF_UNIX)
        s.connect(a.socket)
        with s:
            f = s.makefile("rw", encoding="utf-8")
            f.write(json.dumps({"id": str(n[0]), "method": method, "params": params}) + "\n")
            f.flush()
            line = f.readline()
        resp = json.loads(line)
        if "error" in resp:
            raise RuntimeError(f"{method}: {resp['error']}")
        return resp["result"]

    def marker() -> int:
        r = call("pane.read", {"pane_id": a.pane, "source": "visible"})
        m = MARK.findall(json.dumps(r))
        return int(m[-1]) if m else 0

    call("pane.send_input", {"pane_id": a.pane, "text": "x"})
    seen = 0
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        seen = marker()
        if seen:
            break
    else:
        print(json.dumps({"error": "probe marker never appeared"}))
        return 1
    ms = []
    for _ in range(a.samples + a.warmup):
        want = seen + 1
        t0 = time.monotonic_ns()
        call("pane.send_input", {"pane_id": a.pane, "text": "x"})
        if a.mode == "wait":
            call("pane.wait_for_output", {"pane_id": a.pane, "source": "visible",
                                          "match": {"type": "regex", "value": "M0*%d\\b" % want}, "timeout_ms": 5000})
        else:
            while marker() < want:
                if time.monotonic_ns() - t0 > 5e9:
                    print(json.dumps({"error": f"timeout waiting for marker {want}"}))
                    return 1
        ms.append((time.monotonic_ns() - t0) / 1e6)
        seen = want
        if a.gap:
            time.sleep(a.gap)
    print(json.dumps({"mode": a.mode, **summarize(ms[a.warmup:], a.raw)}))
    return 0


def drive_tmux(a: argparse.Namespace) -> int:
    """The herdr TUI path end to end: a key sent with tmux send-keys reaches the herdr client in
    that tmux, the server and the core terminal; the marker is read back from the client's
    screen with tmux capture-pane. Each tmux call is a process spawn (about 5-10 ms), so this is
    an upper bound for the TUI path, not a number comparable at the 1 ms scale of the Rex paths."""
    import subprocess

    def tm(*args: str) -> str:
        return subprocess.run(["tmux", "-L", a.tmux_socket, *args], capture_output=True, text=True).stdout

    def marker() -> int:
        m = MARK.findall(tm("capture-pane", "-p", "-t", a.target))
        return int(m[-1]) if m else 0

    tm("send-keys", "-t", a.target, "Escape")
    time.sleep(0.5)
    tm("send-keys", "-t", a.target, "x")
    deadline = time.monotonic() + 10
    seen = 0
    while time.monotonic() < deadline:
        seen = marker()
        if seen:
            break
    else:
        print(json.dumps({"error": "probe marker never appeared on the TUI screen"}))
        return 1
    ms = []
    for _ in range(a.samples + a.warmup):
        want = seen + 1
        t0 = time.monotonic_ns()
        tm("send-keys", "-t", a.target, "x")
        while marker() < want:
            if time.monotonic_ns() - t0 > 5e9:
                print(json.dumps({"error": f"timeout waiting for marker {want}"}))
                return 1
        ms.append((time.monotonic_ns() - t0) / 1e6)
        seen = want
        if a.gap:
            time.sleep(a.gap)
    print(json.dumps({"mode": "tmux-tui", **summarize(ms[a.warmup:], a.raw)}))
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("serve")
    p.add_argument("--log")
    p = sub.add_parser("winch")
    p.add_argument("--log")
    p = sub.add_parser("tmux")
    p.add_argument("--samples", type=int, default=300)
    p.add_argument("--warmup", type=int, default=20)
    p.add_argument("--gap", type=float, default=0.02)
    p.add_argument("--raw", action="store_true")
    p.add_argument("--tmux-socket", required=True)
    p.add_argument("--target", default="0")
    for name in ("rex", "herdr"):
        p = sub.add_parser(name)
        p.add_argument("--samples", type=int, default=500)
        p.add_argument("--warmup", type=int, default=20)
        p.add_argument("--gap", type=float, default=0.02, help="seconds between samples (idle gap)")
        p.add_argument("--raw", action="store_true")
        if name == "rex":
            p.add_argument("--sock", required=True)
            p.add_argument("--session", required=True)
            p.add_argument("--block", required=True)
        else:
            p.add_argument("--socket", required=True)
            p.add_argument("--pane", required=True)
            p.add_argument("--mode", choices=("wait", "read"), default="wait")
    a = ap.parse_args()
    if a.cmd == "serve":
        return serve(a.log)
    if a.cmd == "winch":
        return winch(a.log)
    if a.cmd == "tmux":
        return drive_tmux(a)
    if a.cmd == "rex":
        return drive_rex(a)
    return drive_herdr(a)


if __name__ == "__main__":
    sys.exit(main())
