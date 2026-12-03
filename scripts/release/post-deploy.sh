#!/usr/bin/env bash
# post-deploy.sh <version> <base> <release-commit>: the full suite after a fast release (fork issue 487, house
# rule small-change-to-prod-in-10-minutes). Runs the full `just check` on <release-commit> in a detached
# worktree under the heavy lock. Green: tells herdr. Red: rolls forward automatically: reverts <base>..<release
# commit> on master (the code goes back to <base>; the version keeps rising), bumps the patch version, publishes
# with `just release-local`, bells mac-m4 and mac-m5 to install and tells herdr and manager-lab.
set -uo pipefail
VER=$1 BASE=$2 REL=$3
S=$HOME/.local/state/herdr-land
BIN=$(cd "$(dirname "$0")" && pwd)
REPO=/Users/ac/_sync/dev/herdr
BELL=/Users/ac/_sync/dev/infra/tools/agent-bell/agent-bell
WT=/Users/ac/dev/worktrees/herdr/post-deploy-$VER
HEAVY=(m4m-heavy --repo herdr -- env CARGO_BUILD_JOBS=6 NEXTEST_TEST_THREADS=6 NEXTEST_RETRIES=2 ZIG=/opt/homebrew/opt/zig@0.16/bin/zig CARGO_TARGET_DIR=/Users/ac/dev/worktrees/herdr/.target-shared)
# say <to> <flags> <text>: <flags> is one word list, split on purpose (--queue, or --wake --urgent).
say() { local to=$1 flags=$2 text=$3; # shellcheck disable=SC2086
  "$BELL" send --to "$to" $flags "$text" 2>&1 | tail -1 | jq -r '.to+" "+.state' 2>/dev/null; }
cd "$REPO" || exit 1
. "$BIN/delivery.sh"
P0=$(dv_now)
git worktree add -q --detach "$WT" "$REL" || exit 1
( cd "$WT" && "${HEAVY[@]}" just check ) > "$S/post-deploy-check-$VER.log" 2>&1
rc=$?
if [ $rc = 0 ]; then dv_emit "$VER" x-post_deploy "$P0" "$(dv_now)" "" "full just check" post-deploy.sh; else dv_emit "$VER" x-post_deploy "$P0" "$(dv_now)" false "full just check red" post-deploy.sh; fi
git worktree remove -f -f "$WT"
m4m-heavy --repo herdr -- "$BIN/trim.sh" >/dev/null 2>&1
if [ $rc = 0 ]; then
  echo "POST-DEPLOY GREEN $VER"
  say herdr --queue "post-deploy -> herdr: full just check GREEN on $VER ($(git rev-parse --short "$REL")). Nothing to do."
  exit 0
fi
fails=$(command grep -E 'FAIL \[|^error' "$S/post-deploy-check-$VER.log" | head -5 | tr '\n' ';' | cut -c1-600)
echo "POST-DEPLOY RED $VER: $fails"
# Known wall-clock flakes under load (#483) get two retries above (NEXTEST_RETRIES), so a red here is real.
# Roll forward: revert the shipped commits (not the release bump), then a new patch version.
[ "$(git symbolic-ref -q --short HEAD)" = master ] || { say herdr --wake "post-deploy -> herdr: $VER RED ($fails) but the root checkout is not on master: ROLL BACK BY HAND."; exit 1; }
picks=$(git rev-list --no-merges "$BASE..$REL~1")
[ -n "$picks" ] || { say herdr --wake "post-deploy -> herdr: $VER RED ($fails), nothing to revert in $BASE..$REL~1: look now."; exit 1; }
git revert --no-edit $picks >/dev/null 2>&1 || { git revert --abort; say herdr --wake "post-deploy -> herdr: $VER RED ($fails) and the revert conflicts: ROLL BACK BY HAND now."; exit 1; }
CUR=$(command grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
NEXT=$(echo "$CUR" | awk -F. '{print $1"."$2"."$3+1}')
gsed -i "0,/^version = \"$CUR\"/s//version = \"$NEXT\"/" Cargo.toml
cargo update --workspace --offline >/dev/null 2>&1
git add Cargo.toml Cargo.lock && git commit -q -m "release: herdr-max $NEXT (rolls back $VER, red post-deploy suite)"
git push -q internal master && git push -q origin master || { say herdr --wake "post-deploy -> herdr: rollback $NEXT committed but PUSH FAILED: look now."; exit 1; }
just release-local > "$S/release-$NEXT.log" 2>&1 || { say herdr --wake "post-deploy -> herdr: rollback $NEXT RELEASE FAILED: look now ($S/release-$NEXT.log)."; exit 1; }
for to in mac-m4 mac-m5; do
  say $to "--wake --urgent" "post-deploy -> $to (automatic rollback, herdr-max #487): please install herdr-max $NEXT NOW, same as the last install (brew update && just brew-upgrade herdr-max, panes kept). It reverts $VER, whose full suite went red after the deploy. Reply to herdr with the version and pane counts."
done
say herdr --wake "post-deploy -> herdr: $VER RED after deploy ($fails). Rolled forward to $NEXT (revert of $BASE..$REL~1), published, install bells sent. Log: $S/post-deploy-check-$VER.log"
say manager-lab --queue "post-deploy -> manager-lab (herdr-max #487): $VER went red in the post-deploy suite; automatic rollback to $NEXT published and installing on both Macs."
echo "ROLLED BACK $VER -> $NEXT"
