#!/usr/bin/env bash
# Build the Apple-silicon herdr-max on this Mac and publish it as the rolling
# `beta` release: the GitHub prerelease (scripts/beta_publish.sh) and the
# herdr-max formula plus the herdr-beta alias formula in colangelo/homebrew-tap.
# Run by `just release-local` (alias `beta-local`); `just beta` (GitHub, both
# macOS targets) stays the backup. The version is Cargo.toml's: bump it for
# every build (scripts/beta_version.sh).
# https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/235
#
#   scripts/beta_local.sh [REF]     # REF on origin, default master
#
# Environment:
#   BETA_LOCAL_DRY_RUN=1  build and check the binary, publish nothing
#   BETA_LOCAL_STATE      build clone, tap clone and output (default
#                         ~/.local/state/herdr-beta-local); kept between runs
#                         so a rebuild only compiles what changed
#   BETA_LOCAL_LANE       the release-lane lock on m4m (default /tmp/m4m-release.lock when m4m-heavy is on PATH)
#   BETA_LOCAL_JOBS       cargo jobs (default 6)
#   BETA_SIGN_IDENTITY    codesign identity (default the keychain's first
#                         "Apple Development" one)
#   ZIG                   zig 0.16 (default the brew zig@0.16 keg when present)
set -euo pipefail

REF=${1:-master}
REPO=colangelo/herdr-max
TAP=colangelo/homebrew-tap
STATE=${BETA_LOCAL_STATE:-$HOME/.local/state/herdr-beta-local}
LANE=${BETA_LOCAL_LANE:-}
[ -z "$LANE" ] && command -v m4m-heavy >/dev/null 2>&1 && LANE=/tmp/m4m-release.lock
JOBS=${BETA_LOCAL_JOBS:-6}
DRY_RUN=${BETA_LOCAL_DRY_RUN:-}
TARGET=aarch64-apple-darwin
ASSET=herdr-macos-aarch64
SIGN_ID=dev.herdr.beta
SCRIPTS=$(cd "$(dirname "$0")" && pwd)

step() { echo "==> $*"; }
die() {
  echo "error: $*" >&2
  exit 1
}

[ "$(uname -s)-$(uname -m)" = "Darwin-arm64" ] || die "build on an Apple-silicon Mac"
if [ -z "${ZIG:-}" ] && [ -x /opt/homebrew/opt/zig@0.16/bin/zig ]; then
  ZIG=/opt/homebrew/opt/zig@0.16/bin/zig
fi
ZIG=${ZIG:-zig}
case "$("$ZIG" version)" in
  0.16.*) ;;
  *) die "herdr needs zig 0.16; set ZIG (brew install zig@0.16)" ;;
esac

mkdir -p "$STATE"
SRC=$STATE/src
step "1/6 fetch ${REF} from github.com/${REPO}"
if [ ! -d "$SRC/.git" ]; then
  git clone --quiet "https://github.com/${REPO}.git" "$SRC"
fi
git -C "$SRC" fetch --quiet --force origin "+refs/heads/*:refs/remotes/origin/*"
SHA=$(git -C "$SRC" rev-parse --verify "origin/${REF}^{commit}" 2>/dev/null) ||
  die "${REF} is not a branch on github.com/${REPO}; push it first"
# A detached checkout only rewrites the files that changed, so cargo keeps
# everything else built.
git -C "$SRC" checkout --quiet --force --detach "$SHA"
git -C "$SRC" clean -fdq -e target

cd "$SRC"
TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
ids=$(GH_REPO=$REPO "$SCRIPTS/beta_version.sh")
BUILD_ID=$(sed -n 's/^build_id=//p' <<<"$ids")
VERSION=$(sed -n 's/^version=//p' <<<"$ids")
step "2/6 build ${VERSION} at ${SHA:0:8} (${TARGET}, ${JOBS} jobs, waits for the release lane ${LANE:-none})"
started=$(date +%s)
# Builds carry the kv task store the work panel reads (fork issue 265).
# On m4m a publish build takes the release lane, one release at a time and never behind the m4m-heavy slots
# (CONTEXT MACHINES/m4m.md; house rule small-change-to-prod-in-10-minutes). Always -k, or lockf deletes the file
# at exit and the lock splits. Elsewhere, plain nice.
if [ -n "$LANE" ]; then RUNNER=(lockf -k "$LANE" nice -n 15); else RUNNER=(nice -n 15); fi
"${RUNNER[@]}" env \
  CARGO_BUILD_JOBS="$JOBS" CARGO_INCREMENTAL=0 ZIG="$ZIG" \
  LIBGHOSTTY_VT_OPTIMIZE=ReleaseFast LIBGHOSTTY_VT_SIMD=true \
  HERDR_BUILD_CHANNEL=max HERDR_BUILD_ID="$BUILD_ID" \
  timeout 2400 rustup run "$TOOLCHAIN" cargo build --release --locked --features tasks-kv --target "$TARGET"
