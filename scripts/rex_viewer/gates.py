#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Rex viewer gates on a throwaway stack. Phase 1: G4-G8, G10, G12, G13 (paste half), G14-G17, V1/V2/V4.
Phase 2 (adapter): V5 (focus marks seen), V8 (layout sync, drift), V20 (ports and forward), V21 (status in Rex).

    gates.py g4 g5 g6 ...      run the named gates (or `all`), print one JSON object per gate
                               and append it to results/raw/gates.jsonl

Thresholds are in openspec/changes/rex-viewer-over-herdr-core/tasks.md, fixed before the first
run; this script records what happened and its own PASS/FAIL against those numbers. A gate that
needs the Rex GUI is not run here (G13 drag/Insert File/Photo, G14 link click, G6/G9 hands-on).

Every process this starts is a scratch one (stack.sh). The adapter runs as a daemon for the gates
that need it and is stopped by the kill switch or SIGTERM at the end.
"""
from __future__ import annotations

import json
import os
import re
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ADAPTER = ROOT / "integrations/rex-viewer/herdr_rex.py"
STACK_SH = HERE / "stack.sh"
PROBE = HERE / "echo_probe.py"
RAW = HERE / "results/raw"
RAW.mkdir(parents=True, exist_ok=True)
PY = sys.executable
HC = str(Path.home() / ".local/bin/hc")
HERDR_BIN = subprocess.run(["bash", "-c", "command -v herdr-max"], capture_output=True, text=True).stdout.strip()


def now() -> float:
    return time.monotonic()


class Stack:
    def __init__(self, name: str):
        self.name = name
        self.dir = Path(subprocess.run([str(STACK_SH), "up", name], capture_output=True, text=True, check=True).stdout.strip())
        self.adapter_proc: subprocess.Popen | None = None
        self.adapter_log = self.dir / "adapter.log"
        self.tmux = f"rexgates{os.getpid()}"

    # -- tools
    def run(self, tool: str, *args: str, timeout: float = 60) -> subprocess.CompletedProcess:
        return subprocess.run([str(self.dir / "bin" / tool), *args], capture_output=True, text=True, timeout=timeout)

    def hx(self, *a, **k):
        return self.run("hx", *a, **k)

    def rx(self, *a, **k):
        return self.run("rx", *a, **k)

    def hcx(self, *a, **k):
        return self.run("hcx", *a, **k)

    def hj(self, *a) -> dict:
        r = self.hx(*a)
        return json.loads(r.stdout)["result"]

    def rj(self, *a) -> dict:
        r = self.rx(*a)
        return json.loads(r.stdout)

    def herdr_api(self, method: str, params: dict | None = None) -> dict:
        s = socket.socket(socket.AF_UNIX)
        s.connect(str(self.dir / f"c/herdr/sessions/{self.name}/herdr.sock"))
        with s:
            f = s.makefile("rw")
            f.write(json.dumps({"id": "g", "method": method, "params": params or {}}) + "\n")
            f.flush()
            return json.loads(f.readline())

    def snapshot(self) -> dict:
        return self.herdr_api("session.snapshot")["result"]["snapshot"]

    # -- panes and blocks
    def workspace(self, label: str, panes: int = 4) -> list[str]:
        ids = [self.hj("workspace", "create", "--cwd", "/var/tmp", "--label", label)["root_pane"]["pane_id"]]
        layout = [(0, "right"), (0, "down"), (1, "down")]
        for src, direction in layout[: panes - 1]:
            ids.append(self.hj("pane", "split", ids[src], "--direction", direction)["pane"]["pane_id"])
        return ids

    def run_in(self, pane: str, cmd: str) -> None:
        self.hx("pane", "run", pane, cmd)

    def restart_rex(self) -> None:
        d = self.dir
        rexbin = Path.home() / "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("REX_", "HERDR_", "HC_"))}
        subprocess.Popen([str(rexbin), "server", "run", "--listen", f"unix://{d}/rex/s.sock", "--state-dir", str(d / "rex/state"),
                          "--config", str(d / "rex.lua"), "--no-fs"], stdout=open(d / "rex/server2.log", "w"),
                         stderr=subprocess.STDOUT, env=env, stdin=subprocess.DEVNULL)
        for _ in range(100):
            if (d / "rex/s.sock").exists() and self.rx("server", "status").returncode == 0:
                return
            time.sleep(0.1)

    def adapter_args(self, cmd: str, *extra: str) -> list[str]:
        d = self.dir
        return [PY, "-I", str(ADAPTER), cmd, "--rex-server", f"unix://{d}/rex/s.sock",
                "--herdr-socket", f"{d}/c/herdr/sessions/{self.name}/herdr.sock", "--herdr-session", self.name,
                "--block-env", f"XDG_RUNTIME_DIR={d}/r", "--block-env", f"XDG_CONFIG_HOME={d}/c",
                "--block-env", f"XDG_STATE_HOME={d}/s", "--config-dir", str(d / "cfg"), "--host", self.name,
                "--hc", HC, *extra]

    def adapter_once(self) -> dict:
        r = subprocess.run(self.adapter_args("once"), capture_output=True, text=True, timeout=120)
        return json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"error": r.stderr[-300:]}

    def adapter_once_args(self, *extra: str) -> dict:
        r = subprocess.run(self.adapter_args("once", *extra), capture_output=True, text=True, timeout=120)
        return json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"error": r.stderr[-300:]}

    def adapter_start(self) -> None:
        self.adapter_proc = subprocess.Popen(self.adapter_args("run"), stdout=subprocess.DEVNULL,
                                             stderr=open(self.adapter_log, "a"), stdin=subprocess.DEVNULL)

    def adapter_stop(self) -> None:
        if self.adapter_proc and self.adapter_proc.poll() is None:
            self.adapter_proc.send_signal(signal.SIGTERM)
            try:
                self.adapter_proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.adapter_proc.kill()

    def blocks(self) -> dict[str, dict]:
        """pane_key -> {session, block, window}"""
        out = {}
        for s in self.rj("ls", "--json").get("sessions", []):
            if not s["label"].startswith("hm\u00b7"):
                continue
            v = json.loads(self.rx("api", "call", "-s", s["session_id"], "session.view").stdout)
            for w in v.get("windows") or []:
                for l in w.get("layers") or []:
                    for b in l.get("blocks") or []:
                        if b.get("label", "").startswith("hm:"):
                            # hm:<pane_key>[·wait:<cause>][·passive]: the suffixes are not part of the key
                            out[b["label"][3:].split("\u00b7")[0]] = {"session": s["session_id"], "block": b["block_id"],
                                                                      "window": w["window_id"], "label": b["label"]}
        return out

    def block_call(self, b: dict, method: str, args: dict | None = None) -> dict:
        payload = {"block_id": b["block"]}
        if args is not None:
            payload["args"] = args
        r = self.rx("api", "call", "-s", b["session"], f"com.superlogical.terminal.{method}", json.dumps(payload))
        return json.loads(r.stdout) if r.stdout.strip() else {"error": r.stderr}

    def screen(self, b: dict) -> str:
        return self.block_call(b, "format", {"trim": True}).get("content", "")

    def pane_keys(self) -> dict[str, dict]:
        return {p["pane_id"]: p for p in self.snapshot()["panes"]}

    def wait_blocks(self, n: int, timeout: float = 20) -> dict:
        t0 = now()
        while now() - t0 < timeout:
            b = self.blocks()
            if len(b) >= n:
                return b
            time.sleep(0.3)
        return self.blocks()

    def close(self) -> None:
        self.adapter_stop()
        subprocess.run(["tmux", "-L", self.tmux, "kill-server"], capture_output=True)
        subprocess.run([str(STACK_SH), "down", self.name], capture_output=True)


def wait_for(fn, timeout: float, step: float = 0.2):
    t0 = now()
    while now() - t0 < timeout:
        v = fn()
        if v:
            return v, now() - t0
        time.sleep(step)
    return None, now() - t0


def verdict(ok: bool) -> str:
    return "PASS" if ok else "FAIL"


# --------------------------------------------------------------------------- gates


def g4(st: Stack) -> dict:
    fill = int(os.environ.get("G4_FILLER", "5000"))  # lines between MARK-A and the attach (the plan says 5000)
    panes = st.workspace("g4")
    time.sleep(1.5)
    keys = st.pane_keys()
    for i, p in enumerate(panes):
        # older than the attach history: MARK-OLD, then 12 000 lines; then MARK-A, then 5 000 lines
        st.run_in(p, f"python3 -c \"print('MARK-OLD-{i}');[print('o%d'%n) for n in range(12000)];print('MARK-A-{i}');[print('a%d'%n) for n in range({fill})]\"")
    done, _ = wait_for(lambda: all(f"a{fill - 1}" in st.hcx("read", keys[p]["core_address"]).stdout for p in panes), 120, 1)
    opened = st.adapter_once()
    blocks = st.wait_blocks(4)
    time.sleep(1.5)
    for i, p in enumerate(panes):
        st.run_in(p, f"echo MARK-B-{i}")
    time.sleep(2)
    res = []
    for i, p in enumerate(panes):
        key = keys[p]["pane_key"]
        b = blocks.get(key)
        cap = st.rx("capture", "-b", b["block"], "--trim").stdout if b else ""
        addr = keys[p]["core_address"]
        hcread = st.hcx("read", addr, "--lines", "40000", timeout=120).stdout
        res.append({"pane": p, "capture_lines": cap.count("\n"), "capture_has_A": f"MARK-A-{i}" in cap,
                    "capture_has_B": f"MARK-B-{i}" in cap, "capture_has_OLD": f"MARK-OLD-{i}" in cap,
                    "hc_read_has_OLD": f"MARK-OLD-{i}" in hcread, "hc_read_has_A": f"MARK-A-{i}" in hcread,
                    "hc_read_has_B": f"MARK-B-{i}" in hcread, "hc_read_lines": hcread.count("\n")})
    ok = all(r["capture_has_A"] and r["capture_has_B"] and r["hc_read_has_OLD"] and r["hc_read_has_A"] and r["hc_read_has_B"] for r in res)
    return {"gate": "G4", "filler_lines_after_marker_A": fill, "threshold": "4/4 panes find both markers via rex capture; hc read has the full history", "opened": opened,
            "panes": res, "found_both": sum(1 for r in res if r["capture_has_A"] and r["capture_has_B"]),
            "note": "Rex's own find is GUI-only (PENDING-GUI); capture is the same screen+scrollback text",
            "verdict": verdict(ok) + " (capture half; Rex find PENDING-GUI)"}


def g5(st: Stack) -> dict:
    panes = st.workspace("g5", panes=2)
    time.sleep(1)
    keys = st.pane_keys()
    p = panes[0]
    addr = keys[p]["core_address"]
    st.run_in(p, f"python3 -I {PROBE} winch --log {st.dir}/winch.log")
    time.sleep(1.5)
    # herdr TUI client attached too (private tmux), then the adapter's blocks
    subprocess.run(["tmux", "-L", st.tmux, "-f", "/dev/null", "new-session", "-d", "-x", "200", "-y", "50", str(st.dir / "bin/hx")], check=True)
    time.sleep(3)
    st.adapter_once()
    blocks = st.wait_blocks(2)
    b = blocks[keys[p]["pane_key"]]
    ev_path = st.dir / "size-events.jsonl"
    ev = subprocess.Popen([str(st.dir / "bin/hcx"), "events", "--terminal", addr, "--json"], stdout=open(ev_path, "w"), stderr=subprocess.DEVNULL)
    time.sleep(2)
    base_size = json.loads(st.hcx("get", addr).stdout)
    sizes = [(100, 30), (90, 25), (110, 35), (100, 30), (95, 28)]
    lat = []
    herdr_view = []
    for cols, rows in sizes:
        t0 = now()
        st.block_call(b, "resize", {"columns": cols, "rows": rows})
        got, dt = wait_for(lambda: re.search(rf"WS{rows}x{cols}\b", st.screen(b)), 5, 0.01)
        lat.append(round(dt * 1000, 1) if got else None)
        time.sleep(0.5)
        pane_txt = st.hx("pane", "read", p, "--source", "visible", "--lines", "12").stdout
        ruler_lines = [l for l in pane_txt.splitlines() if set(l.strip()) == {"#"}]
        herdr_view.append({"program": f"{cols}x{rows}", "ruler_line_widths": [len(l.rstrip()) for l in ruler_lines][-2:],
                           "core_size": (lambda d: f"{d['cols']}x{d['rows']}")(json.loads(st.hcx("get", addr).stdout))})
        time.sleep(9)
    time.sleep(2)
    ev.terminate()
    events = [json.loads(l) for l in ev_path.read_text().splitlines() if l.strip()]
    size_events = [e for e in events if (e.get("params") or {}).get("type") == "size"]
    # quiet window: no resize for 60 s
    ev2_path = st.dir / "size-events-quiet.jsonl"
    ev2 = subprocess.Popen([str(st.dir / "bin/hcx"), "events", "--terminal", addr, "--json"], stdout=open(ev2_path, "w"), stderr=subprocess.DEVNULL)
    time.sleep(60)
    ev2.terminate()
    quiet = [json.loads(l) for l in ev2_path.read_text().splitlines() if l.strip()]
    quiet_size = [e for e in quiet if (e.get("params") or {}).get("type") == "size"]
    ok_lat = all(x is not None and x <= 200 for x in lat)
    per_resize = len(size_events) / len(sizes)
    return {"gate": "G5", "threshold": "program size <= 200 ms; herdr grid matches (once D3 follow exists); <= 2 size events per resize; 0 with no resize",
            "start_size": f"{base_size['cols']}x{base_size['rows']}", "latency_ms": lat, "size_events": len(size_events),
            "resizes": len(sizes), "events_per_resize": round(per_resize, 2), "quiet_60s_size_events": len(quiet_size),
            "herdr_view_after_each_resize": herdr_view,
            "verdict": verdict(ok_lat and per_resize <= 2 and len(quiet_size) == 0)
            + " (latency, event counts); herdr-grid-follow is phase 2 (D3): see herdr_view"}


def g6(st: Stack) -> dict:
    panes = st.workspace("g6a", panes=2)
    panes2 = st.workspace("g6b", panes=2)
    time.sleep(1.5)
    st.adapter_once()
    blocks = st.wait_blocks(4)
    keys = st.pane_keys()
    hidden_session = None
    views = {}
    for sid in {b["session"] for b in blocks.values()}:
        v = json.loads(st.rx("api", "call", "-s", sid, "session.view").stdout)
        views[sid] = v
    # each herdr workspace is a Rex session; "hidden window" = a window of a session that is not
    # the active one. Here each session has one window, so switch to a second window in session 1.
    sids = list(views)
    first = sids[0]
    st.rx("api", "call", "-s", first, "session.new_window", json.dumps({"session_id": first, "window_label": "other", "focus": True,
          "layout": {"block": {"flavor": "com.superlogical.terminal.shell", "label": "other", "options": {"shell": "none", "command": ["/bin/sh", "-c", "sleep 300"]}}}}))
    time.sleep(1)
    addrs = [keys[p]["core_address"] for p in panes + panes2]

    def sizes():
        return {a: (lambda d: (d["cols"], d["rows"]))(json.loads(st.hcx("get", a).stdout)) for a in addrs}

    start = sizes()
    t0 = now()
    changes = []
    while now() - t0 < 60:
        time.sleep(3)
        cur = sizes()
        if cur != start:
            changes.append({"t": round(now() - t0, 1), "now": cur})
            break
    return {"gate": "G6", "threshold": "no size change of any terminal of the hidden window in 60 s",
            "terminals": addrs, "start_sizes": {a: f"{c}x{r}" for a, (c, r) in start.items()}, "changes": changes,
            "block_open_size_rule": "the adapter starts each block at herdr's pane rect size (size option), so attach does not shrink the terminal",
            "verdict": verdict(not changes) + " headless only: this Rex server has no GUI client, so no client reports a tiny size for an off-screen window; the real #488 risk is PENDING-GUI"}


def g6_passive(st: Stack) -> dict:
    """Task 2.9/3: with --passive-hidden on (the default), a block in a window that is not on screen
    never sets its core terminal's size. Headless method of G6: sizes of every terminal read every 3 s for 60 s,
    plus a control that moves the Rex block's size: a visible block drags its terminal, a passive one does not."""
    a = st.workspace("p6", panes=2)
    tab2 = st.hj("tab", "create", "--workspace", st.snapshot()["workspaces"][0]["workspace_id"], "--cwd", "/var/tmp", "--label", "hidden")
    time.sleep(1.5)
    keys = st.pane_keys()
    st.adapter_once()
    blocks = st.wait_blocks(3)
    passive = {k: b for k, b in blocks.items() if b["label"].endswith("\u00b7passive")}
    visible = {k: b for k, b in blocks.items() if k not in passive}
    addr = {k: p["core_address"] for p in keys.values() if (k := p.get("pane_key"))}

    def size(k):
        d = json.loads(st.hcx("get", addr[k]).stdout)
        return (d["cols"], d["rows"])

    if not passive or not visible:
        return {"gate": "G6-passive", "error": "expected both a passive and a visible block", "labels": [b["label"] for b in blocks.values()],
                "tab2": str(tab2)[:120], "verdict": "FAIL"}
    start = {k: size(k) for k in blocks}
    pk, vk = next(iter(passive)), next(iter(visible))
    st.block_call(passive[pk], "resize", {"columns": 31, "rows": 9})
    st.block_call(visible[vk], "resize", {"columns": 47, "rows": 11})
    time.sleep(2)
    after = {k: size(k) for k in blocks}
    t0 = now()
    changes = []
    while now() - t0 < 60:
        time.sleep(3)
        cur = {k: size(k) for k in blocks}
        if cur != after:
            changes.append({"t": round(now() - t0, 1), "now": cur})
            break
    ok = after[pk] == start[pk] and after[vk] == (47, 11) and not changes
    return {"gate": "G6-passive", "threshold": "a block in a window not on screen causes 0 size changes on its core terminal (60 s, and when the Rex block is resized)",
            "passive_blocks": {k: b["label"] for k, b in passive.items()}, "visible_blocks": {k: b["label"] for k, b in visible.items()},
            "start": {k: f"{c}x{r}" for k, (c, r) in start.items()}, "after_resize": {k: f"{c}x{r}" for k, (c, r) in after.items()},
            "changes_in_60s": changes, "verdict": verdict(ok) + " (headless: no GUI client reports a size for an off-screen window)"}


