#!/usr/bin/env bash
# Rex viewer phase 1: gates G1 (echo latency), G2 (CPU), G3 (memory)
# (openspec/changes/rex-viewer-over-herdr-core, tasks 1.1). Thresholds live in tasks.md and were
# fixed before the first run; this script only measures and prints raw numbers.
#
#   measure.sh g1  [OUTDIR]   500 samples per path: (a) Rex block runs the probe, (b) Rex block
#                             runs `hc attach` to a core terminal running the probe, (c) the
#                             herdr API path to that same terminal (pane.send_input +
#                             pane.wait_for_output, and a polling variant), run twice
#   measure.sh g23 [OUTDIR]   CPU seconds and `footprint` of every process in the TUI chain and
#                             the Rex chain, idle (IDLE_SECS, default 300) and during a burst
#                             (BURST_BYTES per pane in BURST_SECS; default 20 MB in 60 s on 4 panes)
#
# Everything runs on a throwaway stack (stack.sh): scratch herdr server and core session, scratch
# Rex server. Never the user's. Heavy work (a build, a test suite) is the caller's to wrap in
# m4m-heavy; this script's load is the 4-pane burst in g23, niced, and the caller announces it to
# manager-lab first.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
ADAPTER="$ROOT/integrations/rex-viewer/herdr_rex.py"
PROBE="$HERE/echo_probe.py"
LIB="$HERE/measure_lib.py"
PY="${PYTHON:-python3}"
IDLE_SECS="${IDLE_SECS:-300}"
BURST_BYTES="${BURST_BYTES:-20000000}"
BURST_SECS="${BURST_SECS:-60}"
SAMPLES="${SAMPLES:-500}"
OUT="${2:-$HERE/results/raw}"
mkdir -p "$OUT"

