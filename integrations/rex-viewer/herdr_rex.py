#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""herdr-rex: show herdr-core panes as Rex blocks (phase 1 plus the phase-2 adapter tasks).

openspec/changes/rex-viewer-over-herdr-core, decisions D1-D6. A separate process, standard
library only. It reads herdr only through the public JSON socket API (`session.snapshot`
plus `events.subscribe`), reaches programs only by running `hc attach` inside Rex blocks, and
drives Rex only through the Rex CLI (`rex api call`, `rex events`, `rex do`). It never opens
the private TUI client socket and links no herdr code.

    herdr_rex.py run      keep one Rex block per core pane until stopped
    herdr_rex.py once     one reconcile pass, then exit
    herdr_rex.py status   print what exists and what the adapter would do (JSON)
    herdr_rex.py check    pin check and, when the pin differs, the smoke test (D4)
    herdr_rex.py smoke    the smoke test on a throwaway Rex server, always
    herdr_rex.py drift    compare herdr's layout with Rex's windows, change nothing (exit 1 on a difference)
    herdr_rex.py pin      print a fresh rex-pin.toml for the Rex server in use
    herdr_rex.py forward  list the listening ports of a pane's program (hc get) and open a Rex forward (D10)
    herdr_rex.py off      kill switch: stop, close every Rex session the adapter owns (D5)
    herdr_rex.py on       undo `off`

Safety rules this file keeps:
  * the herdr socket, Rex server, `hc` binary and core session are named by flags, never taken
    from HERDR_SOCKET_PATH, HERDR_SESSION, REX_SERVER or HC_SESSION in the environment;
  * a core pane gets a block only when its core session is known: the pane record's `core_session`
    (herdr 0.16.19 and later), or, against an older server, provable: the terminal at its address,
    read with an explicit HC_SESSION, carries `herdr.session=<that session>` and
    `herdr.pane_id=<the pane>`. `default` is never assumed;
  * only Rex sessions labelled `hm·<host>·...` and blocks labelled `hm:<pane_key>` are touched.
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
OWN_SESSION_PREFIX = "hm·"  # hm·<host>·<workspace label>
OWN_BLOCK_PREFIX = "hm:"
FOREIGN_MARK = "foreign\u00b7"  # read_rex puts it before a block label that belongs to another adapter
TERMINAL = "com.superlogical.terminal"
SHELL_FLAVOR = f"{TERMINAL}.shell"
HISTORY_LINES = 10000
RATIO_TOL = 0.015  # split ratios closer than this are the same (float32 on one side, rounding on the other)
LABEL_SEP = "\u00b7"

# The Rex methods the adapter calls, and what it sends each one. The smoke test checks that
# the connected server still accepts exactly these fields (D4); the pin records their digests.
CONTRACT: dict[str, dict] = {
    "server.version": {"sends": [], "needs": []},
    "session.list": {"sends": [], "needs": []},
    "session.view": {"sends": ["session_id"], "needs": ["session_id"]},
    "session.create": {"sends": ["label", "initial_windows"], "needs": []},
    "session.new_window": {
        "sends": ["session_id", "layout", "window_label", "focus"],
        "needs": ["session_id"],
    },
    "session.new_split": {
        "sends": ["session_id", "anchor_id", "direction", "side", "layout", "ratio", "focus"],
        "needs": ["session_id", "direction", "side", "layout"],
    },
    "session.set_label": {"sends": ["session_id", "label"], "needs": ["session_id"]},
    "session.set_window_label": {
        "sends": ["session_id", "window_id", "label"],
        "needs": ["session_id"],
    },
    "session.set_block_label": {
        "sends": ["session_id", "block_id", "label"],
        "needs": ["session_id"],
    },
    "session.destroy": {"sends": ["session_id"], "needs": ["session_id"]},
    "block.close": {"sends": ["session_id", "block_id"], "needs": []},
    "session.resize_pane": {
        "sends": ["session_id", "direction", "before_block_id", "after_block_id", "ratio"],
        "needs": ["session_id", "direction", "before_block_id", "after_block_id", "ratio"],
    },
    "session.swap_blocks": {"sends": ["session_id", "block_id", "other_block_id"], "needs": ["session_id", "block_id", "other_block_id"]},
    "session.zoom_block": {"sends": ["session_id", "block_id", "window_id", "zoom"], "needs": ["session_id"]},
    "session.move_window": {"sends": ["session_id", "window_id", "before_window_id"], "needs": ["session_id", "window_id"]},
    f"{TERMINAL}.process": {"sends": [], "needs": []},
    f"{TERMINAL}.format": {"sends": ["trim"], "needs": []},
}


def log(msg: str) -> None:
    print(f"{time.strftime('%H:%M:%S')} herdr-rex: {msg}", file=sys.stderr, flush=True)


class SmokeFail(Exception):
    def __init__(self, method: str, detail: str):
        super().__init__(f"{method}: {detail}")
        self.method = method
        self.detail = detail


class RexError(Exception):
    def __init__(self, method: str, detail: str):
        super().__init__(f"{method}: {detail}")
        self.method = method
        self.detail = detail


# --------------------------------------------------------------------------- config


@dataclass
class Config:
    herdr_socket: str | None
    herdr_session: str | None
    hc_session: str | None
    hc: str
    rex_bin: str
    rex_server: str | None
    block_env: dict[str, str]
    host: str
    config_dir: Path
    pin_file: Path
    herdr_explicit: bool = False
    interval: float = 60.0
    use_pane_core_session: bool = True  # False acts as against a server without `core_session` (test of the fallback)
    passive_hidden: bool = True  # hc attach --passive-size for blocks opened in a Rex window that is not on screen
    workspaces: tuple[str, ...] = ()  # mirror only these herdr workspaces (label or id); empty = all

    @property
    def derived_core_session(self) -> str | None:
        """The documented rule (session-state.mdx, "Which core session a pane runs in"):
        the default herdr session runs in core session `default`, `--session work` in
        `herdr-work`. Used only when the pane record has no `core_session` (older server)."""
        if self.hc_session:
            return self.hc_session
        if self.herdr_session is None:
            return None
        if self.herdr_session in ("default", "herdr"):
            return "default"
        return f"herdr-{self.herdr_session}"

    @property
    def instance(self) -> str:
        """Which herdr instance this adapter serves: the herdr session name. Every block it opens
        carries it (`·i:<instance>`), and it only reads, closes or destroys what carries its own."""
        return self.herdr_session or "default"

    @property
    def off_file(self) -> Path:
        return self.config_dir / "off"

    @property
    def pid_file(self) -> Path:
        return self.config_dir / "adapter.pid"

    @property
    def session_label_prefix(self) -> str:
        return f"{OWN_SESSION_PREFIX}{self.host}·"


def add_common(p: argparse.ArgumentParser) -> None:
    p.add_argument("--herdr-socket", help="path of herdr's JSON API socket")
    p.add_argument("--herdr-session", help="herdr session name (default session: 'default')")
    p.add_argument("--hc-session", help="core session to attach in (overrides the rule and the pane's core_session)")
    p.add_argument("--no-core-session-field", action="store_true",
                   help="ignore the pane record's core_session and prove the session by labels, as against an older server (test)")
    p.add_argument("--passive-hidden", action=argparse.BooleanOptionalAction, default=True,
                   help="start the blocks of a Rex window that is not on screen with hc attach --passive-size, so they never "
                        "resize their core terminal (default on; --no-passive-hidden turns it off). A block is reopened "
                        "with the real size when its window first comes on screen")
    p.add_argument("--workspace", action="append", default=[], metavar="NAME",
                   help="mirror only the herdr workspace with this label or id (repeatable); blocks of every other "
                        "workspace are never opened, and ones the adapter made for it are closed. Default: all workspaces")
    p.add_argument("--hc", default=None, help="the hc binary (default: hc on PATH, else ~/.local/bin/hc)")
    p.add_argument("--rex", default=os.environ.get("HERDR_REX_BIN"), help="the rex CLI binary")
    p.add_argument("--rex-server", help="rex -S value (unix://path, a host label or an address)")
    p.add_argument("--block-env", action="append", default=[], metavar="NAME=VALUE",
                   help="environment for every block and for the hc proof (repeatable; for scratch stacks)")
    p.add_argument("--host", default=None, help="host name in session labels (default: short hostname)")
    p.add_argument("--config-dir", default=None, help="kill-switch folder (default ~/.config/herdr-rex)")
    p.add_argument("--pin", default=str(HERE / "rex-pin.toml"), help="pin file")


def workspace_in_scope(scope: tuple[str, ...], ws: dict | None) -> bool:
    """`--workspace NAME` (repeatable): a workspace is mirrored when no scope is set, or when its
    label or id is one of the names. A pane whose workspace record is missing is out of scope."""
    if not scope:
        return True
    return ws is not None and (ws.get("label") in scope or ws.get("workspace_id") in scope)


def default_rex_bin() -> str:
    home = Path.home()
    cand = home / "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"
    if cand.exists():
        return str(cand)
    found = shutil.which("rex")
    return found or "rex"


def config_from(args: argparse.Namespace) -> Config:
    block_env: dict[str, str] = {}
    for item in args.block_env:
        if "=" not in item:
            sys.exit(f"--block-env needs NAME=VALUE, got {item!r}")
        k, v = item.split("=", 1)
        block_env[k] = v
    hc = args.hc or shutil.which("hc") or str(Path.home() / ".local/bin/hc")
    herdr_session = args.herdr_session
    sock = args.herdr_socket
    if sock is None:
        # Never HERDR_SOCKET_PATH / HERDR_SESSION from the environment: this process
        # could be started from a pane of the user's own herdr.
        cfg_home = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        if herdr_session in (None, "default", "herdr"):
            herdr_session = herdr_session or "default"
            sock = str(cfg_home / "herdr" / "herdr.sock")
        else:
            sock = str(cfg_home / "herdr" / "sessions" / herdr_session / "herdr.sock")
    config_dir = Path(args.config_dir or os.environ.get("HERDR_REX_CONFIG_DIR") or Path.home() / ".config" / "herdr-rex")
    host = args.host or socket.gethostname().split(".")[0]
    return Config(
        herdr_socket=sock,
        herdr_session=herdr_session,
        hc_session=args.hc_session,
        hc=hc,
        rex_bin=args.rex or default_rex_bin(),
        rex_server=args.rex_server,
        block_env=block_env,
        host=host,
        config_dir=config_dir,
        pin_file=Path(args.pin),
        herdr_explicit=bool(args.herdr_socket or args.herdr_session),
        use_pane_core_session=not args.no_core_session_field,
        passive_hidden=args.passive_hidden,
        workspaces=tuple(args.workspace),
    )


# --------------------------------------------------------------------------- herdr API