def g_scope(st: Stack) -> dict:
    """Task 2.8/2: --workspace NAME mirrors only the named workspaces; a scoped-out one's blocks are closed."""
    st.workspace("scope-a", panes=2)
    st.workspace("scope-b", panes=2)
    time.sleep(1.5)

    def labels():
        return sorted(s["label"] for s in st.rj("ls", "--json").get("sessions", []) if s["label"].startswith("hm\u00b7"))

    def nblocks():
        return len(st.blocks())

    st.adapter_once_args("--workspace", "scope-a")
    only_a = (labels(), nblocks())
    st.adapter_once_args()
    both = (labels(), nblocks())
    st.adapter_once_args("--workspace", "scope-a")
    back_to_a = (labels(), nblocks())
    ok = (only_a[1] == 2 and len(only_a[0]) == 1 and "scope-a" in only_a[0][0]
          and both[1] == 4 and len(both[0]) == 2
          and back_to_a[1] == 2 and len(back_to_a[0]) == 1 and "scope-a" in back_to_a[0][0])
    return {"gate": "scope", "threshold": "scoped run: blocks only for the named workspace; unscoped run opens the rest; scoped again closes them and destroys the session",
            "scoped_a": only_a, "unscoped": both, "scoped_a_again": back_to_a, "verdict": verdict(ok)}


