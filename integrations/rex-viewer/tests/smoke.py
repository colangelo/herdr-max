#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""`just rex-viewer-smoke`: the Rex viewer's smoke test (D4) and the gate G11 shim test.

 1. the smoke test passes on the installed Rex (a throwaway Rex server, never the user's);
 2. with a shim `rex` that drops one field from `session.set_block_label`, the adapter's start
    gate (`check`) exits non-zero, names that method on stderr, posts a herdr notification that
    names it, and leaves every Rex session as it was (a scratch herdr and Rex are used);
 3. the same gate with the unbroken shim exits 0.

Needs: the Rex CLI, herdr-max, hc. Everything it starts is scratch (scripts/rex_viewer/stack.sh)
and is stopped at the end. It is not part of `just check`.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
ADAPTER = ROOT / "integrations/rex-viewer/herdr_rex.py"
STACK = ROOT / "scripts/rex_viewer/stack.sh"
NAME = "rex-smoke"
failures: list[str] = []


def check(cond: bool, what: str) -> None:
    print(("ok   " if cond else "FAIL ") + what, flush=True)
    if not cond:
        failures.append(what)


def adapter(stack: Path, cmd: str, *extra: str, env: dict | None = None) -> subprocess.CompletedProcess:
    full = [sys.executable, "-I", str(ADAPTER), cmd,
            "--rex-server", f"unix://{stack}/rex/s.sock",
            "--herdr-socket", f"{stack}/c/herdr/sessions/{NAME}/herdr.sock", "--herdr-session", NAME,
            "--config-dir", str(stack / "cfg"), "--host", NAME, *extra]
    e = {**os.environ, **(env or {})}
    return subprocess.run(full, capture_output=True, text=True, env=e, timeout=120)


def rex_json(stack: Path, *args: str) -> dict:
    r = subprocess.run([str(stack / "bin/rx"), *args], capture_output=True, text=True, timeout=30)
    return json.loads(r.stdout)


def main() -> int:
    stack = Path(subprocess.run([str(STACK), "up", NAME], capture_output=True, text=True, check=True).stdout.strip())
    try:
        # 1. the smoke test itself
        r = adapter(stack, "smoke")
        check(r.returncode == 0 and "smoke: pass" in r.stdout, f"smoke test passes on the installed Rex ({r.stdout.strip()[:60]} {r.stderr.strip()[-120:]})")

        # sentinels: a non-hm session and an hm session; the failing gate must leave both alone
        for label in ("not-ours", f"hm·{NAME}·sentinel"):
            subprocess.run([str(stack / "bin/rx"), "new", label, "--", "sleep", "300"], capture_output=True, check=True)
        before = rex_json(stack, "ls", "--json")

        # 2. the shim: one method changes its schema
        shim = str(HERE / "shim_rex.py")
        real_rex = os.environ.get("REXBIN") or str(
            Path.home() / "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex")
        env = {"REX_SHIM_REAL": real_rex, "REX_SHIM_BREAK": "session.set_block_label"}
        # notification.show is a toast: herdr shows it only to an attached TUI client (headless it
        # answers no_foreground_client and keeps nothing), so a private tmux holds one
        tmux = f"rexsmoke{os.getpid()}"
        subprocess.run(["tmux", "-L", tmux, "-f", "/dev/null", "new-session", "-d", "-x", "220", "-y", "50", str(stack / "bin/hx")],
                       check=True)
        time.sleep(3)
        try:
            r = adapter(stack, "check", "--rex", shim, env=env)
            check(r.returncode != 0, f"broken session.set_block_label: gate exits non-zero (rc {r.returncode})")
            check("session.set_block_label" in r.stderr, "stderr names session.set_block_label")
            refused = (stack / "cfg/refused").read_text() if (stack / "cfg/refused").exists() else ""
            check("session.set_block_label" in refused, "the refusal marker file names the method")
            seen = ""
            for _ in range(20):
                seen = subprocess.run(["tmux", "-L", tmux, "capture-pane", "-p", "-t", "0"], capture_output=True, text=True).stdout
                if "set_block_label" in seen:
                    break
                time.sleep(0.25)
            check("set_block_label" in seen, "the herdr toast names the method (read from the TUI client's screen)")
        finally:
            subprocess.run(["tmux", "-L", tmux, "kill-server"], capture_output=True)
        after = rex_json(stack, "ls", "--json")
        check(before == after, "no Rex session was touched (listing before and after is identical)")

        # 3. positive control: the same shim without the break passes the gate
        r = adapter(stack, "check", "--rex", shim, env={"REX_SHIM_REAL": real_rex, "REX_SHIM_BREAK": ""})
        check(r.returncode == 0, f"unbroken shim passes the gate (rc {r.returncode}: {r.stderr.strip()[-160:]})")
    finally:
        subprocess.run([str(STACK), "down", NAME], capture_output=True)
    print("FAILED" if failures else "rex-viewer-smoke: all passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