step "built in $(($(date +%s) - started)) s"

step "3/6 sign and check the binary"
mkdir -p "$STATE/out"
BIN=$STATE/out/$ASSET
cp "target/${TARGET}/release/herdr" "$BIN"
# One identifier and a real certificate keep the code identity the same from
# build to build, so a macOS privacy (TCC) answer for the beta survives (the identifier stays dev.herdr.beta through the herdr-max rename) an
# upgrade; an ad-hoc binary is a new app to TCC every build
# (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/236).
IDENTITY=${BETA_SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -n 's/.*"\(Apple Development: .*\)"$/\1/p' | head -1)}
[ -n "$IDENTITY" ] || die "no Apple Development signing identity in the keychain; set BETA_SIGN_IDENTITY"
codesign --force --sign "$IDENTITY" --identifier "$SIGN_ID" --timestamp=none "$BIN"
requirement=$(codesign -d -r- "$BIN" 2>&1)
case "$requirement" in
  *"identifier \"${SIGN_ID}\" and anchor apple generic"*) ;;
  *) die "unexpected signature: ${requirement}" ;;
esac
got=$("$BIN" --version)
want="herdr-max ${VERSION} (build ${BUILD_ID})"
[ "$got" = "$want" ] || die "the binary says '${got}', expected '${want}'"
SHA256=$(shasum -a 256 "$BIN" | cut -d' ' -f1)
echo "$got  sha256 ${SHA256}"

if [ -n "$DRY_RUN" ]; then
  step "dry run: nothing published (${BIN})"
  exit 0
fi

# The commit the beta pointed at before this one, for the ask-to-live telemetry below.
PREV_SHA=$(git ls-remote "https://github.com/${REPO}.git" refs/tags/beta 2>/dev/null | cut -f1)

step "4/6 publish the beta prerelease"
BETA_NOTES="herdr-max \`${VERSION}\` (build \`${BUILD_ID}\`) from \`${REF}\`, built on $(hostname -s) (Apple silicon only)."$'\n\n'"Install: \`brew install colangelo/tap/herdr-max\`"$'\n'"Upgrade: \`brew update && brew upgrade herdr-max\`"
GH_TOKEN=$(gh auth token) GITHUB_REPOSITORY=$REPO GITHUB_RUN_ID="local-$(date +%s)" \
  BETA_VERSION=$VERSION BUILD_ID=$BUILD_ID TARGET_SHA=$SHA SOURCE_REF=$REF BETA_NOTES=$BETA_NOTES \
  "$SCRIPTS/beta_publish.sh" "$BIN"

step "5/6 update Formula/herdr-max.rb and the herdr-beta and herdr alias formulas in ${TAP}"
TAPDIR=$STATE/tap
if [ ! -d "$TAPDIR/.git" ]; then
  git clone --quiet "https://github.com/${TAP}.git" "$TAPDIR"
fi
git -C "$TAPDIR" fetch --quiet origin
git -C "$TAPDIR" checkout --quiet --force -B main origin/main
"$SCRIPTS/beta_formula.sh" "$VERSION" "$SHA256" >"$TAPDIR/Formula/herdr-max.rb"
"$SCRIPTS/beta_formula.sh" --alias "$VERSION" "$SHA256" >"$TAPDIR/Formula/herdr-beta.rb"
"$SCRIPTS/beta_formula.sh" --alias=herdr "$VERSION" "$SHA256" >"$TAPDIR/Formula/herdr.rb"
git -C "$TAPDIR" add Formula/herdr-max.rb Formula/herdr-beta.rb Formula/herdr.rb
if git -C "$TAPDIR" diff --staged --quiet; then
  echo "formula already at ${VERSION}"
else
  git -C "$TAPDIR" commit --quiet -m "Update herdr-max, herdr-beta and herdr to ${VERSION}"
  git -C "$TAPDIR" push --quiet origin main
fi

step "6/6 published ${VERSION}"
# Ask-to-live telemetry (ac/team-of-agents#16): the commits in this beta count as live
# once it is published; both Macs install it right after. Optional and never fatal.
TELEMETRY="$HOME/_sync/dev/monitoring/tools/turn-telemetry"
if [ -n "$PREV_SHA" ] && [ "$PREV_SHA" != "$SHA" ] && [ -d "$TELEMETRY" ]; then
  uv run --no-project --directory "$TELEMETRY" python -B -m turn_telemetry proof-from-range \
    --repo AC-forks/herdr-max --from "$PREV_SHA" --to "$SHA" --stage live --path "$SRC" \
    || echo "telemetry: proof-from-range failed (the beta is published)" >&2
fi
echo "install: brew update && just brew-upgrade herdr-max (m4m and mbm5 together)"
echo "Linux binaries for herdr machines: just beta-linux"
