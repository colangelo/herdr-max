#!/usr/bin/env bash
# land.sh <pr> [<pr>...] [--beta]
# Lands each PR in order on all-green CI (every check "pass", read with the
# real grep), fast-forward or cherry-pick of commits not yet on master, then
# one gated `just check`, push to origin + internal, close leftover PRs, and
# optionally `just beta-local`. Never resets the tree (ac's uncommitted edits).
set -uo pipefail
# Run from a private copy: a land or release changes files in this checkout, scripts/release/ included, and bash
# reads a script while it runs (never edit a running bash script). Each run gets its own copy dir.
if [ -z "${HERDR_RELEASE_RUN:-}" ]; then
  RUN=$(mktemp -d "$HOME/.local/state/herdr-land/run.XXXXXX") || exit 1
  cp "$(dirname "$0")"/*.sh "$RUN"/ && HERDR_RELEASE_RUN=$RUN exec "$RUN/$(basename "$0")" "$@"
  exit 1
fi
BIN=$HERDR_RELEASE_RUN
cd /Users/ac/_sync/dev/herdr || exit 1
[ "$(git symbolic-ref -q --short HEAD)" = master ] || { echo "NOT-ON-MASTER: the root checkout is not on master; refusing"; exit 1; }
R=colangelo/herdr-max
BETA=0; PRS=()
# Homelab gate (fork issue 477): when GitHub reports no checks for a PR (an Actions outage), accept a
# Woodpecker pipeline on internal (repo 12) whose Linux "ci" workflow passed and whose commit holds every
# commit of the PR, matched by patch id, so a land branch of cherry-picks counts. macOS there is advisory,
# as on GitHub: the m4m just check below is the macOS gate.
woodpecker_gate() {
  local H=$1 tok n c st out
  tok=$(bao kv get -mount=kv -field=token agents/woodpecker-pat 2>/dev/null) || return 1
  [ -n "$tok" ] || return 1
  git fetch -q origin && git fetch -q internal || return 1
  git cat-file -e "$H^{commit}" 2>/dev/null || return 1
  curl -fsS -H "Authorization: Bearer $tok" "https://ci.cat-bluegill.ts.net/api/repos/12/pipelines?per_page=30" > /tmp/wp-pipelines.json || return 1
  while read -r n c; do
    git cat-file -e "$c^{commit}" 2>/dev/null || continue
    out=$(git cherry "$c" "$H" origin/master) || continue
    printf '%s\n' "$out" | command grep -q '^+' && continue
    st=$(curl -fsS -H "Authorization: Bearer $tok" "https://ci.cat-bluegill.ts.net/api/repos/12/pipelines/$n" | jq -r '.workflows[]?|select(.name=="ci")|.state')
    [ "$st" = success ] || continue
    echo "homelab gate: Woodpecker pipeline $n (${c:0:8}) passed the Linux gate on these commits"
    return 0
  done < <(jq -r '.[]|"\(.number) \(.commit)"' /tmp/wp-pipelines.json)
  return 1
}
for a in "$@"; do [ "$a" = --beta ] && BETA=1 || PRS+=("$a"); done
for P in "${PRS[@]}"; do
  H=$(command gh pr view "$P" -R $R --json headRefOid --jq .headRefOid) || exit 1
  echo "PR $P head=$H"
  sleep 15
  command gh pr checks "$P" -R $R --watch --interval 60 >/dev/null 2>&1
  command gh pr checks "$P" -R $R 2>&1 | command grep -v '^ \|^hint' | cut -f1,2 > "/tmp/pr$P.txt"
  cat "/tmp/pr$P.txt"
  if [ ! -s "/tmp/pr$P.txt" ] || command grep -q 'no checks reported' "/tmp/pr$P.txt"; then
    woodpecker_gate "$H" || { echo "NO-CHECKS $P (none on GitHub, and no green homelab pipeline holds its commits)"; exit 1; }
    printf 'homelab-linux\tpass\n' > "/tmp/pr$P.txt"
  fi
  # macOS is advisory (fork issue 285): GitHub often never hands that job a
  # runner and drops it after ~15 min. Only that case is waived; a macOS job
  # that ran and failed still blocks. The macOS gate is the just check below.
  ML=$(command gh pr checks "$P" -R $R --json name,link,state --jq '.[]|select(.name=="check (macos-latest)" and .state!="SUCCESS")|.link' 2>/dev/null | tail -1)
  if [ -n "$ML" ]; then
    MJ=$(printf '%s' "$ML" | sed -E 's#.*/job/([0-9]+).*#\1#')
    MR=$(command gh api "repos/$R/actions/jobs/$MJ" --jq '.runner_name // ""' 2>/dev/null)
    if [ -z "$MR" ]; then echo "macOS advisory: job $MJ never got a runner (issue 285), waived"; command grep -v '^check (macos-latest)' "/tmp/pr$P.txt" > "/tmp/pr$P.txt.new"; mv "/tmp/pr$P.txt.new" "/tmp/pr$P.txt"; fi
  fi
  # Windows is advisory (ac 2026-11-30, "we are not using windows", herdr-max issue 475): its
  # jobs still run and print, but a Windows fail or cancel never blocks a land.
  # macOS CI is advisory too (ci.yml marks it so): the m4m just check that every land and release runs
  # is the macOS gate. A GitHub macOS job that times out or fails is printed, never blocking (2026-11-30).
  if command grep -q '^check (macos-latest)' "/tmp/pr$P.txt"; then
    command grep '^check (macos-latest)' "/tmp/pr$P.txt" | command grep -v pass | sed 's/^/macOS advisory (m4m just check gates), not blocking: /'
    command grep -v '^check (macos-latest)' "/tmp/pr$P.txt" > "/tmp/pr$P.txt.new"; mv "/tmp/pr$P.txt.new" "/tmp/pr$P.txt"
  fi
  if command grep -qiE '^(check \(windows|Windows ConPTY)' "/tmp/pr$P.txt"; then
    command grep -iE '^(check \(windows|Windows ConPTY)' "/tmp/pr$P.txt" | command grep -v pass | sed 's/^/Windows advisory, not blocking: /'
    command grep -viE '^(check \(windows|Windows ConPTY)' "/tmp/pr$P.txt" > "/tmp/pr$P.txt.new"; mv "/tmp/pr$P.txt.new" "/tmp/pr$P.txt"
  fi
  if command grep -qv pass "/tmp/pr$P.txt"; then echo "NOT-GREEN $P"; exit 1; fi
  [ "$(command gh pr view "$P" -R $R --json headRefOid --jq .headRefOid)" = "$H" ] || { echo "HEAD-MOVED $P"; exit 1; }
  git fetch -q origin
  if git merge-base --is-ancestor master "$H"; then
    git merge --ff-only "$H" | tail -1 || exit 1
  else
    C=$(git rev-list --reverse --cherry-pick --right-only --no-merges "master...$H")
    [ -n "$C" ] && { git cherry-pick $C | tail -1 || { git cherry-pick --abort; echo "PICK-FAILED $P"; exit 1; }; }
  fi
  echo "merged-local $P"
done
"$BIN/trim-target.sh" || true
CAP_GIB=12 "$BIN/trim-target.sh" /Users/ac/_sync/dev/herdr/target.noindex || true
if ! m4m-heavy --repo herdr -- sh -c 'env CARGO_BUILD_JOBS=6 NEXTEST_TEST_THREADS=6 just check; rc=$?; "$HERDR_RELEASE_RUN/trim.sh" >&2; exit $rc' > /tmp/land-check.log 2>&1; then
  echo CHECK-FAILED; command grep -E 'FAIL \[|^error' /tmp/land-check.log | head; exit 1
fi
echo check=0
git push -q origin master && git push -q internal master || { echo PUSH-FAILED; exit 1; }
git log --oneline -1
for P in "${PRS[@]}"; do
  command gh pr view "$P" -R $R --json state --jq .state | command grep -q OPEN &&
    command gh pr close "$P" -R $R -c "Landed on master after all-green CI and a passing just check." >/dev/null 2>&1
done
echo "LANDED ${PRS[*]}"
if [ $BETA = 1 ]; then
  just beta-local > /tmp/land-beta.log 2>&1; echo beta=$?
  command grep -o 'published [^ ]*' /tmp/land-beta.log | tail -1
fi