json_get() { "$PY" -I -c 'import json,sys; d=json.load(sys.stdin)
for k in sys.argv[1].split("."): d=d[int(k)] if k.isdigit() else d[k]
print(d)' "$1"; }

adapter() { # adapter SUBCMD -- run the adapter against the current stack
  ${ADAPTER_PREFIX:-} "$PY" -I "$ADAPTER" "$1" --rex-server "unix://$D/rex/s.sock" --herdr-socket "$D/c/herdr/sessions/$NAME/herdr.sock" \
    --herdr-session "$NAME" --block-env "XDG_RUNTIME_DIR=$D/r" --block-env "XDG_CONFIG_HOME=$D/c" \
    --block-env "XDG_STATE_HOME=$D/s" --config-dir "$D/cfg" --host "$NAME" --hc "$HOME/.local/bin/hc" "${@:2}"
}

start_stack() { NAME="$1"; D="$("$HERE/stack.sh" up "$NAME")"; trap stop_stack EXIT; }
stop_stack() { trap - EXIT; [[ -n "${TMUXSOCK:-}" ]] && tmux -L "$TMUXSOCK" kill-server 2>/dev/null || true
  "$HERE/stack.sh" down "$NAME" >/dev/null 2>&1 || true; }

new_workspace() { # new_workspace LABEL -> prints root pane id
  "$D/bin/hx" workspace create --cwd /var/tmp --label "$1" | json_get result.root_pane.pane_id; }
split_pane() { "$D/bin/hx" pane split "$1" --direction "$2" --ratio "${3:-0.5}" | json_get result.pane.pane_id; }
run_in_pane() { "$D/bin/hx" pane run "$1" "$2" >/dev/null; }

g1() {
  start_stack m-g1
  local ws_pane; ws_pane="$(new_workspace g1)"
  run_in_pane "$ws_pane" "$PY -I $PROBE serve --log $D/probe-bc.log"
  sleep 2
  local sock="$D/c/herdr/sessions/$NAME/herdr.sock"
  # (a) a Rex block that runs the probe directly (its own session; the adapter does not own it)
  cat > "$D/pa.json" <<EOF
{"label":"probe-a","initial_windows":[{"window_label":"a","layout":{"block":{"flavor":"com.superlogical.terminal.shell","label":"probe-a","options":{"shell":"none","command":["$PY","-I","$PROBE","serve","--log","$D/probe-a.log"]}}}}]}
EOF
  local ra; ra="$("$D/bin/rx" api call session.create @"$D/pa.json")"
  local a_sid a_bid
  a_sid="$(echo "$ra" | json_get session_id)"; a_bid="$(echo "$ra" | json_get initial_windows.0.block_ids.0)"
  # (b) the adapter opens the Rex block for the probe pane: hc attach <address>
  adapter once >/dev/null
  local b_sid b_bid
  b_sid="$("$D/bin/rx" api call session.list | "$PY" -I -c '
import json,sys
d=json.load(sys.stdin)
for s in d["sessions"]:
    if s["label"].startswith("hm·"):
        print(s["session_id"]); break')"
  b_bid="$("$D/bin/rx" api call -s "$b_sid" session.view | "$PY" -I -c '
import json,sys
d=json.load(sys.stdin)
print(d["windows"][0]["layers"][0]["blocks"][0]["block_id"])')"
  echo "paths: a=$a_bid b=$b_bid c=pane $ws_pane" >&2
  for round in 1 2; do
    echo "--- round $round" >&2
    "$PY" -I "$PROBE" rex --sock "$D/rex/s.sock" --session "$a_sid" --block "$a_bid" --samples "$SAMPLES" --raw > "$OUT/g1-a-$round.json" || echo "driver failed: round $round" >&2
    "$PY" -I "$PROBE" rex --sock "$D/rex/s.sock" --session "$b_sid" --block "$b_bid" --samples "$SAMPLES" --raw > "$OUT/g1-b-$round.json" || echo "driver failed: round $round" >&2
    "$PY" -I "$PROBE" herdr --socket "$sock" --pane "$ws_pane" --mode wait --samples "$SAMPLES" --raw > "$OUT/g1-c-wait-$round.json" || echo "driver failed: round $round" >&2
    "$PY" -I "$PROBE" herdr --socket "$sock" --pane "$ws_pane" --mode read --samples "$SAMPLES" --raw > "$OUT/g1-c-read-$round.json" || echo "driver failed: round $round" >&2
  done
  cp "$D/probe-a.log" "$OUT/g1-probe-a.log" 2>/dev/null || true
  cp "$D/probe-bc.log" "$OUT/g1-probe-bc.log" 2>/dev/null || true
  "$PY" -I - "$OUT" <<'EOF'
import json, statistics, sys
out = sys.argv[1]
def load(name):
    d = json.load(open(f"{out}/{name}"))
    return d
rows = {}
for p in ("a", "b", "c-wait", "c-read"):
    for r in (1, 2):
        d = load(f"g1-{p}-{r}.json")
        rows[f"{p}#{r}"] = d
def stats(ms):
    s = sorted(ms); q = lambda x: s[min(len(s) - 1, int(x * len(s)))]
    return statistics.median(ms), q(0.95)
print("path        n   median_ms  p95_ms")
for k, d in rows.items():
    print(f"{k:10} {d['n']:4} {d['median_ms']:9.3f} {d['p95_ms']:7.3f}")
for r in (1, 2):
    a, b = rows[f"a#{r}"], rows[f"b#{r}"]
    print(f"round {r}: (b)-(a) median {b['median_ms'] - a['median_ms']:.3f} ms, p95 {b['p95_ms'] - a['p95_ms']:.3f} ms; "
          f"(b)-(c-wait) median {b['median_ms'] - rows[f'c-wait#{r}']['median_ms']:.3f} ms; "
          f"(b)-(c-read) median {b['median_ms'] - rows[f'c-read#{r}']['median_ms']:.3f} ms")
EOF
}

g1tui() { # the herdr TUI end to end through a private tmux (upper bound: tmux calls are process spawns)
  start_stack m-g1t
  TMUXSOCK="rexg1t$$"
  local ws_pane; ws_pane="$(new_workspace g1t)"
  run_in_pane "$ws_pane" "$PY -I $PROBE serve"
  sleep 2
  tmux -L "$TMUXSOCK" -f /dev/null new-session -d -x 200 -y 50 "$D/bin/hx"
  sleep 3
  "$PY" -I "$PROBE" tmux --tmux-socket "$TMUXSOCK" --samples "${SAMPLES_TUI:-300}" --raw > "$OUT/g1-tui.json" || echo "driver failed" >&2
  "$PY" -I -c 'import json,sys; d=json.load(open(sys.argv[1])); d.pop("ms",None); print(d)' "$OUT/g1-tui.json"
}

chain_pids() { # chain_pids rex|tui -> comma separated pids; sets CORE_PIDS etc.
  local st core holder srv rexs
  st="$("$D/bin/hcx" server status --json)"
  core="$(echo "$st" | json_get pid)"; holder="$(echo "$st" | json_get holder.pid)"
  srv="$(cat "$D/herdr.pid")"; rexs="$(cat "$D/rex/server.pid")"
  CORE_PIDS="$core,$holder"; SERVER_PID="$srv"; REX_PID="$rexs"
}

attach_pids() { # the `hc attach` processes under this stack's Rex server (found by ancestry, not by name alone)
  ps -axo pid=,ppid=,command= | "$PY" -I -c '
import sys
rows = []
for line in sys.stdin:
    parts = line.split(None, 2)
    if len(parts) == 3:
        rows.append((int(parts[0]), int(parts[1]), parts[2]))
root = int(sys.argv[1])
kids = {}
for pid, ppid, cmd in rows:
    kids.setdefault(ppid, []).append((pid, cmd))
seen, stack, found = set(), [root], []
while stack:
    cur = stack.pop()
    for pid, cmd in kids.get(cur, []):
        if pid in seen:
            continue
        seen.add(pid)
        stack.append(pid)
        if " attach " in cmd and "--history" in cmd and "login" not in cmd.split()[0]:
            found.append(pid)
print(",".join(str(p) for p in sorted(found)))' "$REX_PID"
}

g23() {
  start_stack m-g23
  TMUXSOCK="rexg23$$"
  local panes=()
  panes+=("$(new_workspace g23)")
  panes+=("$(split_pane "${panes[0]}" right 0.5)")
  panes+=("$(split_pane "${panes[0]}" down 0.5)")
  panes+=("$(split_pane "${panes[1]}" down 0.5)")
  sleep 2
  chain_pids
  local res="$OUT/g23.json"; [[ -n "${KEEP_RESULTS:-}" && -s "$res" ]] || echo '{}' > "$res"
  record() { # record KEY JSON
    "$PY" -I -c 'import json,sys; d=json.load(open(sys.argv[1])); d[sys.argv[2]]=json.loads(sys.argv[3]); json.dump(d,open(sys.argv[1],"w"),indent=1)' "$res" "$1" "$2"; }

  record "load_at_start" "\"$(uptime | sed 's/"//g')\""
  for chain in ${CHAINS:-tui rex}; do
    echo "=== chain $chain" >&2
    local extra=""
    if [[ "$chain" == tui ]]; then
      tmux -L "$TMUXSOCK" -f /dev/null new-session -d -x 200 -y 50 "$D/bin/hx"
      sleep 3
      extra="$(tmux -L "$TMUXSOCK" list-panes -F '#{pane_pid}')"
    else
      tmux -L "$TMUXSOCK" kill-server 2>/dev/null || true
      sleep 2
      # the adapter runs as its daemon for the whole chain, under `time -l` so the CPU of the
      # `rex` and `hc` processes it spawns is counted with it (ps cputime would miss them)
      ADAPTER_PREFIX="/usr/bin/time -l -o $D/adapter.time" adapter run >/dev/null 2>"$D/adapter.log" &
      sleep 8
      extra="$(attach_pids)"
      ADAPTER_PID="$(cat "$D/cfg/adapter.pid" 2>/dev/null || true)"
    fi
    local pids="$CORE_PIDS,$SERVER_PID,$extra"
    [[ "$chain" == rex ]] && pids="$pids,$REX_PID"
    echo "pids: $pids" >&2
    # (i) idle
    echo "idle ${IDLE_SECS}s" >&2
    record "$chain.pids" "$("$PY" -I -c 'import json,sys; print(json.dumps({"core":sys.argv[1],"server":sys.argv[2],"extra":sys.argv[3],"rex":sys.argv[4]}))' "$CORE_PIDS" "$SERVER_PID" "$extra" "$REX_PID")"
    record "$chain.idle" "$("$PY" -I "$LIB" sample --pids "$pids" --seconds "$IDLE_SECS")"
    # (ii) burst on all 4 panes, niced
    echo "burst" >&2
    local pidsfile="$D/burst-$chain.out"
    for p in "${panes[@]}"; do
      run_in_pane "$p" "nice -n 10 $PY -I $LIB burst --bytes $BURST_BYTES --seconds $BURST_SECS"
    done
    record "$chain.burst" "$("$PY" -I "$LIB" sample --pids "$pids" --seconds "$((BURST_SECS + 5))")"
    # footprint after the burst (history is 10000 lines per hc attach; core keeps its own)
    record "$chain.footprint_after_burst" "$("$PY" -I "$LIB" footprint --pids "$pids")"
    for p in "${panes[@]}"; do
      "$D/bin/hx" pane read "$p" --source recent --lines 3 2>/dev/null | grep -c BURST-DONE >&2 || true
    done
    record "$chain.load_after" "\"$(uptime | sed 's/"//g')\""
    if [[ "$chain" == rex ]]; then
      adapter off >/dev/null 2>&1 || true; sleep 2; adapter on >/dev/null
      record "rex.adapter_time_l" "\"$(tr '\n' ' ' < "$D/adapter.time" | sed 's/"//g' | cut -c1-400)\""
      record "rex.adapter_log" "\"$(tail -5 "$D/adapter.log" | tr '\n' '|' | sed 's/"//g')\""
    fi
  done
  cat "$res"
}

case "${1:-}" in
  g1) g1 ;;
  g23) g23 ;;
  g1tui) g1tui ;;
  *) echo "usage: measure.sh g1|g1tui|g23 [OUTDIR]" >&2; exit 2 ;;
esac
