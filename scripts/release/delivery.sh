#!/usr/bin/env bash
# delivery.sh: delivery events for ac's dashboard "AI delivery time" (estate-delivery; house rule
# small-change-to-prod-in-10-minutes; format: ac/monitoring tools/delivery-events/README.md; fork issue 487).
# Sourced by release.sh and post-deploy.sh for dv_emit and dv_ready; run directly to record a Mac going live:
#   delivery.sh live <version> <m4m|ac-mbm5> [<time Z>]
# Once both Macs are recorded it emits deploy (install bells sent -> last Mac live), live and total (ready -> live).
DV_TOOL=/Users/ac/_sync/dev/monitoring/tools/delivery-events/delivery_events.py
DV_DIR=$HOME/.local/state/herdr-land/delivery
DV_PROJECT=herdr-max
mkdir -p "$DV_DIR"
dv_now() { date -u +%Y-%m-%dT%H:%M:%SZ; }
# dv_emit <change> <step> <start> <end> [ok] [detail] [source]: never fails the caller.
dv_emit() {
  local args=(emit --project "$DV_PROJECT" --change "$1" --step "$2" --start "$3" --end "$4" --source "${7:-release.sh}")
  [ -n "${5:-}" ] && args+=(--ok "$5")
  # The format allows one line of at most 120 chars; a long nextest filter is cut, never refused.
  [ -n "${6:-}" ] && args+=(--detail "$(printf '%s' "$6" | tr '\n' ' ' | cut -c1-120)")
  python3 "$DV_TOOL" "${args[@]}" >> "$DV_DIR/emit.log" 2>&1 || echo "delivery event $2 not sent (see $DV_DIR/emit.log)"
}
# dv_ready <base> <head>: the time the change was ready, in UTC: the committer time of the last commit in
# <base>..<head> whose subject is not gate-only (style, fixup, format, lint, ci); with none, the first commit.
dv_ready() {
  local t
  t=$(git log --format='%cI %s' "$1..$2" | command grep -viE '^[^ ]+ (style|fixup|format|lint|ci)(\(|:|!)|^[^ ]+ (fix ci|ruff format)' | head -1 | cut -d' ' -f1)
  [ -n "$t" ] || t=$(git log --reverse --format='%cI' "$1..$2" | head -1)
  [ -n "$t" ] || { dv_now; return; }
  gdate -u -d "$t" +%Y-%m-%dT%H:%M:%SZ
}
if [ "${BASH_SOURCE[0]}" = "$0" ] && [ "${1:-}" = live ]; then
  VER=$2 HOST=$3 T=${4:-$(dv_now)}
  # A live time is UTC and in the past; a later one is usually local time typed as Z (0.16.21, 2026-12-08).
  [[ "$T" > "$(dv_now)" ]] && { echo "refused: $T is later than now ($(dv_now)); give the time in UTC"; exit 1; }
  F=$DV_DIR/$VER.env
  [ -f "$F" ] || { echo "no $F: was $VER shipped by release.sh?"; exit 1; }
  echo "LIVE_${HOST//-/_}=$T" >> "$F"
  # shellcheck disable=SC1090
  . "$F"
  if [ -n "${LIVE_m4m:-}" ] && [ -n "${LIVE_ac_mbm5:-}" ] && [ -z "${TOTAL_SENT:-}" ]; then
    last=$(printf '%s\n%s\n' "$LIVE_m4m" "$LIVE_ac_mbm5" | sort | tail -1)
    dv_emit "$VER" deploy "$BELLS" "$last" "" "both Macs: m4m $LIVE_m4m, ac-mbm5 $LIVE_ac_mbm5"
    dv_emit "$VER" live "$last" "$last"
    dv_emit "$VER" total "$READY" "$last"
    echo "TOTAL_SENT=1" >> "$F"
    echo "total $VER: $READY -> $last"
  else
    echo "recorded $HOST live at $T for $VER"
  fi
fi