class HerdrApi:
    """Newline-delimited JSON over herdr's public socket (socket-api.mdx)."""

    def __init__(self, path: str):
        self.path = path
        self._n = 0

    def _open(self) -> socket.socket:
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(10)
        s.connect(self.path)
        return s

    def request(self, method: str, params: dict | None = None) -> dict:
        self._n += 1
        rid = f"hr{os.getpid()}-{self._n}"
        with contextlib.closing(self._open()) as s:
            f = s.makefile("rw", encoding="utf-8")
            f.write(json.dumps({"id": rid, "method": method, "params": params or {}}) + "\n")
            f.flush()
            line = f.readline()
        if not line:
            raise ConnectionError("herdr closed the connection")
        resp = json.loads(line)
        if "error" in resp:
            raise RuntimeError(f"herdr {method}: {resp['error']}")
        return resp["result"]

    def snapshot(self) -> dict:
        return self.request("session.snapshot")["snapshot"]

    def notify(self, title: str, body: str) -> dict | None:
        """notification.show; the answer says whether it was shown (`ui.toast.delivery = "off"`
        answers shown=false, reason=disabled, and logs nothing)."""
        try:
            return self.request("notification.show", {"title": title, "body": body})
        except Exception as e:  # noqa: BLE001 - herdr may be down; the caller still logs
            log(f"could not post the notification: {e}")
            return None

    def subscribe(self, stop: threading.Event, on_event) -> None:
        """Hold one subscription until it drops, calling on_event(event_dict). Raises on
        loss (events_lost included); the caller resubscribes and re-snapshots."""
        types = [
            "workspace.created", "workspace.updated", "workspace.renamed", "workspace.moved",
            "workspace.closed", "tab.created", "tab.closed", "tab.renamed", "tab.moved",
            "pane.created", "pane.updated", "pane.closed", "pane.moved", "pane.exited",
            "layout.updated",
        ]
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(10)
        s.connect(self.path)
        s.settimeout(None)  # a read that times out leaves a makefile unusable; block instead
        with contextlib.closing(s):
            f = s.makefile("rw", encoding="utf-8")
            f.write(json.dumps({"id": "sub", "method": "events.subscribe",
                                "params": {"subscriptions": [{"type": t} for t in types]}}) + "\n")
            f.flush()
            first = json.loads(f.readline() or "{}")
            if "error" in first:
                raise RuntimeError(f"events.subscribe: {first['error']}")
            log("herdr subscription established")
            while not stop.is_set():
                line = f.readline()
                if not line:
                    raise ConnectionError("herdr subscription closed")
                msg = json.loads(line)
                if "error" in msg:
                    raise RuntimeError(f"herdr subscription: {msg['error']}")
                on_event(msg)


# --------------------------------------------------------------------------- Rex CLI


