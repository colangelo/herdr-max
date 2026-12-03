#!/usr/bin/env bash
# release.sh [--full] <version|-> <pr>... : land PRs and publish herdr-max <version>.
#
# Default, the fast path (house rule small-change-to-prod-in-10-minutes, fork issue 487): land each PR locally
# (fast-forward or cherry-pick), gate on `cargo fmt --check` plus nextest on the tests that cover the changed
# files (targeted-filter.sh), bump, push, `just release-local`, bell mac-m4 and mac-m5 to install, close the PRs,
# then start post-deploy.sh in the background: the full `just check`, and an automatic roll-forward revert when
# it is red.
#
# --full: the old gated path (GitHub PR CI or the homelab gate, then the full `just check` before the deploy).
# Use it for broad refactors and for any change that opens a new way in for an outsider (rule point 3).
set -uo pipefail
# Run from a private copy: a land or release changes files in this checkout, scripts/release/ included, and bash
# reads a script while it runs (never edit a running bash script). Each run gets its own copy dir.
if [ -z "${HERDR_RELEASE_RUN:-}" ]; then
  RUN=$(mktemp -d "$HOME/.local/state/herdr-land/run.XXXXXX") || exit 1
  cp "$(dirname "$0")"/*.sh "$RUN"/ && HERDR_RELEASE_RUN=$RUN exec "$RUN/$(basename "$0")" "$@"
  exit 1
fi
BIN=$HERDR_RELEASE_RUN
cd /Users/ac/_sync/dev/herdr
[ "$(git symbolic-ref -q --short HEAD)" = master ] || { echo "NOT-ON-MASTER"; exit 1; }
FULL=0; [ "${1:-}" = --full ] && { FULL=1; shift; }
VER=$1; shift
S=$HOME/.local/state/herdr-land
R=colangelo/herdr-max
BELL=/Users/ac/_sync/dev/infra/tools/agent-bell/agent-bell
HEAVY=(m4m-heavy --repo herdr -- env CARGO_BUILD_JOBS=6 NEXTEST_TEST_THREADS=6 ZIG=/opt/homebrew/opt/zig@0.16/bin/zig)
# The targeted gate is a fast gate: no m4m-heavy slot, nice 15, at most 4 workers (CONTEXT MACHINES/m4m.md).
FAST=(nice -n 15 env CARGO_BUILD_JOBS=4 NEXTEST_TEST_THREADS=4 ZIG=/opt/homebrew/opt/zig@0.16/bin/zig)
T0=$(date +%s)
# Delivery events for ac's dashboard (delivery.sh; ac/contrarian#13).
. "$BIN/delivery.sh"
READY=""
stamp() { echo "t+$(( $(date +%s) - T0 ))s $*"; }

if [ $FULL = 1 ]; then
  # Wait until every non-Windows check of each PR is done (Windows is advisory, herdr-max issue 475).
  for pr in "$@"; do
    while command gh pr checks "$pr" -R $R --json name,state -q '.[]|select((.name|test("(?i)windows")|not) and (.state=="PENDING" or .state=="QUEUED" or .state=="IN_PROGRESS"))|.name' 2>/dev/null | command grep -q .; do sleep 90; done
  done
  out=$("$BIN/land.sh" "$@" 2>&1); echo "$out" | command grep -E "LANDED|NOT-GREEN|check=|homelab gate"; echo "$out" | command grep -q "^LANDED" || { echo "LAND FAILED"; echo "$out" | command grep -E "FAILED|NOT-|NO-CHECKS|HEAD-MOVED|CONFLICT|error" | tail -8; exit 1; }
  BASE=""
else
  git fetch -q origin
  # Local commits not yet on origin (a direct fix, no PR) ship too and are gated with the rest.
  BASE=$(git merge-base HEAD origin/master); START=$(git rev-parse HEAD)
  for P in "$@"; do
    H=$(command gh pr view "$P" -R $R --json headRefOid --jq .headRefOid) || { echo "NO-PR-HEAD $P"; exit 1; }
    git cat-file -e "$H^{commit}" 2>/dev/null || git fetch -q origin "$H" || { echo "NO-COMMIT $P $H"; exit 1; }
    if git merge-base --is-ancestor HEAD "$H"; then
      git merge -q --ff-only "$H" || { echo "FF-FAILED $P"; exit 1; }
    else
      C=$(git rev-list --reverse --cherry-pick --right-only --no-merges "HEAD...$H")
      [ -n "$C" ] && { git cherry-pick $C >/dev/null || { git cherry-pick --abort; git reset -q --keep "$START"; echo "PICK-FAILED $P"; exit 1; }; }
    fi
    echo "merged-local $P"
  done
  stamp "landed locally $BASE..$(git rev-parse --short HEAD)"
  READY=$(dv_ready "$BASE" HEAD); G0=$(dv_now)
  F=$("$BIN/targeted-filter.sh" "$BASE" HEAD)
  cargo fmt --check >/dev/null 2>&1 || { git reset -q --keep "$START"; echo "FMT FAILED (master reset to $START)"; exit 1; }
  if [ "$F" != none ]; then
    stamp "targeted tests: $F"
    "${FAST[@]}" cargo nextest run --locked -E "$F" --status-level fail --final-status-level slow --failure-output final --success-output never > "$S/targeted-$VER.log" 2>&1 \
      || { git reset -q --keep "$START"; echo "TARGETED TESTS FAILED (master reset to $START)"; command grep -E 'FAIL \[|^error' "$S/targeted-$VER.log" | head; exit 1; }
    command grep -E 'Summary' "$S/targeted-$VER.log" | tail -1
  fi
  stamp "gate passed"
  GATE_OK=1
fi

if [ "$VER" = "-" ]; then
  git push -q internal master && git push -q origin master || { echo "PUSH FAILED"; exit 1; }
  echo "LANDED-ONLY $*"; exit 0
fi
cur=$(command grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
gsed -i "0,/^version = \"$cur\"/s//version = \"$VER\"/" Cargo.toml
cargo update --workspace --offline >/dev/null 2>&1
git add Cargo.toml Cargo.lock && git commit -q -m "release: herdr-max $VER" || { echo "BUMP COMMIT FAILED"; exit 1; }
if [ $FULL = 1 ]; then
  "${HEAVY[@]}" just check > "$S/check-$VER.log" 2>&1 || { echo "CHECK FAILED $VER"; tail -20 "$S/check-$VER.log"; exit 1; }
fi
git push -q internal master && git push -q origin master || { echo "PUSH FAILED"; exit 1; }
stamp "pushed $(git rev-parse --short HEAD)"
if [ -n "$READY" ]; then
  dv_emit "$VER" ready "$READY" "$READY" "" "$(git log -1 --format=%h HEAD~1)"
  dv_emit "$VER" test "$G0" "$(dv_now)" "" "fmt + targeted nextest: ${F:-none}"
fi
R0=$(date +%s)
just release-local > "$S/release-$VER.log" 2>&1 || { echo "RELEASE FAILED"; tail -20 "$S/release-$VER.log"; [ -n "$READY" ] && dv_emit "$VER" build "$(gdate -u -d @$R0 +%Y-%m-%dT%H:%M:%SZ)" "$(dv_now)" false "just release-local failed"; exit 1; }
R1=$(date +%s)
command grep -E 'built in|Finished' "$S/release-$VER.log" | tail -2
if [ -n "$READY" ]; then
  # Split the release-local time into lock wait, compile and publish from its log.
  built=$(sed -n 's/.*built in \([0-9]*\) s.*/\1/p' "$S/release-$VER.log" | tail -1)
  comp=$(sed -n 's/.*Finished `release` profile.* in \(.*\)$/\1/p' "$S/release-$VER.log" | tail -1 | awk '{s=0; for(i=1;i<=NF;i++){v=$i; if(v~/m$/){sub(/m$/,"",v); s+=v*60} else if(v~/s$/){sub(/s$/,"",v); s+=v}} printf "%d", s}')
  built=${built:-0}; comp=${comp:-$built}; [ "$comp" -gt "$built" ] && comp=$built
  iso() { gdate -u -d "@$1" +%Y-%m-%dT%H:%M:%SZ; }
  dv_emit "$VER" lock_wait "$(iso $R0)" "$(iso $((R0 + built - comp)))" "" "m4m release lane"
  dv_emit "$VER" build "$(iso $((R0 + built - comp)))" "$(iso $((R0 + built)))" "" "cargo build --release (aarch64)"
  dv_emit "$VER" x-publish "$(iso $((R0 + built)))" "$(iso $R1)" "" "GitHub beta release + tap formula"
