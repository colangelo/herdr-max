#!/usr/bin/env bash
# A throwaway stack for the Rex viewer work (openspec/changes/rex-viewer-over-herdr-core):
#   - a scratch herdr server (session NAME, runtime = core) with its own XDG dirs,
#   - the scratch herdr-core session that herdr starts for it (herdr-NAME),
#   - a scratch Rex server on its own unix socket, state dir and empty config.
# Nothing here reaches the user's own herdr server, core sessions or Rex server:
# every wrapper in <dir>/bin pins the scratch paths.
#
#   stack.sh up NAME      start the stack under ~/.local/state/rex-trial/NAME
#   stack.sh down NAME    stop every process of the stack and trash the folder
#   stack.sh dir NAME     print the folder
#
# After `up`, <dir>/bin holds: rx (rex), hx (herdr-max), hcx (hc), pyx (env for python
# drivers: prints the exports as one line). Sockets are kept under 100 bytes.
set -euo pipefail

cmd="${1:-}"
name="${2:-}"
[[ -n "$cmd" && -n "$name" ]] || { echo "usage: stack.sh up|down|dir NAME" >&2; exit 2; }
case "$name" in
  *[!a-z0-9-]*) echo "NAME must be lowercase letters, digits, dashes" >&2; exit 2 ;;
esac
ROOT_STATE="${REX_TRIAL_ROOT:-$HOME/.local/state/rex-trial}"
D="$ROOT_STATE/$name"
REXBIN="${REXBIN:-$HOME/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex}"
HERDR="${HERDR_BIN:-herdr-max}"
HC="${HC_BIN:-$HOME/.local/bin/hc}"

case "$cmd" in
  dir) echo "$D"; exit 0 ;;
  up)
    [[ ! -e "$D/rex/s.sock" ]] || { echo "stack $name already exists at $D" >&2; exit 1; }
    mkdir -p "$D"/{bin,c/herdr,r,s,rex}
    # ui.toast.delivery "herdr": with it off, notification.show answers shown=false and logs nothing
    # REX_TRIAL_EXPERIMENTAL: extra lines for [experimental], e.g. 'core_status_mirror = true' (one line per \n)
    printf '[experimental]\nruntime = "core"\nallow_nested = true\n%b\n\n[ui.toast]\ndelivery = "herdr"\n' "${REX_TRIAL_EXPERIMENTAL:-}" > "$D/c/herdr/config.toml"
    echo '-- empty throwaway rex config' > "$D/rex.lua"
    cat > "$D/bin/rx" <<EOF
#!/bin/bash
exec "$REXBIN" -S "unix://$D/rex/s.sock" --autostart=false "\$@"
EOF
    cat > "$D/bin/hx" <<EOF
#!/bin/bash
exec env -u HERDR_ENV -u HERDR_SOCKET_PATH -u HERDR_CLIENT_SOCKET_PATH -u HERDR_SESSION -u HERDR_WORKSPACE_ID -u HERDR_TAB_ID -u HERDR_PANE_ID -u HC_SOCKET -u HC_SESSION -u CLAUDECODE -u TMUX \\
  SHELL=/opt/homebrew/bin/zsh HERDR_NO_MACHINE_LEASES=1 XDG_CONFIG_HOME=$D/c XDG_RUNTIME_DIR=$D/r XDG_STATE_HOME=$D/s \\
  $HERDR --session $name "\$@"
EOF
    cat > "$D/bin/hcx" <<EOF
#!/bin/bash
exec env -u HERDR_ENV -u HERDR_SOCKET_PATH -u HERDR_CLIENT_SOCKET_PATH -u HC_SOCKET \\
  XDG_CONFIG_HOME=$D/c XDG_RUNTIME_DIR=$D/r XDG_STATE_HOME=$D/s HC_SESSION=herdr-$name $HC "\$@"
EOF
    chmod +x "$D/bin/rx" "$D/bin/hx" "$D/bin/hcx"
    # Rex first, then herdr (its core starts with its first core pane).
    nohup env -u HERDR_ENV -u HERDR_SOCKET_PATH -u REX_BLOCK -u REX_SESSION -u REX_SERVER \
      "$REXBIN" server run --listen "unix://$D/rex/s.sock" --state-dir "$D/rex/state" \
      --config "$D/rex.lua" --no-fs > "$D/rex/server.log" 2>&1 &
    echo $! > "$D/rex/server.pid"
    nohup "$D/bin/hx" server > "$D/herdr-server.out" 2>&1 &
    echo $! > "$D/herdr.pid"
    for _ in $(seq 1 50); do
      [[ -S "$D/rex/s.sock" && -S "$D/c/herdr/sessions/$name/herdr.sock" ]] && break
      sleep 0.2
    done
    [[ -S "$D/rex/s.sock" && -S "$D/c/herdr/sessions/$name/herdr.sock" ]] || { echo "stack did not come up; see $D" >&2; exit 1; }
    echo "$D"
    ;;
  down)
    [[ -d "$D" ]] || { echo "no stack $name" >&2; exit 0; }
    # herdr first: its panes end their core terminals; then its core; then rex.
    [[ -S "$D/c/herdr/sessions/$name/herdr.sock" ]] && "$D/bin/hx" server stop >/dev/null 2>&1 || true
    sleep 1
    # Only a running core: any hc call would start the session.
    [[ -S "$D/r/herdr-core/herdr-$name.sock" ]] && "$D/bin/hcx" server stop >/dev/null 2>&1 || true
    [[ -S "$D/rex/s.sock" ]] && "$D/bin/rx" server stop >/dev/null 2>&1 || true
    sleep 1
    for f in herdr.pid rex/server.pid; do
      p="$(cat "$D/$f" 2>/dev/null || true)"
      [[ -n "$p" ]] && kill -0 "$p" 2>/dev/null && kill "$p" 2>/dev/null || true
    done
    trash "$D" 2>/dev/null || mv "$D" "$D.gone.$$"
    ;;
  *) echo "usage: stack.sh up|down|dir NAME" >&2; exit 2 ;;
esac