class Rex:
    def __init__(self, cfg: Config):
        self.cfg = cfg

    def argv(self, *rest: str) -> list[str]:
        out = [self.cfg.rex_bin]
        if self.cfg.rex_server:
            out += ["-S", self.cfg.rex_server]
        out += ["--autostart=false", *rest]
        return out

    def _run(self, args: list[str], timeout: float = 15) -> str:
        r = subprocess.run(self.argv(*args), capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
        if r.returncode != 0:
            raise RexError(" ".join(args[:3]), (r.stderr.strip() or r.stdout.strip() or f"exit {r.returncode}"))
        return r.stdout

    def call(self, method: str, payload: dict | None = None, session: str | None = None) -> dict:
        args = ["api", "call"]
        if session:
            args += ["-s", session]
        args.append(method)
        if payload is not None:
            args.append(json.dumps(payload, ensure_ascii=False))
        try:
            out = self._run(args)
        except RexError as e:
            raise RexError(method, e.detail) from None
        out = out.strip()
        return json.loads(out) if out else {}

    def block_call(self, session_id: str, block_id: str, method: str, args: dict | None = None) -> dict:
        payload: dict = {"block_id": block_id}
        if args is not None:
            payload["args"] = args
        return self.call(f"{TERMINAL}.{method}", payload, session=session_id)

    def describe(self, method: str) -> dict:
        try:
            out = self._run(["api", "describe", method, "--json"])
        except RexError as e:
            raise RexError(method, e.detail) from None
        return json.loads(out)

    def version(self) -> dict:
        return self.call("server.version")

    def sessions(self) -> list[dict]:
        return self.call("session.list").get("sessions", [])

    def view(self, session_id: str) -> dict:
        return self.call("session.view", {"session_id": session_id}, session=session_id)


def digest(schema_doc: dict) -> str:
    # Hash only what a caller depends on: the name and both schemas.
    core = {k: schema_doc.get(k) for k in ("name", "input_schema", "args_schema", "output_schema")}
    return hashlib.sha256(json.dumps(core, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


# --------------------------------------------------------------------------- pin and smoke


def load_pin(path: Path) -> dict | None:
    try:
        return tomllib.loads(path.read_text())
    except FileNotFoundError:
        return None


def current_fingerprint(rex: Rex) -> dict:
    ver = rex.version()
    digests = {m: digest(rex.describe(m)) for m in CONTRACT}
    return {
        "version": ver.get("rex_version", "?"),
        "api_revision": int(ver.get("api_revision", -1)),
        "digests": digests,
    }


def render_pin(fp: dict) -> str:
    lines = [
        "# The Rex server this adapter was tested against (D4). `herdr_rex.py pin` prints a fresh",
        "# one; commit it only after `just rex-viewer-smoke` passes on that Rex version.",
        "[rex]",
        f'version = "{fp["version"]}"',
        f'api_revision = {fp["api_revision"]}',
        "",
        "# sha256 of the name + input/args schema + output schema of `rex api describe <method> --json`",
        "[digests]",
    ]
    for m, d in sorted(fp["digests"].items()):
        lines.append(f'"{m}" = "{d}"')
    return "\n".join(lines) + "\n"


def pin_differs(pin: dict | None, fp: dict) -> list[str]:
    if pin is None:
        return ["no pin file"]
    diffs = []
    if pin.get("rex", {}).get("version") != fp["version"]:
        diffs.append(f"version {pin.get('rex', {}).get('version')} -> {fp['version']}")
    if pin.get("rex", {}).get("api_revision") != fp["api_revision"]:
        diffs.append(f"api revision {pin.get('rex', {}).get('api_revision')} -> {fp['api_revision']}")
    pd = pin.get("digests", {})
    for m, d in fp["digests"].items():
        if pd.get(m) != d:
            diffs.append(f"{m} schema changed")
    return diffs


def contract_check(rex: Rex) -> None:
    """Each method the adapter uses must still take every field it sends and require
    nothing it does not send. A method the server lost fails by name."""
    for method, c in CONTRACT.items():
        try:
            doc = rex.describe(method)
        except RexError as e:
            raise SmokeFail(method, f"describe failed: {e.detail}") from None
        # a block method keeps its own arguments under `args_schema`
        schema = doc.get("input_schema") or doc.get("args_schema") or {}
        props = set((schema.get("properties") or {}).keys())
        required = set(schema.get("required") or [])
        missing = [f for f in c["sends"] if f not in props]
        if schema.get("additionalProperties") is False and missing:
            raise SmokeFail(method, f"no longer accepts field(s) {', '.join(missing)}")
        extra_required = sorted(required - set(c["sends"]))
        if extra_required:
            raise SmokeFail(method, f"now requires field(s) {', '.join(extra_required)}")
        for f in c["needs"]:
            if f not in props:
                raise SmokeFail(method, f"required field {f} is gone")


def run_smoke(cfg: Config, verbose: bool = True) -> dict:
    """D4: contract check on the Rex the adapter will use, then a scripted run on a throwaway
    Rex server (never the user's): block that prints a marker, label, split, capture the
    marker, close, and see `block_closed` arrive through `rex do`."""
    target = Rex(cfg)
    contract_check(target)
    tmp = Path(tempfile.mkdtemp(prefix="smoke.", dir=str(Path.home() / ".local/state/rex-trial")
                                 if (Path.home() / ".local/state/rex-trial").is_dir() else None))
    sock = tmp / "s.sock"
    if len(str(sock)) > 100:
        raise SmokeFail("server", f"scratch socket path too long: {sock}")
    server = None
    doer = None
    try:
        (tmp / "rex.lua").write_text("-- empty throwaway config\n")
        # REX_SHIM_* is the shim_rex.py test harness's own wiring, not a Rex setting (G11)
        env = {k: v for k, v in os.environ.items()
               if k.startswith("REX_SHIM_") or not k.startswith(("REX_", "HERDR_", "HC_"))}
        server = subprocess.Popen(
            [cfg.rex_bin, "server", "run", "--listen", f"unix://{sock}", "--state-dir", str(tmp / "state"),
             "--config", str(tmp / "rex.lua"), "--no-fs"],
            stdout=open(tmp / "server.log", "w"), stderr=subprocess.STDOUT, env=env, stdin=subprocess.DEVNULL)
        for _ in range(100):
            if sock.exists():
                break
            if server.poll() is not None:
                raise SmokeFail("server run", f"throwaway server exited: {(tmp / 'server.log').read_text()[-300:]}")
            time.sleep(0.1)
        else:
            raise SmokeFail("server run", "throwaway server did not listen within 10 s")
        scratch_cfg = Config(**{**cfg.__dict__, "rex_server": f"unix://{sock}"})
        rex = Rex(scratch_cfg)

        out_file = tmp / "events.out"
        lua = 'rex.on("block_closed", function(ctx, ev) print("BLOCK_CLOSED " .. tostring(ev.block_id)) io.stdout:flush() end)'
        doer = subprocess.Popen(rex.argv("do", "--all", "--for", "60s", "-e", lua),
                                stdout=open(out_file, "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        for _ in range(50):
            if "listening" in out_file.read_text():
                break
            time.sleep(0.1)

        def block(label: str, text: str) -> dict:
            return {"block": {"flavor": SHELL_FLAVOR, "label": label, "options": {
                "shell": "none", "command": ["/bin/sh", "-c", f"printf {text}; sleep 120"]}}}

        try:
            created = rex.call("session.create", {
                "label": f"{OWN_SESSION_PREFIX}smoke·x",
                "initial_windows": [{"window_label": "w", "layout": block("hm:smoke-a", "SMOKE-A")}]})
        except RexError as e:
            raise SmokeFail("session.create", e.detail) from None
        sid = created["session_id"]
        win = created["initial_windows"][0]
        a_id = win["block_ids"][0]
        try:
            rex.call("session.set_label", {"session_id": sid, "label": f"{OWN_SESSION_PREFIX}smoke·y"}, session=sid)
        except RexError as e:
            raise SmokeFail("session.set_label", e.detail) from None
        try:
            rex.call("session.set_window_label", {"session_id": sid, "window_id": win["window_id"], "label": "w2"}, session=sid)
        except RexError as e:
            raise SmokeFail("session.set_window_label", e.detail) from None
        try:
            sp = rex.call("session.new_split", {
                "session_id": sid, "anchor_id": a_id, "direction": "horizontal", "side": "after",
                "ratio": 0.5, "focus": False, "layout": block("hm:smoke-b", "SMOKE-B")}, session=sid)
        except RexError as e:
            raise SmokeFail("session.new_split", e.detail) from None
        b_id = sp["block_ids"][0]
        try:
            rex.call("session.set_block_label", {"session_id": sid, "block_id": b_id, "label": "hm:smoke-b2"}, session=sid)
        except RexError as e:
            raise SmokeFail("session.set_block_label", e.detail) from None
        # the phase-2 calls: ratio, swap and zoom must change the view the way the layout sync reads it
        def window_of(view: dict) -> dict:
            return next(w for w in view.get("windows") or [] if w["window_id"] == win["window_id"])

        try:
            rex.call("session.resize_pane", {"session_id": sid, "direction": "horizontal", "before_block_id": a_id,
                                             "after_block_id": b_id, "ratio": 0.3}, session=sid)
        except RexError as e:
            raise SmokeFail("session.resize_pane", e.detail) from None
        tree = rex_window_tree(window_of(rex.view(sid)), {a_id: "a", b_id: "b"})
        if not tree or "split" not in tree or abs(tree["ratio"] - 0.3) > RATIO_TOL:
            raise SmokeFail("session.resize_pane", f"ratio after the call is {tree}")
        try:
            rex.call("session.swap_blocks", {"session_id": sid, "block_id": a_id, "other_block_id": b_id}, session=sid)
        except RexError as e:
            raise SmokeFail("session.swap_blocks", e.detail) from None
        tree = rex_window_tree(window_of(rex.view(sid)), {a_id: "a", b_id: "b"})
        if not tree or tree_panes(tree) != ["b", "a"]:
            raise SmokeFail("session.swap_blocks", f"order after the swap is {tree and tree_panes(tree)}")
        try:
            rex.call("session.zoom_block", {"session_id": sid, "block_id": b_id, "zoom": True}, session=sid)
        except RexError as e:
            raise SmokeFail("session.zoom_block", e.detail) from None
        if window_of(rex.view(sid)).get("tiled_zoomed_block_id") != b_id:
            raise SmokeFail("session.zoom_block", "tiled_zoomed_block_id is not the zoomed block")
        try:
            rex.call("session.zoom_block", {"session_id": sid, "window_id": win["window_id"], "zoom": False}, session=sid)
        except RexError as e:
            raise SmokeFail("session.zoom_block", e.detail) from None
        if window_of(rex.view(sid)).get("tiled_zoomed_block_id"):
            raise SmokeFail("session.zoom_block", "still zoomed after zoom=false")
        deadline = time.time() + 10
        shown = ""
        while time.time() < deadline:
            try:
                shown = rex.block_call(sid, b_id, "format", {"trim": True}).get("content", "")
            except RexError as e:
                raise SmokeFail(f"{TERMINAL}.format", e.detail) from None
            if "SMOKE-B" in shown:
                break
            time.sleep(0.2)
        else:
            raise SmokeFail(f"{TERMINAL}.format", f"marker SMOKE-B not on the block's screen: {shown!r}")
        try:
            rex.block_call(sid, b_id, "process")
        except RexError as e:
            raise SmokeFail(f"{TERMINAL}.process", e.detail) from None
        try:
            rex.call("block.close", {"session_id": sid, "block_id": b_id}, session=sid)
        except RexError as e:
            raise SmokeFail("block.close", e.detail) from None
        deadline = time.time() + 10
        while time.time() < deadline:
            if f"BLOCK_CLOSED {b_id}" in out_file.read_text():
                break
            time.sleep(0.2)
        else:
            raise SmokeFail("rex do block_closed", "no block_closed event reached the rex do script")
        view = rex.view(sid)
        ids = [b["block_id"] for w in view.get("windows") or [] for l in w.get("layers") or [] for b in l.get("blocks") or []]
        if a_id not in ids or b_id in ids:
            raise SmokeFail("session.view", f"after the close, blocks are {ids}")
        try:
            rex.call("session.destroy", {"session_id": sid}, session=sid)
        except RexError as e:
            raise SmokeFail("session.destroy", e.detail) from None
        return {"smoke": "pass"}
    finally:
        if doer and doer.poll() is None:
            doer.terminate()
        if server and server.poll() is None:
            with contextlib.suppress(Exception):
                subprocess.run([cfg.rex_bin, "-S", f"unix://{sock}", "--autostart=false", "server", "stop"],
                               capture_output=True, timeout=10)
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
        shutil.rmtree(tmp, ignore_errors=True)


def do_check(cfg: Config, api: HerdrApi | None) -> int:
    """Start-up and reconnect gate. 0 = go; 4 = refuse (nothing in Rex touched)."""
    rex = Rex(cfg)
    try:
        fp = current_fingerprint(rex)
    except RexError as e:
        return refuse(cfg, api, e.method, e.detail, "")
    except FileNotFoundError as e:
        return refuse(cfg, api, "rex", str(e), "")
    diffs = pin_differs(load_pin(cfg.pin_file), fp)
    if not diffs:
        log(f"pin matches (Rex {fp['version']}, API {fp['api_revision']}); no smoke test needed")
        with contextlib.suppress(OSError):
            (cfg.config_dir / "refused").unlink()
        return 0
    log("pin differs: " + "; ".join(diffs))
    try:
        run_smoke(cfg)
    except SmokeFail as e:
        return refuse(cfg, api, e.method, e.detail, fp["version"])
    with contextlib.suppress(OSError):
        (cfg.config_dir / "refused").unlink()
    log(f"smoke test passed on Rex {fp['version']}; commit this pin after review:")
    print(render_pin(fp), end="")
    return 0


def refuse(cfg: Config, api: HerdrApi | None, method: str, detail: str, version: str) -> int:
    msg = f"Rex {version or '?'} broke the Rex screen: {method}: {detail}; herdr TUI unaffected"
    log("REFUSING TO RUN: " + msg)
    try:
        cfg.config_dir.mkdir(parents=True, exist_ok=True)
        (cfg.config_dir / "refused").write_text(time.strftime("%Y-%m-%dT%H:%M:%S ") + msg + "\n")
    except OSError as e:
        log(f"could not write the refusal marker: {e}")
    if api is not None:
        shown = api.notify("Rex screen disabled", msg)
        if shown is not None and not shown.get("shown"):
            log(f"herdr did not show the notification ({shown.get('reason')}); the marker file and this line are the record")
    return 4


# --------------------------------------------------------------------------- mapping


@dataclass
class Eligible:
    pane: dict
    address: str
    session: str
    waiting: str | None = None  # core_waiting cause: the block is a placeholder, not an attach


@dataclass
class State:
    proven: dict = field(default_factory=dict)  # pane_key -> (address, session, pane_id)
    refused: dict = field(default_factory=dict)  # pane_key -> (reason key, until)
    skipped_logged: set = field(default_factory=set)
    reopen_after: dict = field(default_factory=dict)  # pane_key -> (not before, delay)
    synced_tree: dict = field(default_factory=dict)  # window_id -> the herdr tree the window last matched
    synced_zoom: dict = field(default_factory=dict)  # window_id -> pane_key zoomed (or None) at the last match
    window_tab: dict = field(default_factory=dict)  # window_id -> tab_id it was last matched with
    focus: dict = field(default_factory=dict)  # session_id -> (window_id, focused block_id)
    rebuilds: dict = field(default_factory=dict)  # window_id -> [times of rebuilds]


def own_key(label: str) -> tuple[str, dict] | None:
    """`hm:<pane_key>[·wait:<cause>][·passive][·relay]` -> (pane_key, flags); None for a block the
    adapter does not own. The suffixes are part of the block's identity, so a pane that starts or stops
    waiting, or a window that comes on screen, is a different block (closed and reopened)."""
    if not label.startswith(OWN_BLOCK_PREFIX):
        return None
    key, *marks = label[len(OWN_BLOCK_PREFIX):].split(LABEL_SEP)
    flags: dict = {}
    for m in marks:
        if m.startswith("wait:"):
            flags["wait"] = m[5:]
        elif m == "passive":
            flags["passive"] = True
        elif m == "relay":
            flags["relay"] = True
        elif m.startswith("i:"):
            flags["inst"] = m[2:]
    return key, flags


def make_label(key: str, waiting: str | None = None, passive: bool = False, inst: str | None = None) -> str:
    out = OWN_BLOCK_PREFIX + key
    if waiting:
        out += f"{LABEL_SEP}wait:{waiting}"
    if passive:
        out += f"{LABEL_SEP}passive"
    if inst:
        out += f"{LABEL_SEP}i:{inst}"
    return out


def layout_tree(layout: dict) -> dict:
    """Rebuild herdr's split tree for one tab from `panes` rects and `splits` rects. A split
    record names its direction, ratio and the rect of its whole region, so the first child
    is the part of the region before `ratio`."""
    panes = {p["pane_id"]: p["rect"] for p in layout["panes"]}
    splits = layout.get("splits") or []

    def bbox(ids):
        xs = [panes[i]["x"] for i in ids]
        ys = [panes[i]["y"] for i in ids]
        xe = [panes[i]["x"] + panes[i]["width"] for i in ids]
        ye = [panes[i]["y"] + panes[i]["height"] for i in ids]
        return min(xs), min(ys), max(xe) - min(xs), max(ye) - min(ys)

    def build(ids):
        if len(ids) == 1:
            return {"pane": ids[0]}
        x, y, w, h = bbox(ids)
        sp = next((s for s in splits if (s["rect"]["x"], s["rect"]["y"], s["rect"]["width"], s["rect"]["height"]) == (x, y, w, h)), None)
        if sp is None:
            horiz = len({panes[i]["x"] for i in ids}) > 1
            sp = {"direction": "right" if horiz else "down", "ratio": 0.5}
        right = sp["direction"] == "right"
        cut = (x + w * sp["ratio"]) if right else (y + h * sp["ratio"])
        first, second = [], []
        for i in ids:
            r = panes[i]
            centre = (r["x"] + r["width"] / 2) if right else (r["y"] + r["height"] / 2)
            (first if centre < cut else second).append(i)
        if not first or not second:
            ordered = sorted(ids, key=lambda i: (panes[i]["x"], panes[i]["y"]))
            first, second = ordered[:1], ordered[1:]
        return {"split": "horizontal" if right else "vertical", "ratio": sp["ratio"],
                "first": build(first), "second": build(second)}

    return build(list(panes)) if panes else {}


def prune(tree: dict, keep: set) -> dict | None:
    if "pane" in tree:
        return tree if tree["pane"] in keep else None
    a = prune(tree["first"], keep)
    b = prune(tree["second"], keep)
    if a and b:
        return {**tree, "first": a, "second": b}
    return a or b


def tree_panes(tree: dict) -> list[str]:
    return [tree["pane"]] if "pane" in tree else tree_panes(tree["first"]) + tree_panes(tree["second"])


def rekey(tree: dict, names: dict) -> dict:
    """Leaves renamed through `names` (pane_id -> pane_key)."""
    if "pane" in tree:
        return {"pane": names[tree["pane"]]}
    return {**tree, "first": rekey(tree["first"], names), "second": rekey(tree["second"], names)}


def skeleton(tree: dict) -> object:
    """The shape of a tree: split directions and nesting, with no leaves and no ratios."""
    if "pane" in tree:
        return "*"
    return (tree["split"], skeleton(tree["first"]), skeleton(tree["second"]))


def node_at(tree: dict | None, path: tuple) -> dict | None:
    for step in path:
        if not tree or "pane" in tree:
            return None
        tree = tree["second" if step else "first"]
    return tree


def tree_diff(want: dict, have: dict, path: tuple = ()) -> list[tuple[str, tuple]]:
    """Differences between the tree herdr wants and the tree Rex has, as (kind, path). `path` is
    False for the first child and True for the second, as `layout.set_split_ratio` takes it.
    kinds: `shape` (a leaf where a split is, or another direction), `leaf` (another pane at the
    same place), `ratio` (the same split, another ratio)."""
    w_leaf, h_leaf = "pane" in want, "pane" in have
    if w_leaf or h_leaf:
        if w_leaf and h_leaf:
            return [] if want["pane"] == have["pane"] else [("leaf", path)]
        return [("shape", path)]
    if want["split"] != have["split"]:
        return [("shape", path)]
    out = []
    if abs(want["ratio"] - have["ratio"]) > RATIO_TOL:
        out.append(("ratio", path))
    out += tree_diff(want["first"], have["first"], path + (False,))
    out += tree_diff(want["second"], have["second"], path + (True,))
    return out


def rex_window_tree(window: dict, block_keys: dict) -> dict | None:
    """The tiled layout of one `session.view` window as a tree whose leaves are pane keys.
    A block the adapter does not own shows as `!<block_id>`, which never equals a pane key."""
    tiled = next((l for l in window.get("layers") or [] if l.get("kind") == "tiled"), None)
    if not tiled or not tiled.get("layout"):
        return None

    def conv(node: dict) -> dict:
        sp = node.get("split")
        if sp:
            return {"split": sp["direction"], "ratio": sp["ratio"], "first": conv(sp["before"]), "second": conv(sp["after"])}
        bid = node.get("block_id")
        return {"pane": block_keys.get(bid) or f"!{bid}"}

    return conv(tiled["layout"])


def match_windows(windows: dict, panes_of: dict, prev: dict) -> tuple[dict, dict]:
    """Which Rex window shows which herdr tab. `windows`: window_id -> [pane_key, ...] of its owned
    blocks; `panes_of`: pane_key -> tab_id. Tab ids can renumber when tabs move, so the tab a
    window shows is the one most of its blocks belong to; ties keep the earlier match (`prev`).
    Returns (tab_id -> window_id, window_id -> tab_id), one to one."""
    cand = []
    for wid, keys in windows.items():
        counts: dict[str, int] = {}
        for k in keys:
            tab = panes_of.get(k)
            if tab:
                counts[tab] = counts.get(tab, 0) + 1
        for tab, n in counts.items():
            cand.append((-n, 0 if prev.get(wid) == tab else 1, wid, tab))
    cand.sort()
    tab_win: dict[str, str] = {}
    win_tab: dict[str, str] = {}
    for _n, _p, wid, tab in cand:
        if wid in win_tab or tab in tab_win:
            continue
        tab_win[tab] = wid
        win_tab[wid] = tab
    return tab_win, win_tab


class Adapter:
    def __init__(self, cfg: Config):
        self.cfg = cfg
        self.api = HerdrApi(cfg.herdr_socket or "")
        self.rex = Rex(cfg)
        self.st = State()
        self.next_wake: float | None = None  # earliest pending reopen (per-pane backoff)
        self.verify_fg = True  # D6: Rex restores blocks as plain shells; checked at start and after a Rex reconnect
        self.last_sig: str | None = None  # herdr structure seen by the last completed pass
        self.known_sids: set[str] = set()  # Rex sessions this instance has seen holding its blocks
        self._all_keys: set[str] | None = None  # every pane_key herdr lists, set for the length of a pass
        self.owned_ids: set[str] = set()  # Rex session ids that hold adapter blocks, as of the last read
        self._passive_keys: set[str] = set()  # blocks being opened in a window that is not on screen
        self._focus_tabs: set[str] = set()  # tabs whose passive blocks were closed because their window came on screen
        self._passive_ok: bool | None = None

    # -- features of the hc in use -----------------------------------------------
    def passive_supported(self) -> bool:
        """`hc attach --passive-size` exists (herdr-core feature max.passive_size)."""
        if not self.cfg.passive_hidden:
            return False
        if self._passive_ok is None:
            try:
                r = subprocess.run([self.cfg.hc, "attach", "--help"], capture_output=True, text=True, timeout=10,
                                   stdin=subprocess.DEVNULL)
                self._passive_ok = "--passive-size" in (r.stdout + r.stderr)
            except (OSError, subprocess.TimeoutExpired):
                self._passive_ok = False
        return self._passive_ok

    # -- proof of the core session -------------------------------------------------
    def hc_env(self, session: str) -> dict:
        env = {k: v for k, v in os.environ.items() if k not in ("HC_SESSION", "HC_SOCKET", "HERDR_ENV", "HERDR_SOCKET_PATH")}
        env.update(self.cfg.block_env)
        env["HC_SESSION"] = session
        return env

    def eligible(self, pane: dict) -> tuple[Eligible | None, str | None]:
        key = pane.get("pane_key")
        if not key:
            return None, "no pane_key"
        if pane.get("suspended"):
            return None, "suspended"
        addr = pane.get("core_address")
        if not addr:
            return None, "not a core pane (PTY)"
        if pane.get("machine") or "/" in addr:
            return None, f"pane on core machine {pane.get('machine') or addr}: blocks on the program's machine are phase 4"
        field_session = pane.get("core_session") if self.cfg.use_pane_core_session else None
        session = self.cfg.hc_session or field_session or self.cfg.derived_core_session
        if not session:
            return None, "core session not provable: no core_session on the pane, no --hc-session, no herdr session name"
        if pane.get("core_waiting"):
            # core does not answer: nothing to prove or attach; the block says why the pane waits
            return Eligible(pane, addr, session, waiting=str(pane.get("core_waiting_cause") or "unknown")), None
        if field_session and session == field_session:
            # herdr's own record of where the pane's program runs: no `hc get` needed
            return Eligible(pane, addr, session), None
        cached = self.st.proven.get(key)
        if cached and cached[0] == addr and cached[1] == session and cached[2] == pane["pane_id"]:
            return Eligible(pane, addr, session), None
        refused = self.st.refused.get(key)
        if refused and refused[0] == (addr, session, pane["pane_id"]) and refused[1] > time.time():
            return None, "core session not proven (retrying in a few s)"
        try:
            r = subprocess.run([self.cfg.hc, "get", addr], capture_output=True, text=True, timeout=10,
                               env=self.hc_env(session), stdin=subprocess.DEVNULL)
            if r.returncode != 0:
                raise ValueError((r.stderr or r.stdout).strip()[:200])
            doc = json.loads(r.stdout)
        except Exception as e:  # noqa: BLE001 - any failure means "not proven"
            self.st.refused[key] = ((addr, session, pane["pane_id"]), time.time() + 10)
            return None, f"core session not proven: hc get {addr} in {session}: {e}"
        labels = doc.get("labels") or {}
        if doc.get("state") != "live":
            reason = f"terminal {addr} in {session} is {doc.get('state')}"
        elif labels.get("herdr.session") != session:
            reason = f"terminal {addr} in {session} is labelled herdr.session={labels.get('herdr.session')}"
        elif labels.get("herdr.pane_id") != pane["pane_id"]:
            reason = f"terminal {addr} in {session} is labelled for pane {labels.get('herdr.pane_id')}, not {pane['pane_id']}"
        else:
            self.st.proven[key] = (addr, session, pane["pane_id"])
            self.st.refused.pop(key, None)
            return Eligible(pane, addr, session), None
        self.st.refused[key] = ((addr, session, pane["pane_id"]), time.time() + 10)
        return None, "core session not proven: " + reason

    # -- Rex side ---------------------------------------------------------------
    def owned_sessions(self) -> list[dict]:
        out = []
        for s in self.rex.sessions():
            if s["label"].startswith(self.cfg.session_label_prefix):
                out.append(s)
        return out

    def is_mine(self, label: str, keys: set[str]) -> bool:
        """A block is this instance's when it carries this instance's tag; an untagged one (made by an
        adapter before the tag existed) only when its pane is one of this herdr's panes."""
        parsed = own_key(label)
        if not parsed:
            return False
        key, flags = parsed
        inst = flags.get("inst")
        return inst == self.cfg.instance if inst else key in keys

    def read_rex(self) -> dict:
        """sessions -> {label, active, order, windows: {id: label}, blocks: {block_id: (label, window_id)},
        view: {window_id: window dict}, block_keys: {block_id: pane_key}}"""
        res = {}
        keys = self._all_keys
        if keys is None:
            keys = {p["pane_key"] for p in self.api.snapshot().get("panes", []) if p.get("pane_key")}
        for s in self.owned_sessions():
            v = self.rex.view(s["session_id"])
            windows, blocks, wviews, block_keys = {}, {}, {}, {}
            order = []
            mine = False
            for w in v.get("windows") or []:
                windows[w["window_id"]] = w.get("label", "")
                wviews[w["window_id"]] = w
                order.append(w["window_id"])
                for layer in w.get("layers") or []:
                    for b in layer.get("blocks") or []:
                        label = b.get("label", "")
                        if own_key(label) and not self.is_mine(label, keys):
                            # another adapter's block (or a lookalike): it stays in the list, so its session is
                            # not "empty", but the adapter never parses, closes or moves it
                            label = FOREIGN_MARK + label
                        elif own_key(label):
                            mine = True
                            block_keys[b["block_id"]] = own_key(label)[0]
                        blocks[b["block_id"]] = (label, w["window_id"])
            # a session is this instance's when it holds one of its blocks, or held one earlier
            if not mine and s["session_id"] not in self.known_sids:
                continue
            self.known_sids.add(s["session_id"])
            # where focus is the first time the adapter sees the session: a later move is a person's
            active_win = next((w for w in v.get("windows") or [] if w["window_id"] == v.get("active_window_id")), None)
            self.st.focus.setdefault(s["session_id"], (v.get("active_window_id"), active_win.get("focused_block_id") if active_win else None))
            res[s["session_id"]] = {"label": v.get("label", s["label"]), "active": v.get("active_window_id"),
                                    "order": order, "windows": windows, "blocks": blocks, "view": wviews,
                                    "block_keys": block_keys}
        self.owned_ids = set(res)
        return res

    def block_node(self, el: Eligible, size: tuple[int, int] | None) -> dict:
        env = {**self.cfg.block_env, "HC_SESSION": el.session}
        passive = el.pane["pane_key"] in self._passive_keys and not el.waiting
        if el.waiting:
            text = (f"herdr pane {el.pane.get('pane_id')} is waiting for its core ({el.waiting}).",
                    "Its program keeps running in herdr-core; this block attaches when core answers.")
            command = ["/bin/sh", "-c", 'printf "%s\\n%s\\n" "$1" "$2"; exec sleep 31536000', "herdr-rex-waiting", *text]
        else:
            command = [self.cfg.hc, "attach", "--history", str(HISTORY_LINES)]
            if passive:
                command.append("--passive-size")
            command.append(el.address)
        opts = {
            "shell": "none",
            "command": command,
            "env": env,
            # hc exiting (core lost, bad address) closes the block at once, however quickly: Rex
            # reports block_closed and the pass reopens it with backoff; no dead block to poll for
            "exit": {"on_completion": True, "quick_exit_threshold_ms": 0},
        }
        if size:
            opts["size"] = {"columns": max(size[0], 1), "rows": max(size[1], 1)}
        label = make_label(el.pane["pane_key"], el.waiting, passive, self.cfg.instance)
        return {"block": {"flavor": SHELL_FLAVOR, "label": label, "options": opts}}

    def to_rex_layout(self, tree: dict, els: dict, rects: dict) -> dict:
        if "pane" in tree:
            r = rects.get(tree["pane"])
            return self.block_node(els[tree["pane"]], (r["width"], r["height"]) if r else None)
        return {"split": {"direction": tree["split"], "ratio": tree["ratio"],
                          "before": self.to_rex_layout(tree["first"], els, rects),
                          "after": self.to_rex_layout(tree["second"], els, rects)}}

    def fg_ok(self, session_id: str, block_id: str, el: Eligible) -> bool:
        try:
            p = self.rex.block_call(session_id, block_id, "process")
        except RexError:
            return False
        fg = (p.get("foreground") or {}).get("pid")
        if not fg or p.get("last_exit") is not None:
            return False
        r = subprocess.run(["ps", "-o", "command=", "-p", str(fg)], capture_output=True, text=True)
        cmd = r.stdout.strip()
        # The foreground is `hc attach ... <address>` (invoked_path or herdr-core binary).
        return bool(re.search(r"\battach\b", cmd)) and cmd.split()[-1] == el.address

    # -- one pass ---------------------------------------------------------------
    @staticmethod
    def signature(snap: dict) -> str:
        """What the Rex side depends on: ids, labels, addresses, states and geometry. A pane
        title or agent status change is not in it, so it never costs a Rex call."""
        keep = ("pane_key", "pane_id", "workspace_id", "tab_id", "core_address", "core_session", "machine",
                "suspended", "core_waiting", "core_waiting_cause")
        return json.dumps({
            "panes": sorted([[p.get(k) for k in keep] for p in snap.get("panes", [])], key=str),
            "ws": sorted([[w.get("workspace_id"), w.get("label")] for w in snap.get("workspaces", [])], key=str),
            "tabs": sorted([[t.get("tab_id"), t.get("workspace_id"), t.get("label"), t.get("number")]
                            for t in snap.get("tabs", [])], key=str),
            "layouts": sorted([[l.get("tab_id"), l.get("panes"), l.get("splits"), l.get("zoomed"),
                                l.get("focused_pane_id") if l.get("zoomed") else None]
                               for l in snap.get("layouts", [])], key=str),
        }, sort_keys=True, default=str)

    def reconcile(self, force: bool = True) -> dict:
        """One pass. force=False (a herdr-only event) returns at once when the structure the
        Rex side depends on is the one the last completed pass saw."""
        self.next_wake = None
        snap = self.api.snapshot()
        sig = self.signature(snap)
        actions = {"closed": [], "opened": [], "relabeled": [], "destroyed": [], "synced": [], "rebuilt": []}
        if not force and sig == self.last_sig:
            return actions
        panes = snap.get("panes", [])
        els: dict[str, Eligible] = {}
        scoped_in = {w["workspace_id"] for w in snap.get("workspaces", []) if workspace_in_scope(self.cfg.workspaces, w)}
        for p in panes:
            if self.cfg.workspaces and p.get("workspace_id") not in scoped_in:
                continue  # --workspace: no block, and the closes below remove one the adapter made earlier
            el, why = self.eligible(p)
            if el:
                els[p["pane_key"]] = el
                self.st.skipped_logged.discard(p.get("pane_key"))
            elif why and (p.get("pane_key"), why) not in self.st.skipped_logged:
                self.st.skipped_logged.add((p.get("pane_key"), why))
                log(f"no block for pane {p.get('pane_id')} ({p.get('pane_key')}): {why}")
        pane_by_key = {p["pane_key"]: p for p in panes if p.get("pane_key")}
        ws_by_id = {w["workspace_id"]: w for w in snap.get("workspaces", [])}
        tab_by_id = {t["tab_id"]: t for t in snap.get("tabs", [])}
        layouts = {l["tab_id"]: l for l in snap.get("layouts", [])}

        self._all_keys = {p["pane_key"] for p in panes if p.get("pane_key")}
        try:
            return self._reconcile(snap, sig, actions, panes, els, pane_by_key, ws_by_id, tab_by_id, layouts)
        finally:
            self._all_keys = None

    def _reconcile(self, snap, sig, actions, panes, els, pane_by_key, ws_by_id, tab_by_id, layouts):
        rex_state = self.read_rex()
        owned_blocks: dict[str, tuple[str, str]] = {}  # pane_key -> (session_id, block_id)
        for sid, s in rex_state.items():
            for bid, (label, wid) in s["blocks"].items():
                parsed = own_key(label)
                if parsed:
                    owned_blocks.setdefault(parsed[0], (sid, bid))

        # closes: pane gone/not eligible, wrong workspace or tab, another kind of block, wrong foreground
        tab_of = {k: el.pane["tab_id"] for k, el in els.items()}
        windows_keys = {wid: [own_key(l)[0] for (l, w2) in s["blocks"].values() if w2 == wid and own_key(l)]
                        for s in rex_state.values() for wid in s["windows"]}
        _tab_win, win_tab = match_windows(windows_keys, tab_of, self.st.window_tab)
        for sid, s in rex_state.items():
            for bid, (label, wid) in list(s["blocks"].items()):
                parsed = own_key(label)
                if not parsed:
                    continue
                key, flags = parsed
                el = els.get(key)
                keep = el is not None
                why = "pane is gone or has no block here"
                if keep and owned_blocks.get(key) != (sid, bid):
                    keep, why = False, "duplicate block"
                if keep and self.session_for_workspace(rex_state, el.pane["workspace_id"], els, ws_by_id) not in (sid, None):
                    keep, why = False, "the pane moved to another workspace"
                if keep and win_tab.get(wid) not in (None, el.pane["tab_id"]):
                    keep, why = False, f"the pane is in tab {el.pane['tab_id']}, its window shows {win_tab.get(wid)}"
                if keep and flags.get("wait") != el.waiting:
                    keep, why = False, "started or stopped waiting for core: another kind of block"
                if keep and flags.get("passive") and s["active"] == wid:
                    keep, why = False, "its window came on screen: the block takes the size now"
                    self._focus_tabs.add(el.pane["tab_id"])
                if keep and not el.waiting and self.verify_fg and not self.fg_ok(sid, bid, el):
                    keep, why = False, f"does not run hc attach {el.address}"
                    self.backoff(key)
                if not keep:
                    log(f"closing block {bid[-6:]} of {key}: {why}")
                    with contextlib.suppress(RexError):
                        self.rex.call("block.close", {"session_id": sid, "block_id": bid}, session=sid)
                    del s["blocks"][bid]
                    if owned_blocks.get(key) == (sid, bid):
                        del owned_blocks[key]
                    actions["closed"].append(key)

        # opens, per workspace -> tab
        by_ws_tab: dict[tuple[str, str], list[str]] = {}
        for key, el in els.items():
            if key in owned_blocks:
                continue
            nb, delay = self.st.reopen_after.get(key, (0, 2))
            if time.time() < nb:
                self.next_wake = nb if self.next_wake is None else min(self.next_wake, nb)
                continue
            by_ws_tab.setdefault((el.pane["workspace_id"], el.pane["tab_id"]), []).append(key)
        self.open_missing(by_ws_tab, els, pane_by_key, ws_by_id, tab_by_id, layouts, rex_state, owned_blocks, actions)

        # layout, zoom: the Rex windows follow herdr (ratio drags and zoom changes made in Rex map back)
        changed = bool(actions["opened"] or actions["closed"])
        rex_state = self.read_rex() if changed else rex_state
        self.sync_layouts(els, pane_by_key, tab_by_id, layouts, rex_state, actions)
        if actions["synced"] or actions["rebuilt"]:
            rex_state = self.read_rex()

        # labels
        for sid, s in list(rex_state.items()):
            ws_ids = {els[own_key(l)[0]].pane["workspace_id"] for (l, _w) in s["blocks"].values()
                      if own_key(l) and own_key(l)[0] in els}
            if not s["blocks"]:
                if sid in {r for r, _w in actions["rebuilt"]}:
                    continue  # emptied by a rebuild: the next pass opens the window again in this session
                with contextlib.suppress(RexError):
                    self.rex.call("session.destroy", {"session_id": sid}, session=sid)
                actions["destroyed"].append(sid)
                continue
            if len(ws_ids) == 1:
                ws = ws_by_id.get(next(iter(ws_ids)))
                if ws:
                    want = self.session_label(ws)
                    if s["label"] != want:
                        self.rex.call("session.set_label", {"session_id": sid, "label": want}, session=sid)
                        actions["relabeled"].append(want)
            for wid, wlabel in s["windows"].items():
                tabs = {els[own_key(l)[0]].pane["tab_id"] for (l, w2) in s["blocks"].values()
                        if w2 == wid and own_key(l) and own_key(l)[0] in els}
                if len(tabs) == 1:
                    tab = tab_by_id.get(next(iter(tabs)))
                    if tab and tab.get("label") is not None and wlabel != tab["label"]:
                        self.rex.call("session.set_window_label", {"session_id": sid, "window_id": wid, "label": tab["label"]}, session=sid)
                        actions["relabeled"].append(f"window {tab['label']}")
            self.sync_window_order(sid, s, els, tab_by_id, actions)
        self.verify_fg = False
        self._focus_tabs = set()
        # a pass that changed the Rex side is not "completed": the next one confirms it
        self.last_sig = None if (actions["synced"] or actions["rebuilt"] or actions["opened"] or actions["closed"]) else sig
        return actions

    # -- layout, zoom and window order -----------------------------------------------
    def want_tree(self, lay: dict, els: dict, tab_id: str) -> dict | None:
        ids = {el.pane["pane_id"]: k for k, el in els.items() if el.pane["tab_id"] == tab_id}
        if not ids or not lay.get("panes"):
            return None
        tree = prune(layout_tree(lay), set(ids))
        return rekey(tree, ids) if tree else None

    def window_matches(self, els: dict, rex_state: dict) -> dict:
        """tab_id -> (session_id, window_id) for every Rex window that shows a herdr tab."""
        tab_of = {k: el.pane["tab_id"] for k, el in els.items()}
        keys_of = {}
        owner = {}
        for sid, s in rex_state.items():
            for wid in s["windows"]:
                keys_of[wid] = [own_key(l)[0] for (l, w2) in s["blocks"].values() if w2 == wid and own_key(l)]
                owner[wid] = sid
        tab_win, win_tab = match_windows(keys_of, tab_of, self.st.window_tab)
        self.st.window_tab.update(win_tab)
        return {tab: (owner[wid], wid) for tab, wid in tab_win.items()}

    def drift(self, els: dict, tab_by_id: dict, layouts: dict, rex_state: dict) -> list[dict]:
        """Differences between herdr's layout and Rex's windows, with no repair: structure and ratios per
        tab, zoom, and the order of windows. [] means herdr and Rex show the same."""
        out: list[dict] = []
        matches = self.window_matches(els, rex_state)
        for tab_id in sorted({el.pane["tab_id"] for el in els.values()}):
            lay = layouts.get(tab_id)
            want = self.want_tree(lay, els, tab_id) if lay else None
            if want is None:
                continue
            m = matches.get(tab_id)
            if not m:
                out.append({"tab": tab_id, "kind": "no_window"})
                continue
            sid, wid = m
            s = rex_state[sid]
            have = rex_window_tree(s["view"][wid], s["block_keys"])
            if have is None:
                out.append({"tab": tab_id, "kind": "no_layout"})
                continue
            for kind, path in tree_diff(want, have):
                out.append({"tab": tab_id, "window": wid, "kind": kind, "path": [int(p) for p in path]})
            want_zoom = self.want_zoom(lay, els, tab_id)
            have_zoom = s["block_keys"].get(s["view"][wid].get("tiled_zoomed_block_id"))
            if want_zoom != have_zoom:
                out.append({"tab": tab_id, "window": wid, "kind": "zoom", "want": want_zoom, "have": have_zoom})
        for sid, s in rex_state.items():
            want_order = self.window_order(sid, s, els, tab_by_id)
            have_order = [w for w in s["order"] if w in want_order]
            if want_order != have_order:
                out.append({"session": sid, "kind": "window_order"})
        return out

    @staticmethod
    def want_zoom(lay: dict, els: dict, tab_id: str) -> str | None:
        if not lay.get("zoomed"):
            return None
        for k, el in els.items():
            if el.pane["tab_id"] == tab_id and el.pane["pane_id"] == lay.get("focused_pane_id"):
                return k
        return None

    def sync_layouts(self, els, pane_by_key, tab_by_id, layouts, rex_state, actions) -> None:
        matches = self.window_matches(els, rex_state)
        for tab_id, (sid, wid) in matches.items():
            lay = layouts.get(tab_id)
            want = self.want_tree(lay, els, tab_id) if lay else None
            if want is None:
                continue
            s = rex_state[sid]
            have = rex_window_tree(s["view"][wid], s["block_keys"])
            if have is None:
                continue
            block_of = {k: b for b, k in s["block_keys"].items()}
            diffs = tree_diff(want, have)
            if diffs:
                kinds = {k for k, _ in diffs}
                if kinds == {"ratio"}:
                    self.fix_ratios(sid, wid, tab_id, lay, els, want, have, diffs, block_of, actions)
                elif skeleton(want) == skeleton(have) and sorted(tree_panes(want)) == sorted(tree_panes(have)):
                    self.fix_order(sid, wid, want, have, block_of, actions)
                else:
                    self.rebuild_window(sid, wid, s, actions)
                continue  # the next pass confirms before zoom is looked at
            self.st.synced_tree[wid] = want
            self.sync_zoom(sid, wid, tab_id, lay, els, s, block_of, actions)

    def fix_ratios(self, sid, wid, tab_id, lay, els, want, have, diffs, block_of, actions) -> None:
        last_tree = self.st.synced_tree.get(wid)
        same_shape = last_tree is not None and skeleton(last_tree) == skeleton(want)
        full = len(tree_panes(want)) == len(lay.get("panes") or [])  # herdr paths equal Rex paths only without foreign panes
        new_synced = json.loads(json.dumps(want))
        for _kind, path in diffs:
            w_node, h_node = node_at(want, path), node_at(have, path)
            last = node_at(last_tree, path) if same_shape else None
            rex_made_it = last is not None and abs(w_node["ratio"] - last["ratio"]) <= RATIO_TOL
            if rex_made_it and full:
                # herdr did not move since they matched, so a person dragged the split in Rex: map it back
                self.api.request("layout.set_split_ratio", {"tab_id": tab_id, "path": list(path), "ratio": h_node["ratio"]})
                node_at(new_synced, path)["ratio"] = h_node["ratio"]
                actions["synced"].append(f"ratio {tab_id} {''.join('1' if p else '0' for p in path) or 'root'} <- Rex {h_node['ratio']:.3f}")
            else:
                before = tree_panes(w_node["first"])[0]
                after = tree_panes(w_node["second"])[0]
                self.rex.call("session.resize_pane", {"session_id": sid, "direction": w_node["split"],
                                                      "before_block_id": block_of[before], "after_block_id": block_of[after],
                                                      "ratio": w_node["ratio"]}, session=sid)
                actions["synced"].append(f"ratio {tab_id} {''.join('1' if p else '0' for p in path) or 'root'} -> Rex {w_node['ratio']:.3f}")
        self.st.synced_tree[wid] = new_synced

    def fix_order(self, sid, wid, want, have, block_of, actions) -> None:
        cur = tree_panes(have)
        goal = tree_panes(want)
        for i, k in enumerate(goal):
            if cur[i] == k:
                continue
            j = cur.index(k)
            self.rex.call("session.swap_blocks", {"session_id": sid, "block_id": block_of[cur[i]], "other_block_id": block_of[k]}, session=sid)
            cur[i], cur[j] = cur[j], cur[i]
            actions["synced"].append(f"swap {goal[i]}")

    def rebuild_window(self, sid, wid, s, actions) -> None:
        """The shape differs (a split moved, a pane joined elsewhere): close the window's blocks so the next
        pass opens the window again from herdr's tree. Only `hc attach` ends; programs live in core. Rebuilds of
        one window are limited to 4 in 5 minutes, so a difference Rex cannot take does not loop."""
        now = time.time()
        recent = [t for t in self.st.rebuilds.get(wid, []) if now - t < 300]
        if len(recent) >= 4:
            log(f"window {wid[-6:]} still differs from herdr after 4 rebuilds; leaving it")
            return
        self.st.rebuilds[wid] = recent + [now]
        for bid, (label, w2) in list(s["blocks"].items()):
            if w2 == wid and own_key(label):
                with contextlib.suppress(RexError):
                    self.rex.call("block.close", {"session_id": sid, "block_id": bid}, session=sid)
        self.st.synced_tree.pop(wid, None)
        self.st.synced_zoom.pop(wid, None)
        actions["rebuilt"].append((sid, wid))

    def sync_zoom(self, sid, wid, tab_id, lay, els, s, block_of, actions) -> None:
        want = self.want_zoom(lay, els, tab_id)
        have = s["block_keys"].get(s["view"][wid].get("tiled_zoomed_block_id"))
        if want == have:
            self.st.synced_zoom[wid] = want
            return
        if wid in self.st.synced_zoom and self.st.synced_zoom[wid] == want:
            # herdr did not change since they matched: the zoom was changed in Rex, map it back
            pane_ids = [el.pane["pane_id"] for el in els.values() if el.pane["tab_id"] == tab_id]
            target = els[have].pane["pane_id"] if have else (lay.get("focused_pane_id") or pane_ids[0])
            self.api.request("pane.zoom", {"pane_id": target, "mode": "on" if have else "off"})
            self.st.synced_zoom[wid] = have
            actions["synced"].append(f"zoom {tab_id} <- Rex {have or 'off'}")
            return
        # herdr changed (or this is the first look): herdr wins
        if want:
            self.rex.call("session.zoom_block", {"session_id": sid, "block_id": block_of[want], "zoom": True}, session=sid)
        else:
            self.rex.call("session.zoom_block", {"session_id": sid, "window_id": wid, "zoom": False}, session=sid)
        self.st.synced_zoom[wid] = want
        actions["synced"].append(f"zoom {tab_id} -> Rex {want or 'off'}")

    def window_order(self, sid, s, els, tab_by_id) -> list[str]:
        """The windows of one Rex session in the order of the herdr tabs they show."""
        tab_of = {}
        for wid in s["windows"]:
            keys = [own_key(l)[0] for (l, w2) in s["blocks"].values() if w2 == wid and own_key(l) and own_key(l)[0] in els]
            tabs = {els[k].pane["tab_id"] for k in keys}
            if len(tabs) >= 1:
                tab_of[wid] = max(tabs, key=lambda t: sum(1 for k in keys if els[k].pane["tab_id"] == t))
        def number(wid):
            t = tab_by_id.get(tab_of[wid]) or {}
            return (t.get("number") if isinstance(t.get("number"), int) else 10**6, tab_of[wid])
        return sorted(tab_of, key=number)

    def sync_window_order(self, sid, s, els, tab_by_id, actions) -> None:
        want = self.window_order(sid, s, els, tab_by_id)
        cur = [w for w in s["order"] if w in want]
        for i, wid in enumerate(want):
            if cur[i] == wid:
                continue
            self.rex.call("session.move_window", {"session_id": sid, "window_id": wid, "before_window_id": cur[i]}, session=sid)
            cur.remove(wid)
            cur.insert(i, wid)
            actions["synced"].append("window order")

    # -- focus: Rex block focus marks the pane seen ------------------------------------
    def check_focus(self, session_id: str) -> str | None:
        """A person moved focus to another adapter block in a session (a click, a key, a window switch):
        mark that pane seen in herdr (V5). The first look at a session only records where focus is.
        Returns the pane_id marked, if any."""
        if session_id not in self.owned_ids:
            return None
        try:
            view = self.rex.view(session_id)
        except RexError:
            return None
        active = view.get("active_window_id")
        win = next((w for w in view.get("windows") or [] if w["window_id"] == active), None)
        cur = (active, win.get("focused_block_id") if win else None)
        prev = self.st.focus.get(session_id)
        self.st.focus[session_id] = cur
        if prev is None or cur == prev or not cur[1]:
            return None
        labels = {b["block_id"]: b.get("label", "") for w in view.get("windows") or [] for l in w.get("layers") or []
                  for b in l.get("blocks") or []}
        if prev[1] not in labels:
            return None  # the old block closed and focus moved on by itself, not by a person
        parsed = own_key(labels.get(cur[1], ""))
        if not parsed:
            return None
        return self.mark_seen_key(parsed[0])

    def mark_seen_key(self, key: str) -> str | None:
        """`pane.mark_seen` for the workspace of the pane with this key, when the pane finished unseen.
        pane.mark_seen takes a workspace, not a pane: the other unread panes of that workspace are marked too."""
        panes = self.api.request("pane.list").get("panes", [])
        pane = next((p for p in panes if p.get("pane_key") == key), None)
        if not pane or pane.get("agent_status") != "done":
            return None
        res = self.api.request("pane.mark_seen", {"workspace_id": pane["workspace_id"]})
        log(f"focus in Rex marked pane {pane['pane_id']} seen (workspace {pane['workspace_id']}: {res.get('changed')} unread cleared)")
        return pane["pane_id"]

    def backoff(self, key: str) -> None:
        _, delay = self.st.reopen_after.get(key, (0, 2))
        self.st.reopen_after[key] = (time.time() + delay, min(delay * 2, 30))

    def session_label(self, ws: dict) -> str:
        return f"{self.cfg.session_label_prefix}{ws.get('label') or ws['workspace_id']}"

    def session_for_workspace(self, rex_state, workspace_id, els, ws_by_id) -> str | None:
        """The Rex session that already holds blocks of this workspace, if any."""
        counts: dict[str, int] = {}
        for sid, s in rex_state.items():
            for (label, _w) in s["blocks"].values():
                parsed = own_key(label)
                key = parsed[0] if parsed else None
                if key in els and els[key].pane["workspace_id"] == workspace_id:
                    counts[sid] = counts.get(sid, 0) + 1
        if counts:
            return max(counts, key=counts.get)
        return None

    def open_missing(self, by_ws_tab, els, pane_by_key, ws_by_id, tab_by_id, layouts, rex_state, owned_blocks, actions):
        by_ws: dict[str, list[str]] = {}
        for (ws_id, tab_id) in by_ws_tab:
            by_ws.setdefault(ws_id, []).append(tab_id)
        can_passive = self.passive_supported()
        for ws_id, tab_ids in by_ws.items():
            ws = ws_by_id.get(ws_id) or {"workspace_id": ws_id, "label": ws_id}
            sid = self.session_for_workspace(rex_state, ws_id, els, ws_by_id)
            if sid is None:
                want = self.session_label(ws)
                sid = next((i for i, s in rex_state.items() if s["label"] == want and not s["blocks"]), None)
            for tab_id in tab_ids:
                keys = by_ws_tab[(ws_id, tab_id)]
                lay = layouts.get(tab_id)
                if not lay:
                    log(f"no layout for tab {tab_id}; skipping {len(keys)} pane(s)")
                    continue
                rects = {p["pane_id"]: p["rect"] for p in lay["panes"]}
                all_tab_els = {pane_by_key[k]["pane_id"]: els[k] for k in els
                               if pane_by_key[k]["tab_id"] == tab_id}
                tree_all = layout_tree(lay)
                tree = prune(tree_all, set(all_tab_els)) if tree_all else None
                if not tree:
                    continue
                window_id = (self.window_matches(els, rex_state).get(tab_id) or (None, None))[1]
                tab_label = (tab_by_id.get(tab_id) or {}).get("label")
                try:
                    if window_id is None:
                        # a new window opens beside the one on screen: its blocks start passive
                        s_now = rex_state.get(sid) if sid else None
                        # hidden: the session has a window on screen that still holds a block. A window that
                        # just lost its passive blocks because it came on screen opens again as the one on screen.
                        shown = bool(s_now and any(w2 == s_now.get("active") for (_l, w2) in s_now["blocks"].values()))
                        focus_new = tab_id in self._focus_tabs
                        hidden = shown and not focus_new
                        self._passive_keys = {k for k in keys if can_passive and hidden}
                        layout = self.to_rex_layout(tree, {p: all_tab_els[p] for p in tree_panes(tree)}, rects)
                        window_label = str(tab_label) if tab_label is not None else tab_id
                        if sid is None:
                            res = self.rex.call("session.create", {
                                "label": self.session_label(ws),
                                "initial_windows": [{"window_label": window_label, "layout": layout}]})
                            sid = res["session_id"]
                        else:
                            res = self.rex.call("session.new_window", {
                                "session_id": sid, "layout": layout, "window_label": window_label, "focus": focus_new}, session=sid)
                        actions["opened"].extend(keys)
                        rex_state.update(self.read_rex())
                        owned_blocks.update({k: (sid, None) for k in keys})
                    else:
                        # window exists: split each missing pane beside a sibling that has a block
                        for k in keys:
                            sid_w = next((i for i, s in rex_state.items() if window_id in s["windows"]), sid)
                            on_screen = rex_state[sid_w].get("active") == window_id
                            self._passive_keys = {k} if can_passive and not on_screen else set()
                            self.split_in(sid_w, tree, pane_by_key[k]["pane_id"], all_tab_els, rects, rex_state)
                            actions["opened"].append(k)
                            rex_state.update(self.read_rex())
                except RexError as e:
                    log(f"opening blocks for tab {tab_id} failed: {e}")
                    for k in keys:
                        self.backoff(k)
                finally:
                    self._passive_keys = set()
        return

    def split_in(self, sid, tree, pane_id, all_tab_els, rects, rex_state):
        """New pane in a tab that already has a window: split beside the nearest sibling
        that has a block, with the ratio and side herdr's split has."""
        have = {own_key(l)[0]: b for s in rex_state.values()
                for b, (l, _w) in s["blocks"].items() if own_key(l)}

        def path(node, target):
            if "pane" in node:
                return [] if node["pane"] == target else None
            for side, child in (("before", node["first"]), ("after", node["second"])):
                sub = path(child, target)
                if sub is not None:
                    return [(node, side, node["second"] if side == "before" else node["first"])] + sub
            return None

        chain = path(tree, pane_id) or []
        for node, side, sibling in reversed(chain):
            anchor = next((have[all_tab_els[p].pane["pane_key"]] for p in tree_panes(sibling)
                           if all_tab_els[p].pane["pane_key"] in have), None)
            if anchor:
                r = rects.get(pane_id)
                self.rex.call("session.new_split", {
                    "session_id": sid, "anchor_id": anchor, "direction": node["split"], "side": side,
                    "ratio": node["ratio"], "focus": False,
                    "layout": self.block_node(all_tab_els[pane_id], (r["width"], r["height"]) if r else None)}, session=sid)
                return
        raise RexError("session.new_split", f"no sibling block to split beside for pane {pane_id}")


# --------------------------------------------------------------------------- loops


def rex_event_session(msg: dict) -> str | None:
    """The session a Rex `session_event` is about (a view change: focus, zoom, ratio, structure)."""
    if msg.get("type") != "session_event":
        return None
    if (msg.get("payload", {}).get("event") or {}).get("type") != "session_view_changed":
        return None
    return msg["payload"].get("session_id")


def rex_event_relevant(msg: dict) -> bool:
    t = msg.get("type", "")
    if t in ("client_joined", "client_left"):
        return False
    if t == "session_event":
        inner = (msg.get("payload", {}).get("event") or {}).get("type", "")
        return inner in ("session_view_changed", "block_created", "block_closed", "window_created", "window_closed")
    return t.startswith("session_") or t in ("server_disconnected",)


def wait_for_rex(rex: Rex, stop: threading.Event, limit: float = 600.0) -> bool:
    """Block until the Rex server answers again; False when stopped or after `limit` seconds."""
    t0 = time.monotonic()
    logged = False
    while not stop.is_set() and time.monotonic() - t0 < limit:
        try:
            rex.version()
            if logged:
                log(f"Rex is back after {time.monotonic() - t0:.0f} s")
            return True
        except (RexError, FileNotFoundError, subprocess.TimeoutExpired):
            if not logged:
                log("Rex server is down; waiting for it")
                logged = True
            stop.wait(1.0)
    return False


def run_loop(cfg: Config, once: bool) -> int:
    if cfg.off_file.exists():
        log(f"kill switch is on ({cfg.off_file}): not starting. `herdr-rex on` clears it.")
        return 3
    api = HerdrApi(cfg.herdr_socket or "")
    rc = do_check(cfg, api)
    if rc:
        return rc
    ad = Adapter(cfg)
    if once:
        # passes repeat until one changes nothing: a rebuilt window opens in the next pass, a swap
        # leaves a ratio to set, and every pass is a fresh read of both sides
        total: dict[str, list] = {}
        for _ in range(6):
            acts = ad.reconcile()
            for k, v in acts.items():
                total.setdefault(k, []).extend(v)
            if not any(acts.get(k) for k in ("opened", "closed", "synced", "rebuilt")):
                break
        print(json.dumps(total))
        return 0
    cfg.config_dir.mkdir(parents=True, exist_ok=True)
    cfg.pid_file.write_text(str(os.getpid()))
    stop = threading.Event()
    dirty = threading.Event()
    force = threading.Event()  # set by Rex events, the 60 s drift timer, a reconnect
    dirty.set()
    force.set()
    followups = 0
    focus_sessions: set[str] = set()  # Rex sessions whose view changed since the last pass (focus may have moved)
    focus_lock = threading.Lock()
    signal.signal(signal.SIGTERM, lambda *_: (stop.set(), dirty.set()))
    signal.signal(signal.SIGINT, lambda *_: (stop.set(), dirty.set()))

    def herdr_reader():
        backoff = 0.5
        while not stop.is_set():
            try:
                ad.api.subscribe(stop, lambda ev: dirty.set())
            except Exception as e:  # noqa: BLE001
                log(f"herdr subscription lost ({e}); resubscribing")
            dirty.set()
            if stop.wait(backoff):
                return
            backoff = min(backoff * 2, 5)

    rex_down = threading.Event()

    def rex_reader():
        backoff = 0.5
        while not stop.is_set():
            proc = None
            try:
                proc = subprocess.Popen(ad.rex.argv("events", "--all", "--json"), stdout=subprocess.PIPE,
                                        stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True)
                backoff = 0.5
                for line in proc.stdout:
                    if stop.is_set():
                        break
                    try:
                        msg = json.loads(line)
                    except ValueError:
                        continue
                    if rex_event_relevant(msg):
                        sess = rex_event_session(msg)
                        if sess:
                            with focus_lock:
                                focus_sessions.add(sess)
                        force.set()
                        dirty.set()
                rc2 = proc.wait()
            except Exception as e:  # noqa: BLE001
                log(f"rex events failed: {e}")
            finally:
                if proc and proc.poll() is None:
                    proc.terminate()
            if stop.is_set():
                return
            log("rex event stream ended: Rex server restarted or unreachable; reconnecting")
            rex_down.set()
            force.set()
            dirty.set()
            if stop.wait(backoff):
                return
            backoff = min(backoff * 2, 5)

    threading.Thread(target=herdr_reader, daemon=True).start()
    threading.Thread(target=rex_reader, daemon=True).start()
    log(f"running: herdr {cfg.herdr_socket}, Rex {cfg.rex_server or 'local'}, host {cfg.host}")
    while not stop.is_set():
        wait = cfg.interval if ad.next_wake is None else max(0.2, min(cfg.interval, ad.next_wake - time.time()))
        if not dirty.wait(timeout=wait):  # a timeout is the 60 s drift check (D6), or a pending reopen
            force.set()
        if stop.is_set():
            break
        if cfg.off_file.exists():
            log("kill switch appeared: stopping")
            break
        time.sleep(0.15)  # debounce a burst of events into one pass
        dirty.clear()
        strong = force.is_set()
        force.clear()
        if rex_down.is_set():
            # the Rex server went away (restart, update): wait for it, then run the start-up gate
            # again (D4) before touching anything; a server that is merely down is not a refusal
            if not wait_for_rex(ad.rex, stop):
                break
            rex_down.clear()
            rc = do_check(cfg, api)
            if rc:
                return rc
            ad.verify_fg = True
        with focus_lock:
            seen_sessions = list(focus_sessions)
            focus_sessions.clear()
        for sess in seen_sessions:
            try:
                ad.check_focus(sess)
            except Exception as e:  # noqa: BLE001 - marking seen is best effort; the pass below still runs
                log(f"focus check failed: {type(e).__name__}: {e}")
        try:
            acts = ad.reconcile(force=strong)
            if any(acts.values()):
                log("pass: " + ", ".join(f"{k} {len(v)}" for k, v in acts.items() if v))
                if any(acts.get(k) for k in ("synced", "rebuilt", "opened", "closed")):
                    followups += 1
                    if followups <= 6:
                        force.set()  # confirm what was changed with a fresh read of both sides
                        dirty.set()
                    else:
                        log("six passes in a row changed something; waiting for the next event or the 60 s check")
            if not any(acts.get(k) for k in ("synced", "rebuilt", "opened", "closed")):
                followups = 0
        except (ConnectionError, FileNotFoundError, OSError) as e:
            log(f"herdr not reachable ({e}); retrying")
            time.sleep(1)
            force.set()
            dirty.set()
        except RexError as e:
            log(f"rex call failed: {e}; retrying")
            time.sleep(1)
            force.set()
            dirty.set()
        except Exception as e:  # noqa: BLE001 - keep serving; the next pass re-reads everything
            log(f"pass failed: {type(e).__name__}: {e}")
            time.sleep(1)
            force.set()
            dirty.set()
    with contextlib.suppress(FileNotFoundError):
        cfg.pid_file.unlink()
    return 0


# --------------------------------------------------------------------------- kill switch


def adapter_pid(cfg: Config) -> int | None:
    try:
        pid = int(cfg.pid_file.read_text().strip())
    except (FileNotFoundError, ValueError):
        return None
    r = subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, text=True)
    return pid if "herdr_rex" in r.stdout and " run" in r.stdout else None


def do_off(cfg: Config) -> int:
    """D5: write the off file, stop the adapter, close every Rex session it owns. Programs
    live in herdr-core and are not touched."""
    t0 = time.time()
    cfg.config_dir.mkdir(parents=True, exist_ok=True)
    cfg.off_file.write_text(time.strftime("%Y-%m-%dT%H:%M:%S") + "\n")
    pid = adapter_pid(cfg)
    if pid:
        with contextlib.suppress(ProcessLookupError):
            os.kill(pid, signal.SIGTERM)
        for _ in range(30):
            if adapter_pid(cfg) != pid:
                break
            time.sleep(0.1)
    label = os.environ.get("HERDR_REX_LAUNCHD_LABEL")
    if label:
        subprocess.run(["launchctl", "bootout", f"gui/{os.getuid()}/{label}"], capture_output=True)
    rex = Rex(cfg)
    closed = []
    try:
        ad = Adapter(cfg)
        try:
            ad._all_keys = {p["pane_key"] for p in ad.api.snapshot().get("panes", []) if p.get("pane_key")}
        except Exception:  # noqa: BLE001 - herdr may be down: then only tagged blocks prove ownership
            ad._all_keys = set()
        for sid, s in ad.read_rex().items():  # only the sessions this herdr instance owns
            rex.call("session.destroy", {"session_id": sid}, session=sid)
            closed.append(s["label"])
    except RexError as e:
        log(f"could not close every session: {e}")
        print(json.dumps({"off": True, "closed": closed, "error": str(e)}))
        return 1
    print(json.dumps({"off": True, "closed": closed, "seconds": round(time.time() - t0, 2)}))
    return 0


def do_on(cfg: Config) -> int:
    with contextlib.suppress(FileNotFoundError):
        cfg.off_file.unlink()
    label = os.environ.get("HERDR_REX_LAUNCHD_LABEL")
    if label:
        subprocess.run(["launchctl", "kickstart", f"gui/{os.getuid()}/{label}"], capture_output=True)
    print(json.dumps({"off": False, "note": "start the adapter (`herdr_rex.py run`, or its launchd agent) to open the blocks again"}))
    return 0


def do_drift(cfg: Config) -> int:
    """The drift check on demand (D6): read herdr's layout and Rex's windows afresh, print every
    difference, change nothing. Exit 0 when there is none, 1 when there is."""
    ad = Adapter(cfg)
    snap = ad.api.snapshot()
    els = {}
    for p in snap.get("panes", []):
        el, _why = ad.eligible(p)
        if el:
            els[p["pane_key"]] = el
    tab_by_id = {t["tab_id"]: t for t in snap.get("tabs", [])}
    layouts = {l["tab_id"]: l for l in snap.get("layouts", [])}
    diffs = ad.drift(els, tab_by_id, layouts, ad.read_rex())
    # a pane that should have a block and has none is a difference too
    rex_state = ad.read_rex()
    have_keys = {k for s in rex_state.values() for k in s["block_keys"].values()}
    for k, el in els.items():
        if k not in have_keys:
            diffs.append({"pane": el.pane["pane_id"], "kind": "no_block"})
    extra = sorted(have_keys - set(els))
    for k in extra:
        diffs.append({"pane_key": k, "kind": "block_without_pane"})
    print(json.dumps({"differences": len(diffs), "details": diffs}))
    return 1 if diffs else 0


def do_forward(cfg: Config, args: argparse.Namespace) -> int:
    """D10, ports: list the ports the program of a pane listens on (`hc get`, herdr-core feature
    max.ports, asked once per call because it scans processes) and, with --open, open a Rex forward to one.
    Rex's own per-block port discovery sees only `hc attach`, so this is the adapter's replacement for it."""
    ad = Adapter(cfg)
    snap = ad.api.snapshot()
    pane = next((p for p in snap.get("panes", []) if args.pane in (p.get("pane_id"), p.get("pane_key"))), None)
    if not pane:
        print(json.dumps({"error": f"no pane {args.pane}"}))
        return 2
    el, why = ad.eligible(pane)
    if not el or el.waiting:
        print(json.dumps({"error": f"pane {pane['pane_id']} is not attached through core: {why or 'waiting for core'}"}))
        return 2
    r = subprocess.run([cfg.hc, "get", el.address], capture_output=True, text=True, timeout=15,
                       env=ad.hc_env(el.session), stdin=subprocess.DEVNULL)
    if r.returncode != 0:
        print(json.dumps({"error": f"hc get {el.address}: {(r.stderr or r.stdout).strip()[:200]}"}))
        return 2
    doc = json.loads(r.stdout)
    ports = doc.get("ports") or []  # herdr-core max.ports; the field is absent when nothing listens and on an older core
    out = {"pane_id": pane["pane_id"], "pane_key": pane["pane_key"], "address": el.address, "ports": ports}
    if not args.open:
        print(json.dumps(out))
        return 0
    if args.port is None and len(ports) == 1:
        port = ports[0]["port"]
    else:
        port = args.port
    if port is None:
        out["error"] = "no port chosen: " + ("none listens (or this herdr-core predates max.ports)" if not ports else "several; pass --port N")
        print(json.dumps(out))
        return 3
    entry = next((p for p in ports if p["port"] == port), None)
    host = (entry or {}).get("address", "localhost")
    host = "localhost" if host in ("", "*", "0.0.0.0", "::", "127.0.0.1", "::1") else host
    rex_state = ad.read_rex()
    sid = next((i for i, st in rex_state.items() if pane["pane_key"] in st["block_keys"].values()), None)
    argv = ad.rex.argv("forward", "open", *(["--url-only"] if args.url_only else []), *(["-s", sid] if sid else []), f"{host}:{port}")
    if not args.detach:
        return subprocess.call(argv)
    proc = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, stdin=subprocess.DEVNULL,
                            start_new_session=True)
    line = ""
    deadline = time.time() + 10
    while time.time() < deadline and not line:
        if proc.poll() is not None:
            break
        line = proc.stdout.readline().strip()
    if not line:
        out["error"] = "rex forward open printed no address: " + (proc.stderr.read()[-200:] if proc.poll() is not None else "timeout")
        print(json.dumps(out))
        return 1
    out.update({"forward": {"target": f"{host}:{port}", "url": line, "pid": proc.pid, "rex_session": sid}})
    print(json.dumps(out))
    return 0


def do_status(cfg: Config) -> int:
    ad = Adapter(cfg)
    snap = ad.api.snapshot()
    rows = []
    for p in snap.get("panes", []):
        el, why = ad.eligible(p)
        rows.append({"pane_id": p.get("pane_id"), "pane_key": p.get("pane_key"), "eligible": bool(el), "why": why,
                     "address": p.get("core_address")})
    rex_state = ad.read_rex()
    print(json.dumps({"off": cfg.off_file.exists(), "panes": rows,
                      "rex_sessions": {sid: {"label": s["label"], "blocks": [l for (l, _w) in s["blocks"].values()]}
                                       for sid, s in rex_state.items()}}, indent=1))
    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="herdr_rex.py", description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("run", "once", "status", "check", "smoke", "pin", "off", "on", "drift"):
        add_common(sub.add_parser(name))
    fw = sub.add_parser("forward")
    add_common(fw)
    fw.add_argument("--pane", required=True, help="pane id (w1:p2) or pane key")
    fw.add_argument("--port", type=int, help="the port to forward (default: the only one)")
    fw.add_argument("--open", action="store_true", help="open a Rex forward to the port (rex forward open)")
    fw.add_argument("--url-only", action="store_true", help="with --open: print the forward's URL, do not open a browser")
    fw.add_argument("--detach", action="store_true", help="with --open: leave the forward running, print JSON with its URL and pid")
    return ap


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    cfg = config_from(args)
    if args.cmd == "run":
        return run_loop(cfg, once=False)
    if args.cmd == "once":
        return run_loop(cfg, once=True)
    if args.cmd == "status":
        return do_status(cfg)
    if args.cmd == "drift":
        return do_drift(cfg)
    if args.cmd == "forward":
        return do_forward(cfg, args)
    if args.cmd == "check":
        return do_check(cfg, HerdrApi(cfg.herdr_socket or ""))
    if args.cmd == "smoke":
        try:
            run_smoke(cfg)
        except SmokeFail as e:
            # a bare `smoke` never posts to a herdr it was not pointed at
            return refuse(cfg, HerdrApi(cfg.herdr_socket or "") if cfg.herdr_explicit else None,
                          e.method, e.detail, "")
        print("smoke: pass")
        return 0
    if args.cmd == "pin":
        print(render_pin(current_fingerprint(Rex(cfg))), end="")
        return 0
    if args.cmd == "off":
        return do_off(cfg)
    if args.cmd == "on":
        return do_on(cfg)
    return 2


if __name__ == "__main__":
    sys.exit(main())