fi
stamp "published $(command gh release view beta -R $R --json name -q .name 2>/dev/null)"
for to in mac-m4 mac-m5; do
  host=m4m; [ $to = mac-m5 ] && host=ac-mbm5
  "$BELL" send --to $to --wake --urgent "herdr -> $to (fast release, house rule small-change-to-prod-in-10-minutes, herdr-max #487): please install herdr-max $VER on $host NOW: brew update && just brew-upgrade herdr-max (or brew upgrade colangelo/tap/herdr-max + the usual live handoff), panes kept, close any popup first (#445). Also restart any herdr-max --remote viewer still on an older binary (#486). Reply with herdr-max --version, pane count before/after and the minute it went live." 2>&1 | tail -1 | jq -r '.to+" "+.state' 2>/dev/null
done
stamp "install bells sent"
[ -n "$READY" ] && printf 'READY=%s\nBELLS=%s\n' "$READY" "$(dv_now)" > "$DV_DIR/$VER.env"
for P in "$@"; do
  command gh pr view "$P" -R $R --json state --jq .state 2>/dev/null | command grep -q OPEN &&
    command gh pr close "$P" -R $R -c "Landed on master and released in herdr-max $VER." >/dev/null 2>&1
done
if [ $FULL = 0 ]; then
  nohup "$BIN/post-deploy.sh" "$VER" "$BASE" "$(git rev-parse HEAD)" > "$S/post-deploy-$VER.log" 2>&1 &
  echo "post-deploy suite started (pid $!, log $S/post-deploy-$VER.log)"
else
  m4m-heavy --repo herdr -- "$BIN/trim.sh"
fi
echo "RELEASED $VER"