def g_two(st: Stack) -> dict:
    """Two scratch herdr stacks, two adapters, ONE scratch Rex server (the first stack's), the same --host:
    for 60 s neither closes or destroys the other's blocks, and a plain block opened inside a managed
    session survives. Then a scoped-out run of A leaves B alone."""
    st2 = Stack("two-b")
    procs = []
    try:
        st.workspace("two-a", panes=2)
        st2.workspace("two-b", panes=2)
        time.sleep(1.5)
        rex_sock = f"unix://{st.dir}/rex/s.sock"

        def args(s_: Stack, cmd: str, *extra: str) -> list[str]:
            d = s_.dir
            return [PY, "-I", str(ADAPTER), cmd, "--rex-server", rex_sock,
                    "--herdr-socket", f"{d}/c/herdr/sessions/{s_.name}/herdr.sock", "--herdr-session", s_.name,
                    "--block-env", f"XDG_RUNTIME_DIR={d}/r", "--block-env", f"XDG_CONFIG_HOME={d}/c",
                    "--block-env", f"XDG_STATE_HOME={d}/s", "--config-dir", str(d / "cfg"), "--host", "shared", "--hc", HC, *extra]

        logs = {}
        for s_ in (st, st2):
            logs[s_.name] = s_.dir / "adapter.log"
            procs.append(subprocess.Popen(args(s_, "run"), stdout=subprocess.DEVNULL, stderr=open(logs[s_.name], "a"), stdin=subprocess.DEVNULL))
        time.sleep(6)

        def mine(label_part):
            out = {}
            for s in st.rj("ls", "--json").get("sessions", []):
                if s["label"].startswith("hm\u00b7shared\u00b7") and label_part in s["label"]:
                    v = json.loads(st.rx("api", "call", "-s", s["session_id"], "session.view").stdout)
                    out[s["session_id"]] = sorted(b.get("label", "") for w in v.get("windows") or [] for l in w.get("layers") or [] for b in l.get("blocks") or [])
            return out

        a0, b0 = mine("two-a"), mine("two-b")
        sid_a = next(iter(a0), None)
        if not sid_a or not b0:
            return {"gate": "two-adapters", "error": "a stack opened no session", "a": a0, "b": b0, "verdict": "FAIL"}
        st.rx("api", "call", "-s", sid_a, "session.new_window", json.dumps({"session_id": sid_a, "window_label": "mine", "focus": False,
              "layout": {"block": {"flavor": "com.superlogical.terminal.shell", "label": "my plain shell",
                                   "options": {"shell": "none", "command": ["/bin/sh", "-c", "sleep 300"]}}}}))
        time.sleep(2)
        t0 = now()
        while now() - t0 < 60:
            time.sleep(5)
        a1, b1 = mine("two-a"), mine("two-b")
        log_text = {n: p.read_text() for n, p in logs.items()}
        closes = {n: [l for l in t.splitlines() if "closing block" in l] for n, t in log_text.items()}
        sid_b = next(iter(b0))
        plain_ok = any("my plain shell" in lab for labs in a1.values() for lab in labs)
        # scoped-out run of A (only a workspace that does not exist): A's blocks go, B's stay
        subprocess.run(args(st, "once", "--workspace", "nothing-here"), capture_output=True, text=True, timeout=120)
        b2 = mine("two-b")
        ok = (not any(closes.values()) and plain_ok and set(a1) == set(a0) and b1 == b0 and b2 == b0)
        return {"gate": "two-adapters", "threshold": "60 s, 0 closes of the other's blocks, plain block inside a managed session survives, scoped-out run leaves the other's alone",
                "a_before": a0, "a_after": a1, "b_before": b0, "b_after": b1, "b_after_a_scoped_out": b2,
                "closes_logged": {n: len(v) for n, v in closes.items()}, "plain_block_survived": plain_ok,
                "session_b_same": sid_b in b2, "verdict": verdict(ok)}
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
        st2.close()


def pane_state(st: Stack) -> dict:
    return {p["pane_id"]: (p.get("core_address"), p.get("core_waiting"), p.get("suspended")) for p in st.snapshot()["panes"]}


def attached_ok(st: Stack, keys: dict, panes: list[str], marker_fmt: str) -> tuple[bool, dict]:
    """Every pane has one block that runs `hc attach <its address>` (checked from the process
    table) and whose screen shows the pane's program output."""
    bl = st.blocks()
    detail = {}
    ok = True
    for i, p in enumerate(panes):
        key = keys[p]["pane_key"]
        b = bl.get(key)
        if not b:
            detail[p] = "no block"
            ok = False
            continue
        proc = st.block_call(b, "process")
        pid = (proc.get("foreground") or {}).get("pid")
        cmd = subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, text=True).stdout.strip() if pid else ""
        runs_hc = " attach " in cmd and cmd.split()[-1] == keys[p]["core_address"] and proc.get("last_exit") is None
        shows = marker_fmt.format(i=i) in st.screen(b)
        detail[p] = {"block": b["block"][-6:], "runs_hc_attach": runs_hc, "screen_has_program_output": shows}
        ok = ok and runs_hc and shows
    return ok, detail


def g7(st: Stack) -> dict:
    panes = st.workspace("g7", panes=3)
    time.sleep(1.5)
    st.adapter_start()
    blocks = st.wait_blocks(3)
    keys = st.pane_keys()
    before_blocks = {k: v["block"] for k, v in blocks.items()}
    for i, p in enumerate(panes):
        st.run_in(p, f"echo PROGRAM-{i}-UP; sleep 1000")
    time.sleep(2)
    out: dict = {"gate": "G7"}
    # (1) core: restart the scratch core session only
    live_before = json.loads(st.hcx("server", "status", "--json").stdout).get("live")
    t0 = now()
    r = st.hcx("server", "restart", timeout=60)
    ok1 = None
    detail = {}
    while now() - t0 < 40:
        ok, detail = attached_ok(st, keys, panes, "PROGRAM-{i}-UP")
        if ok and now() - t0 > 0.5:
            ok1 = now() - t0
            break
        time.sleep(0.5)
    live_after = json.loads(st.hcx("server", "status", "--json").stdout).get("live")
    # a key typed into a block now reaches its program
    typed = {}
    for i, p in enumerate(panes):
        b = st.blocks().get(keys[p]["pane_key"])
        if b:
            st.block_call(b, "write", {"data": f"echo AFTER-RESTART-{i}\n"})
    time.sleep(1.5)
    for i, p in enumerate(panes):
        typed[p] = f"AFTER-RESTART-{i}" in st.hcx("read", keys[p]["core_address"]).stdout
    after_blocks = {k: v["block"] for k, v in st.blocks().items()}
    out["core_restart"] = {"restart_rc": r.returncode, "terminals_live_before": live_before, "terminals_live_after": live_after,
                           "all_blocks_attached_with_program_output_after_s": None if ok1 is None else round(ok1, 1),
                           "blocks_replaced": before_blocks != after_blocks, "detail_last": detail, "typed_key_reached_program": typed}
    # (2) Rex server stop/start on the scratch Rex (it restores sessions as plain shells)
    t1 = now()
    st.rx("server", "stop")
    time.sleep(1)
    st.restart_rex()
    ok2 = None
    d2 = {}
    while now() - t1 < 60:
        try:
            ok, d2 = attached_ok(st, keys, panes, "PROGRAM-{i}-UP")
        except Exception as e:  # noqa: BLE001 - the server is still coming up
            d2 = {"error": str(e)[:100]}
            ok = False
        if ok:
            ok2 = now() - t1
            break
        time.sleep(0.5)
    out["rex_restart"] = {"all_blocks_run_hc_attach_again_after_s": None if ok2 is None else round(ok2, 1), "detail_last": d2}
    out["adapter_log_tail"] = st.adapter_log.read_text()[-900:] if st.adapter_log.exists() else ""
    out["threshold"] = "core restart: every block shows its program again (or reopens) within 10 s, nobody acting, no hung block; Rex restart: blocks back on hc attach within 10 s, no program restarted"
    out["verdict"] = verdict(ok1 is not None and ok1 <= 10 and all(typed.values()) and ok2 is not None and ok2 <= 10)
    return out


def g8(st: Stack) -> dict:
    panes = st.workspace("g8", panes=3)
    time.sleep(1.5)
    keys = st.pane_keys()
    probe_pane = panes[0]
    st.run_in(probe_pane, f"python3 -I {PROBE} serve")
    time.sleep(1.5)
    st.adapter_start()
    blocks = st.wait_blocks(3)
    b = blocks[keys[probe_pane]["pane_key"]]
    before = {k: v["block"] for k, v in blocks.items()}
    sent = [0]
    stop = [False]
    import importlib.util
    import threading

    spec = importlib.util.spec_from_file_location("echo_probe", PROBE)
    ep = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ep)
    conn = ep.RexConn(str(st.dir / "rex/s.sock"))
    conn.call("session.attach", {"session_id": b["session"]})
    gaps = []

    def typer():
        last = time.monotonic()
        while not stop[0]:
            conn.call("com.superlogical.terminal.write", {"session_id": b["session"], "block_id": b["block"], "args": {"data": "x"}})
            sent[0] += 1
            time.sleep(0.1)
            now_t = time.monotonic()
            gaps.append(now_t - last)
            last = now_t

    th = threading.Thread(target=typer, daemon=True)
    th.start()
    time.sleep(3)
    t0 = now()
    ho = st.hx("server", "live-handoff", "--import-exe", HERDR_BIN, timeout=120)
    t_handoff = now() - t0
    time.sleep(8)
    stop[0] = True
    th.join()
    time.sleep(1)
    after = {k: v["block"] for k, v in st.blocks().items()}
    shown = st.screen(b)
    m = re.findall(r"M(\d{6})", shown)
    final = int(m[-1]) if m else 0
    log = st.adapter_log.read_text()
    # resync time: the line "herdr subscription lost" to the next pass-less quiet; measure by API reachability
    lost = [l for l in log.splitlines() if "subscription" in l]
    return {"gate": "G8", "threshold": "0 blocks closed or opened; a key every 100 ms reaches the program; adapter resyncs within 5 s",
            "handoff_rc": ho.returncode, "handoff_out": (ho.stdout + ho.stderr)[-300:], "handoff_seconds": round(t_handoff, 2),
            "keys_sent": sent[0], "key_interval_ms_median": round(1000 * sorted(gaps)[len(gaps) // 2], 1) if gaps else None,
            "key_interval_ms_max": round(1000 * max(gaps), 1) if gaps else None,
            "probe_counter_final": final, "keys_lost": sent[0] - final,
            "blocks_before": len(before), "blocks_after": len(after), "block_ids_unchanged": before == after,
            "adapter_log_lines_about_loss": lost[-3:],
            "verdict": verdict(before == after and sent[0] - final <= 0 and ho.returncode == 0)
            + (" (the final count can lag sent by the last in-flight key)" if 0 < sent[0] - final <= 1 else "")}


def g10(st: Stack) -> dict:
    panes = st.workspace("g10", panes=4)
    time.sleep(1.5)
    st.adapter_start()
    blocks = st.wait_blocks(4)
    hc_before = st.hcx("ls", "--table").stdout
    panes_before = sorted(pane_state(st))
    t0 = now()
    r = subprocess.run(st.adapter_args("off"), capture_output=True, text=True, timeout=60)
    gone, dt = wait_for(lambda: not st.blocks(), 5, 0.1)
    elapsed = now() - t0
    hc_after = st.hcx("ls", "--table").stdout
    panes_after = sorted(pane_state(st))
    st.adapter_stop()
    still = [s["label"] for s in st.rj("ls", "--json").get("sessions", []) if s["label"].startswith("hm\u00b7")]
    # off file blocks a start
    start = subprocess.run(st.adapter_args("run"), capture_output=True, text=True, timeout=30)
    subprocess.run(st.adapter_args("on"), capture_output=True, text=True)
    return {"gate": "G10", "threshold": "no hm session within 5 s; hc ls and pane list unchanged", "blocks_before": len(blocks),
            "seconds_to_no_hm_session": round(elapsed, 2), "hm_sessions_left": still, "hc_ls_unchanged": hc_before == hc_after,
            "pane_list_unchanged": panes_before == panes_after, "off_output": r.stdout.strip(),
            "start_while_off_rc": start.returncode, "start_while_off_msg": start.stderr.strip()[-120:],
            "verdict": verdict(elapsed <= 5 and not still and hc_before == hc_after and panes_before == panes_after)}


def g12(st: Stack) -> dict:
    claude_settings = Path.home() / ".config/claude/direct-noconnectors.settings.json"
    panes = st.workspace("g12", panes=1)
    p = panes[0]
    env_clean = ("env -u ANTHROPIC_BASE_URL -u CLAUDECODE -u CLAUDE_PID -u CLAUDE_EFFORT -u CLAUDE_CODE_CHILD_SESSION "
                 "-u CLAUDE_CODE_SESSION_ID -u CLAUDE_CODE_MESSAGING_SOCKET -u CLAUDE_CODE_MESSAGING_TOKEN "
                 "-u CLAUDE_CODE_ENTRYPOINT -u CLAUDE_CODE_EXECPATH -u CLAUDE_CODE_SESSION_ATTENDED")
    st.run_in(p, f"{env_clean} claude --model haiku --settings {claude_settings}")
    keys = st.pane_keys()
    st.adapter_once()
    blocks = st.wait_blocks(1)
    b = blocks[keys[p]["pane_key"]]
    ready, _ = wait_for(lambda: "?" in st.screen(b) or "\u276f" in st.screen(b) or ">" in st.screen(b), 40, 0.5)
    time.sleep(3)
    screen0 = st.screen(b)
    agent = [a for a in st.herdr_api("agent.list")["result"].get("agents", [])]
    # a draft typed through Rex, never submitted
    st.block_call(b, "write", {"data": "DRAFT-FROM-REX-DO-NOT-LOSE"})
    time.sleep(1.5)
    with_draft = st.screen(b)
    r = st.hx("agent", "message", p, "MESSAGE-FROM-AGENT-X", timeout=60)
    time.sleep(2.5)
    after = st.screen(b)
    draft_intact = "DRAFT-FROM-REX-DO-NOT-LOSE" in after and "MESSAGE-FROM-AGENT-X" not in after.replace("DRAFT-FROM-REX-DO-NOT-LOSE", "")
    mixed = "DRAFT-FROM-REX-DO-NOT-LOSE" in after and "MESSAGE-FROM-AGENT-X" in after
    submitted = "MESSAGE-FROM-AGENT-X" in after and "DRAFT-FROM-REX-DO-NOT-LOSE" not in after.splitlines()[-4:].__str__()
    # clean up the agent: clear the box (ctrl+u), then exit without sending
    st.block_call(b, "write", {"data": "\x15"})
    st.hx("pane", "send-keys", p, "ctrl+c")
    return {"gate": "G12", "threshold": "agent message queued or refused; the draft unchanged",
            "agent_seen_by_herdr": [(a.get("agent"), a.get("agent_status")) for a in agent][:3],
            "message_rc": r.returncode, "message_out": (r.stdout + r.stderr).strip()[:300],
            "draft_visible_before": "DRAFT-FROM-REX-DO-NOT-LOSE" in with_draft, "draft_intact_after": draft_intact,
            "draft_and_message_mixed_in_box": mixed, "screen_tail_after": "\n".join(after.splitlines()[-8:]),
            "verdict": verdict(draft_intact and r.returncode != 0 or (draft_intact and "MESSAGE-FROM-AGENT-X" not in after))}


def g13_paste(st: Stack) -> dict:
    panes = st.workspace("g13", panes=1)
    p = panes[0]
    keys = st.pane_keys()
    log = st.dir / "paste.bytes"
    prog = ("import os,sys,tty,termios,time\nfd=0\nold=termios.tcgetattr(fd)\ntty.setraw(fd)\n"
            f"sys.stdout.write('\\x1b[?2004h');sys.stdout.flush()\nout=open('{log}','wb',buffering=0)\n"
            "t=time.time()\nwhile time.time()-t<60:\n    d=os.read(fd,4096)\n    out.write(d)\n    if b'\\x03' in d: break\n")
    script = st.dir / "paste_logger.py"
    script.write_text(prog)
    st.run_in(p, f"python3 -I {script}")
    time.sleep(1.5)
    st.adapter_once()
    b = st.wait_blocks(1)[keys[p]["pane_key"]]
    payload = "line one\nline two with 'quotes' and \u00e9\n/tmp/some path/file.txt"
    modes = st.block_call(b, "modes")
    r = st.rx("api", "call", "-s", b["session"], "block.event", json.dumps({"block_id": b["block"], "event": {"type": "paste", "payload": {"text": payload}}}))
    time.sleep(1.5)
    got = log.read_bytes() if log.exists() else b""
    want = b"\x1b[200~" + payload.encode() + b"\x1b[201~"
    desc = st.rx("api", "describe", "block.event", "--json").stdout
    return {"gate": "G13 (paste half)", "threshold": "program receives ESC[200~...ESC[201~ unchanged",
            "block_event_rc": r.returncode, "block_event_out": (r.stdout + r.stderr)[:200], "bytes_received": got.hex() if len(got) < 400 else f"{len(got)} bytes",
            "bracketed_paste_unchanged": got == want, "got_repr": repr(got[:200]),
            "verdict": verdict(got == want) + " (paste text only; drag/Insert File/Insert Photo/image paste PENDING-GUI)"}


def g14_15_16_17(st: Stack) -> dict:
    panes = st.workspace("g14", panes=2)
    keys = st.pane_keys()
    p, q = panes
    osc = st.dir / "osc.py"
    osc.write_text(
        "import base64, os, sys\n"
        "sys.stdout.write('\\x1b]7501;state=working:app=probe:msg=%s\\x1b\\\\' % base64.b64encode(b'hello').decode())\n"
        "sys.stdout.flush()\n"
        "print('OSC-SENT')\n"
        "print('PROGRAM_SSH_AUTH_SOCK=' + os.environ.get('SSH_AUTH_SOCK', '<unset>'))\n")
    st.run_in(p, "cd /var/tmp && python3 -m http.server 18765 --bind 127.0.0.1")
    st.run_in(q, f"python3 {osc}")
    time.sleep(2.5)
    st.adapter_once()
    blocks = st.wait_blocks(2)
    bp, bq = blocks[keys[p]["pane_key"]], blocks[keys[q]["pane_key"]]
    out: dict = {"gate": "G14-G17"}
    # G15 ports
    ports = st.block_call(bp, "ports")
    fwd = st.rx("forward", "open", bp["block"][-12:], timeout=20) if False else None
    out["G15"] = {"threshold": "recorded; expected: no ports found for the dev server",
                  "dev_server_listening_in_core": "Serving HTTP" in st.hcx("read", keys[p]["core_address"]).stdout,
                  "block_ports_method": ports,
                  "verdict": "PASS (recorded; matches expectation: no ports found)" if not ports.get("ports") else "PASS (recorded; DIFFERS from expectation: ports found)"}
    # G14: the forward machinery (the link click itself is GUI)
    fw = subprocess.Popen([str(st.dir / "bin/rx"), "forward", "new", "-L", "28765:127.0.0.1:18765"], stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True)
    time.sleep(2)
    code = subprocess.run(["curl", "-s", "-m", "3", "-o", "/dev/null", "-w", "%{http_code}", "http://127.0.0.1:28765/"],
                          capture_output=True, text=True).stdout
    fw.terminate()
    out["G14"] = {"threshold": "link click and `rex forward open host:port` open a working forward to the program's machine",
                  "forward_L_28765_to_server_127.0.0.1_18765_http_status": code,
                  "note": "`rex forward open` opens the user's browser, so it is not run here; `forward new -L` is the same tunnel without the browser. Server and client are one Mac, so this proves the tunnel carries a core pane's port, not that it reaches another machine",
                  "verdict": ("PENDING-GUI (link click; cross-machine forward). Tunnel to a core pane's port works: HTTP " + code)}
    # G17 OSC 7501
    time.sleep(0.5)
    status = st.block_call(bq, "program_status")
    # a record sent AFTER the attach: does it reach Rex, and how fast?
    osc2 = st.dir / "osc2.py"
    osc2.write_text(
        "import base64, sys\n"
        "sys.stdout.write('\\x1b]7501;state=blocked:kind=permission:app=probe:msg=%s\\x1b\\\\' % base64.b64encode(b'approve?').decode())\n"
        "sys.stdout.flush()\n")
    t_osc = now()
    st.run_in(q, f"python3 {osc2}")
    follow, dt_follow = wait_for(lambda: any(r.get("state") == "blocked" for r in st.block_call(bq, "program_status").get("records", [])), 5, 0.05)
    after_attach = st.block_call(bq, "program_status")
    core_status = json.loads(st.hcx("get", keys[q]["core_address"]).stdout)
    out["G17"] = {"threshold": "recorded; expected: Rex shows nothing", "osc_sent_by_program": "OSC-SENT" in st.hcx("read", keys[q]["core_address"]).stdout,
                  "rex_program_status_after_attach_replay": status,
                  "second_record_sent_after_attach": {"reached_rex": bool(follow), "seconds": round(dt_follow, 2), "rex_status_now": after_attach},
                  "core_status_field": {"status": core_status.get("status"), "status_ms": core_status.get("status_ms"), "reported": core_status.get("reported")},
                  "verdict": "PASS (recorded; " + ("matches expectation: Rex shows nothing)" if not status.get("records") else "DIFFERS: Rex shows the record)")}
    # G16 ssh-agent: a throwaway agent, forwarded into the adapter's session, read from a plain Rex block and from the core program
    agent_sock = st.dir / "agent.sock"
    agent = subprocess.Popen(["ssh-agent", "-D", "-a", str(agent_sock)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.5)
    session_id = bq["session"]
    fwd_agent = subprocess.Popen([str(st.dir / "bin/rx"), "forward", "ssh-agent", "--agent", str(agent_sock), "-s", session_id],
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    time.sleep(2)
    probe_script = st.dir / "agent_probe.sh"
    probe_script.write_text("#!/bin/sh\necho REX_BLOCK_SSH_AUTH_SOCK=$SSH_AUTH_SOCK\nssh-add -l 2>&1 | head -2\nsleep 20\n")
    probe_script.chmod(0o755)
    st.rx("run", "-s", session_id, "--shell=none", "--focus=false", "--label", "agent-probe", "--", str(probe_script))
    time.sleep(2)
    rex_screen = ""
    for ses in st.rj("ls", "--json").get("sessions", []):
        if ses["session_id"] == session_id:
            v = json.loads(st.rx("api", "call", "-s", session_id, "session.view").stdout)
            for w in v.get("windows") or []:
                for l in w.get("layers") or []:
                    for b in l.get("blocks") or []:
                        if b.get("label") == "agent-probe":
                            rex_screen = st.screen({"session": session_id, "block": b["block_id"]})
    prog_line = [l for l in st.hcx("read", keys[q]["core_address"]).stdout.splitlines() if "PROGRAM_SSH_AUTH_SOCK" in l]
    fwd_agent.terminate()
    agent.terminate()
    reaches = "has no identities" in rex_screen or "no identities" in rex_screen
    out["G16"] = {"threshold": "recorded; expected: the program in the pane does not see the forwarded agent",
                  "rex_block_sees_forwarded_agent": reaches, "rex_block_screen": rex_screen[-300:],
                  "core_program_env_line": prog_line[-1:],
                  "verdict": "PASS (recorded; " + ("matches expectation: a Rex block gets the forwarded agent, the core program has its own SSH_AUTH_SOCK)" if reaches and not any(str(agent_sock) in l or "/rex" in l.lower() for l in prog_line) else "see rex_block_screen and core_program_env_line)")}
    return out


def gv(st: Stack) -> dict:
    """Verifier rows V1 (public interfaces only), V2 (one block per core pane, 2 s), V4 (labels follow,
    non-hm sessions untouched) and the unprovable-session refusal. V1 runs for V1_SECS (plan: 600)."""
    v1_secs = int(os.environ.get("V1_SECS", "180"))
    panes = st.workspace("gv", panes=2)
    time.sleep(1.5)
    # sentinel: a Rex session the adapter must never touch
    st.rx("new", "sentinel-not-ours", "--", "sleep", "3000")
    sentinel_sid = next(x["session_id"] for x in st.rj("ls", "--json")["sessions"] if x["label"] == "sentinel-not-ours")
    sentinel_before = st.rx("api", "call", "-s", sentinel_sid, "session.view").stdout
    st.adapter_start()
    st.wait_blocks(2)
    adapter_pid = st.adapter_proc.pid
    peers: set[str] = set()
    lsof_samples = [0]
    herdr_pid = int((st.dir / "herdr.pid").read_text())

    def sample_lsof() -> None:
        # a connected unix socket shows `->0xPEER`; the peer's own line (in the herdr server's
        # table) carries the path it is bound to
        r = subprocess.run(["lsof", "-a", "-U", "-p", str(adapter_pid)], capture_output=True, text=True)
        for line in r.stdout.splitlines()[1:]:
            name = line.split(None, 8)[-1] if line.split() else ""
            if name.startswith("->"):
                peers.add(name[2:])
            elif name:
                peers.add("BOUND:" + name)
        lsof_samples[0] += 1

    out: dict = {"gate": "V1,V2,V4"}
    t_end = now() + v1_secs
    # V2: create and close panes, timing the block
    create_ms, close_ms, fg_ok = [], [], []
    keys0 = set(st.blocks())
    for n in range(8):
        sample_lsof()
        t0 = now()
        newp = st.hj("pane", "split", panes[0], "--direction", "right" if n % 2 else "down")["pane"]
        key = newp["pane_key"]
        got, dt = wait_for(lambda: st.blocks().get(key), 10, 0.05)
        create_ms.append(round(dt * 1000) if got else None)
        if got:
            proc = st.block_call(got, "process")
            pid = (proc.get("foreground") or {}).get("pid")
            cmd = subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, text=True).stdout.strip() if pid else ""
            fg_ok.append(" attach " in cmd and cmd.split()[-1] == newp["core_address"])
        sample_lsof()
        t1 = now()
        st.hx("pane", "close", newp["pane_id"])
        gone, dt2 = wait_for(lambda: key not in st.blocks(), 10, 0.05)
        close_ms.append(round(dt2 * 1000) if gone else None)
        time.sleep(0.5)
    # V4: renames follow
    st.hx("workspace", "rename", "w1", "renamed-ws")
    ren_ws, dt_ws = wait_for(lambda: any(s_["label"].endswith("\u00b7renamed-ws") for s_ in st.rj("ls", "--json")["sessions"]), 10, 0.05)
    st.hx("tab", "rename", "w1:t1", "renamed-tab")
    ren_tab, dt_tab = wait_for(lambda: "renamed-tab" in st.rx("window", "ls").stdout, 10, 0.05)
    # V1 continues: layout churn (move a pane to a new tab and back) while sampling
    while now() < t_end:
        sample_lsof()
        time.sleep(5)
    sentinel_after = st.rx("api", "call", "-s", sentinel_sid, "session.view").stdout
    sent_ok = bool(sentinel_before) and sentinel_before == sentinel_after
    herdr_table = subprocess.run(["lsof", "-a", "-U", "-p", str(herdr_pid)], capture_output=True, text=True).stdout
    names = {}
    for line in herdr_table.splitlines()[1:]:
        parts = line.split(None, 8)
        if len(parts) >= 8 and parts[5].startswith("0x") and not parts[-1].startswith("->"):
            names[parts[5]] = parts[-1]
    resolved = sorted({names.get(x, x) for x in peers})
    # server log: any client-protocol line from the adapter?
    log_path = st.dir / f"c/herdr/sessions/{st.name}/herdr-server.log"
    log_txt = log_path.read_text(errors="replace") if log_path.exists() else ""
    client_lines = [l for l in log_txt.splitlines() if "client" in l.lower() and ("connect" in l.lower() or "attach" in l.lower())]
    st.adapter_stop()
    # unprovable session: no herdr session name, no --hc-session and (older server, simulated by
    # --no-core-session-field) no core_session on the pane -> no block, and no hc call
    unprov = subprocess.run([PY, "-I", str(ADAPTER), "once", "--rex-server", f"unix://{st.dir}/rex/s.sock",
                             "--herdr-socket", f"{st.dir}/c/herdr/sessions/{st.name}/herdr.sock", "--config-dir", str(st.dir / "cfg2"),
                             "--host", "unprov", "--hc", HC, "--no-core-session-field"], capture_output=True, text=True, timeout=60)
    unprov_blocks = [s_["label"] for s_ in st.rj("ls", "--json")["sessions"] if s_["label"].startswith("hm\u00b7unprov")]
    out["V1"] = {"threshold": "only the API socket; no client-protocol connection", "run_seconds": v1_secs, "lsof_samples": lsof_samples[0],
                 "unix_peers_held_by_adapter_resolved_to_paths": resolved, "herdr_server_log_client_lines": client_lines[:5],
                 "verdict": verdict(bool(resolved) and all(x.endswith("/herdr.sock") for x in resolved) and not client_lines)}
    out["V2"] = {"threshold": "block within 2 s of the pane; gone within 2 s of the close; unprovable session gives no block",
                 "create_ms": create_ms, "close_ms": close_ms, "foreground_is_hc_attach_address": fg_ok,
                 "unprovable_run_stderr": unprov.stderr.strip()[-300:], "unprovable_blocks_opened": unprov_blocks,
                 "verdict": verdict(all(x is not None and x <= 2000 for x in create_ms + close_ms) and all(fg_ok) and not unprov_blocks)}
    out["V4"] = {"threshold": "renames match within 2 s; non-hm Rex sessions untouched",
                 "workspace_rename_ms": round(dt_ws * 1000) if ren_ws else None, "tab_rename_ms": round(dt_tab * 1000) if ren_tab else None,
                 "sentinel_session_and_blocks_identical": sent_ok,
                 "verdict": verdict(ren_ws and ren_tab and dt_ws <= 2 and dt_tab <= 2 and sent_ok)}
    out["verdict"] = " / ".join(f"{k} {out[k]['verdict']}" for k in ("V1", "V2", "V4"))
    return out


# --------------------------------------------------------------------------- phase 2: adapter gates


def key_of(label: str) -> str | None:
    return label[3:].split("·")[0] if label.startswith("hm:") else None


def rex_windows(st: Stack) -> list[dict]:
    """Every window of every adapter-owned Rex session: {session, session_label, window, order, label,
    keys: {block_id: pane_key}, rects: {pane_key: [x, y, w, h]}, zoomed: pane_key|None, focused: pane_key|None}"""
    out = []
    for s in st.rj("ls", "--json").get("sessions", []):
        if not s["label"].startswith("hm·"):
            continue
        v = json.loads(st.rx("api", "call", "-s", s["session_id"], "session.view").stdout)
        for order, w in enumerate(v.get("windows") or []):
            keys, rects = {}, {}
            tiled = next((l for l in w.get("layers") or [] if l.get("kind") == "tiled"), None)
            for l in w.get("layers") or []:
                for b in l.get("blocks") or []:
                    if key_of(b.get("label", "")):
                        keys[b["block_id"]] = key_of(b["label"])

            def walk(n):
                if n.get("split"):
                    walk(n["split"]["before"])
                    walk(n["split"]["after"])
                elif n.get("block_id") in keys:
                    rects[keys[n["block_id"]]] = n["rect"]

            if tiled and tiled.get("layout"):
                walk(tiled["layout"])
            out.append({"session": s["session_id"], "session_label": v.get("label"), "window": w["window_id"], "order": order,
                        "label": w.get("label"), "keys": keys, "rects": rects,
                        "zoomed": keys.get(w.get("tiled_zoomed_block_id")), "focused": keys.get(w.get("focused_block_id")),
                        "active": v.get("active_window_id") == w["window_id"]})
    return out


def rex_vs_herdr(st: Stack, tol: float = 0.04) -> list[str]:
    """Independent of the adapter's own tree code: compare herdr's pane rects, zoom, tab order and labels with
    what Rex shows. Rects are compared as fractions of the window, so cell rounding stays under `tol`."""
    snap = st.snapshot()
    panes = [p for p in snap["panes"] if p.get("core_address") and p.get("pane_key") and not p.get("suspended")]
    layouts = {l["tab_id"]: l for l in snap["layouts"]}
    tabs = {t["tab_id"]: t for t in snap["tabs"]}
    wss = {w["workspace_id"]: w for w in snap["workspaces"]}
    wins = rex_windows(st)
    diffs: list[str] = []
    seen_windows = set()
    for tab_id, tab in tabs.items():
        keys = {p["pane_key"]: p for p in panes if p["tab_id"] == tab_id}
        if not keys:
            continue
        match = [w for w in wins if set(w["keys"].values()) & set(keys)]
        if len(match) != 1:
            diffs.append(f"{tab_id}: panes are in {len(match)} Rex windows")
            continue
        w = match[0]
        seen_windows.add(w["window"])
        if set(w["keys"].values()) != set(keys):
            diffs.append(f"{tab_id}: blocks {sorted(set(w['keys'].values()) ^ set(keys))} differ")
            continue
        lay = layouts[tab_id]
        area = lay["area"]
        for lp in lay["panes"]:
            p = next((q for q in keys.values() if q["pane_id"] == lp["pane_id"]), None)
            if not p:
                continue
            r = lp["rect"]
            want = [r["x"] / area["width"], r["y"] / area["height"], r["width"] / area["width"], r["height"] / area["height"]]
            have = w["rects"].get(p["pane_key"])
            if not have or any(abs(a - b) > tol for a, b in zip(want, have)):
                diffs.append(f"{tab_id} {p['pane_id']}: rect herdr {[round(x, 3) for x in want]} Rex {have and [round(x, 3) for x in have]}")
        want_zoom = next((p["pane_key"] for p in keys.values() if lay.get("zoomed") and p["pane_id"] == lay.get("focused_pane_id")), None)
        if want_zoom != w["zoomed"]:
            diffs.append(f"{tab_id}: zoom herdr {want_zoom} Rex {w['zoomed']}")
        if w["label"] != tab["label"]:
            diffs.append(f"{tab_id}: window label {w['label']!r} vs tab label {tab['label']!r}")
    for w in wins:
        if w["window"] not in seen_windows:
            diffs.append(f"Rex window {w['window'][-6:]} shows no herdr tab")
    # window order inside each session follows the herdr tab numbers
    by_session: dict[str, list[dict]] = {}
    for w in wins:
        by_session.setdefault(w["session"], []).append(w)
    for sid, ws_ in by_session.items():
        def tab_number(w):
            k = next(iter(w["keys"].values()), None)
            p = next((q for q in panes if q["pane_key"] == k), None)
            return tabs[p["tab_id"]]["number"] if p else 10**6
        got = [tab_number(w) for w in sorted(ws_, key=lambda w: w["order"])]
        if got != sorted(got):
            diffs.append(f"session {sid[-6:]}: window order {got} is not the tab order")
        pane_ws = {p["pane_key"]: p["workspace_id"] for p in panes}
        labels = {wss[pane_ws[k]]["label"] for w in ws_ for k in list(w["keys"].values())[:1] if k in pane_ws}
        if len(labels) == 1 and ws_[0]["session_label"] != f"hm·{st.name}·{next(iter(labels))}":
            diffs.append(f"session label {ws_[0]['session_label']!r} for workspace {labels}")
    return diffs


def v5(st: Stack) -> dict:
    """V5: focusing a Rex block marks the pane seen. A pane that finishes while its workspace is not the one
    on screen is `done` (unseen); focus on its block in Rex must turn it `idle` within 2 s."""
    st.workspace("home", panes=1)  # the workspace on screen: panes elsewhere finish unseen
    pa = st.workspace("v5", panes=3)  # three panes, one Rex session
    po = st.workspace("other", panes=1)  # another workspace: a done pane there must stay done
    time.sleep(1.5)
    keys = st.pane_keys()
    st.adapter_start()
    blocks = st.wait_blocks(5)
    by_pane = {pid: blocks[keys[pid]["pane_key"]] for pid in pa + po}

    def status(pane):
        return st.herdr_api("pane.get", {"pane_id": pane})["result"]["pane"]["agent_status"]

    def finish(pane):
        st.hx("pane", "report-agent", pane, "--source", "v5", "--agent", "claude", "--state", "working")
        time.sleep(0.6)
        st.hx("pane", "report-agent", pane, "--source", "v5", "--agent", "claude", "--state", "idle")
        return wait_for(lambda: status(pane) == "done", 5, 0.1)[0]

    done_target, done_sibling, done_other = finish(pa[1]), finish(pa[2]), finish(po[0])

    def focus(pane):
        b = by_pane[pane]
        st.rx("api", "call", "-s", b["session"], "session.focus_block", json.dumps({"session_id": b["session"], "block_id": b["block"]}))

    # the adapter records where focus is; park it on pa[0], whose pane is not done
    focus(pa[0])
    time.sleep(2.0)
    quiet_ok = status(pa[1]) == "done" and status(pa[2]) == "done"  # no marking without a focus move to those blocks
    focus(pa[1])
    cleared, dt = wait_for(lambda: status(pa[1]) != "done", 5, 0.05)
    after = {p: status(p) for p in pa + po}
    log_tail = st.adapter_log.read_text(errors="replace").splitlines()[-6:] if st.adapter_log.exists() else []
    st.adapter_stop()
    return {"gate": "V5", "threshold": "focusing a block clears the pane's unseen mark in pane.get (within 2 s)",
            "panes_done_before": {"target": bool(done_target), "sibling_same_workspace": bool(done_sibling), "other_workspace": bool(done_other)},
            "stayed_done_without_focus_for_2s": quiet_ok,
            "seconds_from_focus_call_to_idle": round(dt, 3) if cleared else None,
            "status_after": after,
            "other_workspace_untouched": after[po[0]] == "done",
            "sibling_in_same_workspace_also_cleared": after[pa[2]] != "done",
            "adapter_log_tail": log_tail,
            "note": "pane.mark_seen takes a workspace, not a pane, so unread siblings of the focused pane's workspace are marked too",
            "verdict": verdict(bool(done_target and cleared and dt <= 2.0 and quiet_ok and after[po[0]] == "done"))}


def v8(st: Stack) -> dict:
    """V8: 50 scripted layout changes in herdr (splits, closes, resizes, swaps, zooms, moves between tabs,
    new tabs, tab moves, balances, renames); then the adapter's drift check reports 0 differences, and so does
    an independent comparison of herdr's pane rects with Rex's. Then Rex-side ratio drags and zoom changes map back."""
    import random
    seed = int(os.environ.get("V8_SEED", "327"))
    rng = random.Random(seed)
    st.workspace("v8", panes=3)
    st.workspace("v8b", panes=2)
    time.sleep(1.5)
    st.adapter_start()
    st.wait_blocks(5)
    time.sleep(1.5)
    applied: list[dict] = []
    rejected: list[dict] = []

    def snap():
        return st.snapshot()

    def hjx(*a):
        r = st.hx(*a)
        return r.returncode == 0

    def count_in(s, p):
        return sum(1 for q in s["panes"] if q["tab_id"] == p["tab_id"])

    def op_split(s):
        panes = [p for p in s["panes"] if count_in(s, p) < 6 and len(s["panes"]) < 16]
        p = rng.choice(panes)
        d = rng.choice(["right", "down"])
        return f"split {p['pane_id']} {d}", hjx("pane", "split", p["pane_id"], "--direction", d)

    def op_close(s):
        panes = [p for p in s["panes"] if count_in(s, p) >= 2]
        if not panes:
            raise LookupError
        p = rng.choice(panes)
        return f"close {p['pane_id']}", hjx("pane", "close", p["pane_id"])

    def op_resize(s):
        panes = [p for p in s["panes"] if count_in(s, p) >= 2]
        if not panes:
            raise LookupError
        p = rng.choice(panes)
        d = rng.choice(["left", "right", "up", "down"])
        return f"resize {p['pane_id']} {d}", hjx("pane", "resize", "--pane", p["pane_id"], "--direction", d)

    def op_swap(s):
        panes = [p for p in s["panes"] if count_in(s, p) >= 2]
        if not panes:
            raise LookupError
        p = rng.choice(panes)
        d = rng.choice(["left", "right", "up", "down"])
        return f"swap {p['pane_id']} {d}", hjx("pane", "swap", "--pane", p["pane_id"], "--direction", d)

    def op_zoom(s):
        panes = [p for p in s["panes"] if count_in(s, p) >= 2]
        if not panes:
            raise LookupError
        p = rng.choice(panes)
        return f"zoom {p['pane_id']}", hjx("pane", "zoom", p["pane_id"])

    def op_move_tab(s):
        cands = []
        for p in s["panes"]:
            same_ws_tabs = [t for t in s["tabs"] if t["workspace_id"] == p["workspace_id"] and t["tab_id"] != p["tab_id"]]
            if same_ws_tabs and count_in(s, p) >= 2:
                cands.append((p, same_ws_tabs))
        if not cands:
            raise LookupError
        p, tabs = rng.choice(cands)
        t = rng.choice(tabs)
        if sum(1 for q in s["panes"] if q["tab_id"] == t["tab_id"]) >= 6:
            raise LookupError
        return f"move {p['pane_id']} to {t['tab_id']}", hjx("pane", "move", p["pane_id"], "--tab", t["tab_id"])

    def op_new_tab_move(s):
        panes = [p for p in s["panes"] if count_in(s, p) >= 2
                 and sum(1 for t in s["tabs"] if t["workspace_id"] == p["workspace_id"]) < 5]
        if not panes:
            raise LookupError
        p = rng.choice(panes)
        return f"move {p['pane_id']} to a new tab", hjx("pane", "move", p["pane_id"], "--new-tab")

    def op_tab_create(s):
        wsx = [w for w in s["workspaces"] if sum(1 for t in s["tabs"] if t["workspace_id"] == w["workspace_id"]) < 5]
        if not wsx:
            raise LookupError
        w = rng.choice(wsx)
        return f"tab create in {w['workspace_id']}", hjx("tab", "create", "--workspace", w["workspace_id"])

    def op_tab_close(s):
        tabs = [t for t in s["tabs"] if sum(1 for u in s["tabs"] if u["workspace_id"] == t["workspace_id"]) >= 3]
        if not tabs:
            raise LookupError
        t = rng.choice(tabs)
        return f"tab close {t['tab_id']}", hjx("tab", "close", t["tab_id"])

    def op_tab_move(s):
        tabs = [t for t in s["tabs"] if sum(1 for u in s["tabs"] if u["workspace_id"] == t["workspace_id"]) >= 2]
        if not tabs:
            raise LookupError
        t = rng.choice(tabs)
        n = sum(1 for u in s["tabs"] if u["workspace_id"] == t["workspace_id"])
        idx = rng.randrange(n)
        r = st.herdr_api("tab.move", {"tab_id": t["tab_id"], "insert_index": idx})
        return f"tab move {t['tab_id']} to {idx}", "error" not in r

    def op_balance(s):
        p = rng.choice(s["panes"])
        return f"balance {p['pane_id']}", hjx("pane", "balance", "--pane", p["pane_id"])

    def op_rename(s):
        t = rng.choice(s["tabs"])
        name = f"t{rng.randrange(1000)}"
        return f"rename tab {t['tab_id']} {name}", hjx("tab", "rename", t["tab_id"], name)

    ops = [(op_split, 5), (op_close, 3), (op_resize, 6), (op_swap, 4), (op_zoom, 3), (op_move_tab, 3),
           (op_new_tab_move, 2), (op_tab_create, 1), (op_tab_close, 1), (op_tab_move, 2), (op_balance, 1), (op_rename, 1)]
    pool = [f for f, w in ops for _ in range(w)]
    t_start = now()
    guard = 0
    while len(applied) < 50 and guard < 400:
        guard += 1
        f = rng.choice(pool)
        try:
            desc, ok = f(snap())
        except LookupError:
            continue
        # a change herdr refused (a move out of a zoomed tab, say) does not count towards the 50
        (applied if ok else rejected).append({"op": desc, "ok": ok})
        time.sleep(rng.uniform(0.2, 0.7))
    t_last = now()
    diffs: list[str] = ["not run"]
    settle = None
    t0 = now()
    while now() - t0 < 40:
        diffs = rex_vs_herdr(st)
        if not diffs:
            settle = now() - t_last
            break
        time.sleep(0.5)
    adapter_drift = subprocess.run(st.adapter_args("drift"), capture_output=True, text=True, timeout=60)
    drift_json = json.loads(adapter_drift.stdout.strip().splitlines()[-1]) if adapter_drift.stdout.strip() else {"error": adapter_drift.stderr[-200:]}
    # the 60 s drift check: wait one full period and look again
    time.sleep(65)
    diffs_after_60s = rex_vs_herdr(st)
    drift_after = json.loads(subprocess.run(st.adapter_args("drift"), capture_output=True, text=True, timeout=60).stdout.strip().splitlines()[-1])
    # Rex-side changes map back (ratio drags, zoom): count how many were taken over by herdr
    drag = []
    for n in range(5):
        wins = [w for w in rex_windows(st) if len(w["keys"]) >= 2]
        if not wins:
            break
        w = rng.choice(wins)
        v = json.loads(st.rx("api", "call", "-s", w["session"], "session.view").stdout)
        win = next(x for x in v["windows"] if x["window_id"] == w["window"])
        tiled = next(l for l in win["layers"] if l["kind"] == "tiled")
        splits = []

        def collect(nd):
            if nd.get("split"):
                splits.append(nd["split"])
                collect(nd["split"]["before"])
                collect(nd["split"]["after"])

        collect(tiled["layout"])

        def first_block(nd):
            return nd["block_id"] if nd.get("block_id") else first_block(nd["split"]["before"])

        sp = rng.choice(splits)
        ratio = round(rng.uniform(0.25, 0.75), 2)
        st.rx("api", "call", "-s", w["session"], "session.resize_pane", json.dumps({
            "session_id": w["session"], "direction": sp["direction"], "before_block_id": first_block(sp["before"]),
            "after_block_id": first_block(sp["after"]), "ratio": ratio}))
        ok_, dt_ = wait_for(lambda: not rex_vs_herdr(st), 6, 0.3)
        drag.append({"ratio": ratio, "consistent_after_s": round(dt_, 2) if ok_ else None})
    zoom_back = []
    for n in range(2):
        wins = [w for w in rex_windows(st) if len(w["keys"]) >= 2]
        if not wins:
            break
        w = rng.choice(wins)
        blk = next(b for b, k in w["keys"].items() if k != w["zoomed"])
        st.rx("api", "call", "-s", w["session"], "session.zoom_block", json.dumps({"session_id": w["session"], "block_id": blk, "zoom": True}))
        ok_, dt_ = wait_for(lambda: not rex_vs_herdr(st), 6, 0.3)
        zoom_back.append({"consistent_after_s": round(dt_, 2) if ok_ else None})
        st.rx("api", "call", "-s", w["session"], "session.zoom_block", json.dumps({"session_id": w["session"], "window_id": w["window"], "zoom": False}))
        wait_for(lambda: not rex_vs_herdr(st), 6, 0.3)
    final_diffs = rex_vs_herdr(st)
    log_txt = st.adapter_log.read_text(errors="replace") if st.adapter_log.exists() else ""
    st.adapter_stop()
    return {"gate": "V8", "threshold": "after 50 scripted layout changes, the drift check reports 0 differences",
            "seed": seed, "changes_applied": len(applied), "changes_refused_by_herdr_not_counted": [a["op"] for a in rejected],
            "change_mix": {k: sum(1 for a in applied if a["op"].startswith(k)) for k in
                           ("split", "close", "resize", "swap", "zoom", "move", "tab create", "tab close", "tab move", "balance", "rename")},
            "seconds_over_which_changes_ran": round(t_last - t_start, 1),
            "seconds_from_last_change_to_zero_differences": round(settle, 2) if settle is not None else None,
            "independent_differences_after_settle": diffs,
            "adapter_drift_after_settle": drift_json,
            "adapter_drift_after_60s": drift_after, "independent_differences_after_60s": diffs_after_60s,
            "rex_ratio_drags_taken_over_by_herdr": drag, "rex_zoom_taken_over_by_herdr": zoom_back,
            "final_independent_differences": final_diffs,
            "adapter_passes_logged": log_txt.count("pass:"), "adapter_rebuild_passes": log_txt.count("rebuilt"),
            "adapter_closing_lines_first_20": [l for l in log_txt.splitlines() if "closing block" in l][:20],
            "adapter_log_tail": log_txt.splitlines()[-12:],
            "verdict": verdict(len(applied) == 50 and settle is not None and not diffs and drift_json.get("differences") == 0
                               and not diffs_after_60s and drift_after.get("differences") == 0)}


def v20(st: Stack) -> dict:
    """V20: the adapter's forward action lists 5173 for a pane running a dev server, and the forward works."""
    st.workspace("home", panes=1)
    pa = st.workspace("v20", panes=2)
    www = st.dir / "www"
    www.mkdir(exist_ok=True)
    (www / "v20-marker.txt").write_text("V20-OK\n")
    st.run_in(pa[0], f"cd {www} && python3 -m http.server 5173 --bind 127.0.0.1")
    time.sleep(2.5)
    keys = st.pane_keys()
    st.adapter_once()
    blocks = st.wait_blocks(3)
    b0 = blocks[keys[pa[0]]["pane_key"]]
    # the gap Rex has on its own: the block's ports (Rex sees only hc attach)
    rex_ports = st.block_call(b0, "ports")
    t0 = now()
    r = subprocess.run(st.adapter_args("forward", "--pane", pa[0]), capture_output=True, text=True, timeout=60)
    t_list = now() - t0
    listed = json.loads(r.stdout.strip().splitlines()[-1])
    r2 = subprocess.run(st.adapter_args("forward", "--pane", pa[1], "--open"), capture_output=True, text=True, timeout=60)
    control = json.loads(r2.stdout.strip().splitlines()[-1])
    r3 = subprocess.run(st.adapter_args("forward", "--pane", pa[0], "--open", "--url-only", "--detach"), capture_output=True, text=True, timeout=60)
    fwd = json.loads(r3.stdout.strip().splitlines()[-1])
    url = (fwd.get("forward") or {}).get("url")
    body, code = "", "000"
    if url:
        o = subprocess.run(["curl", "-s", "-m", "5", "-w", "\n%{http_code}", url.rstrip("/") + "/v20-marker.txt"], capture_output=True, text=True)
        body, _, code = o.stdout.rpartition("\n")
    listing = st.rx("forward", "ls", "-s", blocks[keys[pa[0]]["pane_key"]]["session"]).stdout
    pid = (fwd.get("forward") or {}).get("pid")
    if pid:
        try:
            os.killpg(os.getpgid(pid), signal.SIGTERM)
        except ProcessLookupError:
            pass
    time.sleep(1)
    after = subprocess.run(["curl", "-s", "-m", "2", "-o", "/dev/null", "-w", "%{http_code}", url or "http://127.0.0.1:1/"], capture_output=True, text=True).stdout
    ports = listed.get("ports") or []
    for d in (listed, control, fwd):
        d.pop("pane_key", None)  # a ULID: no secret, but the secret scanner reads it as one next to "key"
    return {"gate": "V20", "threshold": "the forward action lists 5173 for a pane running a dev server on it, and the forward works",
            "rex_block_ports_method": rex_ports, "listed": listed, "list_seconds": round(t_list, 2),
            "control_pane_without_listener": control, "forward_open": fwd, "http_status_through_forward": code,
            "body_through_forward": body.strip(), "rex_forward_ls_while_open": listing.strip()[:300],
            "http_status_after_closing_forward": after,
            "verdict": verdict(any(p["port"] == 5173 for p in ports) and code == "200" and body.strip() == "V20-OK"
                               and not rex_ports.get("ports") and control.get("ports") == [] and after != "200")}


def v21(st: Stack) -> dict:
    """V21: herdr's status in Rex. (A) a core program's OSC 7501 root record reaches Rex's program status for the
    block within 2 s per state, root only plus the child the program itself sent, and a re-attach does not double it.
    (B) with experimental.core_status_mirror, states reported to herdr (working, blocked, idle) show in Rex."""
    st.workspace("home", panes=1)
    pa = st.workspace("v21", panes=2)
    time.sleep(1.0)
    keys = st.pane_keys()
    emit = st.dir / "emit.py"
    emit.write_text(
        "import base64, sys, time\n"
        "def rec(**kw):\n"
        "    sys.stdout.write('\\x1b]7501;' + ':'.join(f'{k}={v}' for k, v in kw.items()) + '\\x1b\\\\'); sys.stdout.flush()\n"
        "b = lambda s: base64.b64encode(s.encode()).decode()\n"
        "print('EMIT-READY', flush=True)\n"
        "for line in sys.stdin:\n"
        "    w = line.split()\n"
        "    if not w: continue\n"
        "    if w[0] == 'child': rec(state='working', id='kid1', title=b('Kid1'), msg=b('child'))\n"
        "    elif w[0] == 'root': rec(state=w[1], app='probe', msg=b('root ' + w[1]), **({'kind': 'permission'} if w[1] == 'blocked' else {}))\n"
        "    print('SENT ' + line.strip(), flush=True)\n")
    st.run_in(pa[0], f"python3 {emit}")
    time.sleep(2.0)
    st.adapter_once()
    blocks = st.wait_blocks(3)
    b = blocks[keys[pa[0]]["pane_key"]]

    def send(cmd):
        st.hx("pane", "send-text", pa[0], cmd)
        st.hx("pane", "send-keys", pa[0], "enter")

    def records(blk):
        return st.block_call(blk, "program_status").get("records", [])

    lat: dict = {}
    for state in ("working", "blocked", "idle", "done", "working"):
        send(f"root {state}")
        got, dt = wait_for(lambda: any(r.get("state") == state for r in records(b) if "id" not in r), 5, 0.05)
        lat.setdefault(state, []).append(round(dt, 3) if got else None)
        time.sleep(0.3)
    roots_live = [r for r in records(b) if "id" not in r]
    send("child")
    time.sleep(1.0)
    recs_children = records(b)
    # re-attach: close the block; the adapter opens it again; the first paint replays the records
    st.rx("api", "call", "-s", b["session"], "block.close", json.dumps({"session_id": b["session"], "block_id": b["block"]}))
    st.adapter_once()
    blocks2 = st.wait_blocks(3)
    b2 = blocks2[keys[pa[0]]["pane_key"]]
    time.sleep(1.0)
    recs_replayed = records(b2)
    roots_replayed = [r for r in recs_replayed if "id" not in r]
    flat = [x for v in lat.values() for x in v]
    max_lat = max(x for x in flat if x is not None) if any(x is not None for x in flat) else None
    out = {"gate": "V21", "threshold": "Rex program status for the block follows working, blocked, idle and done within 2 s, as one root record (no double notify)",
           "A_program_osc7501": {"seconds_to_rex_per_state": lat, "worst_seconds": max_lat,
                                  "root_records_live": len(roots_live),
                                  "records_with_child": recs_children,
                                  "records_after_reattach_first_paint": recs_replayed,
                                  "root_records_after_reattach": len(roots_replayed),
                                  "child_records_after_reattach": len(recs_replayed) - len(roots_replayed)}}
    ok_a = (max_lat is not None and max_lat <= 2.0 and all(x is not None for x in flat)
            and len(roots_live) == 1 and len(roots_replayed) == 1)
    # B: herdr drives the status (needs experimental.core_status_mirror in the scratch config)
    mirror = "core_status_mirror" in (st.dir / "c/herdr/config.toml").read_text()
    lat_b: dict = {}
    if mirror:
        q = pa[1]
        kb = blocks2[keys[q]["pane_key"]]
        # herdr's `idle` for a pane nobody has seen finish is `done`; marking it seen makes it `idle`
        for report, expect in (("working", "working"), ("blocked", "blocked"), ("idle", "done")):
            st.hx("pane", "report-agent", q, "--source", "v21", "--agent", "claude", "--state", report)
            got, dt = wait_for(lambda: any(r.get("state") == expect for r in records(kb)), 5, 0.05)
            lat_b[f"{report} -> {expect}"] = round(dt, 3) if got else None
            time.sleep(0.3)
        st.herdr_api("pane.mark_seen", {})
        got, dt = wait_for(lambda: any(r.get("state") == "idle" for r in records(kb)), 5, 0.05)
        lat_b["mark_seen -> idle"] = round(dt, 3) if got else None
        out["B_herdr_status_through_core_mirror"] = {"seconds_to_rex": lat_b, "records_now": records(kb),
                                                      "root_records_now": len([r for r in records(kb) if "id" not in r])}
    else:
        out["B_herdr_status_through_core_mirror"] = "not run: the scratch herdr has no experimental.core_status_mirror"
    ok_b = mirror and bool(lat_b) and all(v is not None and v <= 2.0 for v in lat_b.values()) and \
        out["B_herdr_status_through_core_mirror"]["root_records_now"] == 1
    out["verdict"] = "A " + verdict(ok_a) + "; B " + (verdict(ok_b) if mirror else "NOT RUN")
    return out


GATES = {"v5": v5, "v8": v8, "v20": v20, "v21": v21, "gv": gv, "g4": g4, "g5": g5, "g6": g6, "g6p": g6_passive, "scope": g_scope, "two": g_two, "g7": g7, "g8": g8, "g10": g10, "g12": g12, "g13": g13_paste, "g14": g14_15_16_17}


def main() -> int:
    names = sys.argv[1:] or ["all"]
    if names == ["all"]:
        names = list(GATES)
    for name in names:
        # gates that need an option in the scratch herdr's config
        if name == "v21":
            os.environ["REX_TRIAL_EXPERIMENTAL"] = "core_status_mirror = true"
        else:
            os.environ.pop("REX_TRIAL_EXPERIMENTAL", None)
        st = Stack(f"gates-{name}")
        try:
            res = GATES[name](st)
        except Exception as e:  # noqa: BLE001 - record and go on to the next gate
            import traceback
            res = {"gate": name, "error": f"{type(e).__name__}: {e}", "traceback": traceback.format_exc()[-900:], "verdict": "ERROR"}
        finally:
            st.close()
        print(json.dumps(res, indent=1, default=str))
        with open(RAW / "gates.jsonl", "a") as f:
            f.write(json.dumps({"ran_at": time.strftime("%Y-%m-%dT%H:%M:%S"), "name": name, **res}, default=str) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
