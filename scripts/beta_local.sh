#!/usr/bin/env bash
# Build herdr-max for both kinds of Mac on this one and publish it as the rolling
# `beta` release: the GitHub prerelease (scripts/beta_publish.sh) and the
# herdr-max formula plus the herdr-beta alias formula in colangelo/homebrew-tap.
# Run by `just release-local` (alias `beta-local`); `just beta` (GitHub, both
# macOS targets) stays the backup. The version is Cargo.toml's: bump it for
# every build (scripts/beta_version.sh).
# (fork issue 235)
#
#   scripts/beta_local.sh [REF]     # REF on the source repo, default master
#
# The source can be a private repo whose public copy is a filtered export (fork issue 518): then the build is
# of the private commit S, and the `beta` tag on GitHub points at the public commit whose message names S.
#
# Environment (also read from $BETA_LOCAL_STATE/env when that file exists, for this Mac's private defaults):
#   BETA_LOCAL_SOURCE     git URL to build from (default https://github.com/colangelo/herdr-max.git)
#   BETA_LOCAL_DRY_RUN=1  build and check the binary, publish nothing
#   BETA_LOCAL_STATE      build clone, tap clone and output (default
#                         ~/.local/state/herdr-beta-local); kept between runs
#                         so a rebuild only compiles what changed
#   BETA_LOCAL_LANE       a lockf file that serializes release builds on this Mac (default none)
#   BETA_LOCAL_TELEMETRY  directory of a turn-telemetry tool to tell about the commits a beta made live,
#                         with BETA_LOCAL_TELEMETRY_REPO as its repo name (default none: no telemetry)
#   BETA_LOCAL_JOBS       cargo jobs (default 6)
#   BETA_SIGN_IDENTITY    codesign identity (default the keychain's first
#                         "Apple Development" one)
#   ZIG                   zig 0.16 (default the brew zig@0.16 keg when present)
set -euo pipefail

REF=${1:-master}
REPO=colangelo/herdr-max
TAP=colangelo/homebrew-tap
STATE=${BETA_LOCAL_STATE:-$HOME/.local/state/herdr-beta-local}
# shellcheck disable=SC1091
[ -f "$STATE/env" ] && . "$STATE/env"
PUBLIC_URL=https://github.com/${REPO}.git
SOURCE=${BETA_LOCAL_SOURCE:-$PUBLIC_URL}
LANE=${BETA_LOCAL_LANE:-}
JOBS=${BETA_LOCAL_JOBS:-6}
DRY_RUN=${BETA_LOCAL_DRY_RUN:-}
# Two files, not one universal file: the updater and the remote installer pick their asset by architecture
# (fork issue 594).
ARCHS=(aarch64 x86_64)
# The oldest macOS a binary may ask for; an Intel Mac stops at 26.
MAX_MINOS=26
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
step "1/6 fetch ${REF}"
if [ ! -d "$SRC/.git" ]; then
  git clone --quiet "$SOURCE" "$SRC"
fi
git -C "$SRC" remote set-url origin "$SOURCE"
git -C "$SRC" fetch --quiet --force --prune origin "+refs/heads/*:refs/remotes/origin/*"
SHA=$(git -C "$SRC" rev-parse --verify "origin/${REF}^{commit}" 2>/dev/null) ||
  die "${REF} is not a branch on the source repo; push it first"
# The commit GitHub shows for this build: the build itself, or the export commit whose message names it.
if [ "$SOURCE" = "$PUBLIC_URL" ]; then
  PUBLIC_SHA=$SHA
else
  git -C "$SRC" fetch --quiet --force "$PUBLIC_URL" "+refs/heads/master:refs/remotes/public/master"
  PUBLIC_SHA=$(git -C "$SRC" log -1 --format=%H --fixed-strings --grep="(internal ${SHA:0:8})" public/master)
  [ -n "$PUBLIC_SHA" ] || die "no commit on github.com/${REPO} master names ${SHA:0:8}; export it first"
fi
# A detached checkout only rewrites the files that changed, so cargo keeps
# everything else built.
git -C "$SRC" checkout --quiet --force --detach "$SHA"
git -C "$SRC" clean -fdq -e target

cd "$SRC"
TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
ids=$(GH_REPO=$REPO "$SCRIPTS/beta_version.sh")
BUILD_ID=$(sed -n 's/^build_id=//p' <<<"$ids")
VERSION=$(sed -n 's/^version=//p' <<<"$ids")
TARGETS=()
for arch in "${ARCHS[@]}"; do TARGETS+=(--target "${arch}-apple-darwin"); done
rustup --quiet target add --toolchain "$TOOLCHAIN" "${ARCHS[@]/%/-apple-darwin}" ||
  die "toolchain ${TOOLCHAIN} has no standard library for ${ARCHS[*]}"
step "2/6 build ${VERSION} at ${SHA:0:8} (${ARCHS[*]}, ${JOBS} jobs, waits for the release lane ${LANE:-none})"
started=$(date +%s)
# Builds carry the kv task store the work panel reads (fork issue 265).
# With a release lane (BETA_LOCAL_LANE), a publish build takes it: one release at a time on this Mac. Always -k,
# or lockf deletes the file at exit and the lock splits. Without one, plain nice.
if [ -n "$LANE" ]; then RUNNER=(lockf -k "$LANE" nice -n 15); else RUNNER=(nice -n 15); fi
# Panic messages carry source paths: give them neutral prefixes, so no public binary names this account's home
# (fork issue 602). Of the prefixes that match, rustc uses the last one.
REMAP="--remap-path-prefix=$HOME=/build --remap-path-prefix=$HOME/.rustup/toolchains=/rust"
REMAP+=" --remap-path-prefix=$HOME/.cargo/registry/src=/cargo"
"${RUNNER[@]}" env RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$REMAP" \
  CARGO_BUILD_JOBS="$JOBS" CARGO_INCREMENTAL=0 ZIG="$ZIG" \
  LIBGHOSTTY_VT_OPTIMIZE=ReleaseFast LIBGHOSTTY_VT_SIMD=true \
  HERDR_BUILD_CHANNEL=max HERDR_BUILD_ID="$BUILD_ID" \
  timeout 2400 rustup run "$TOOLCHAIN" cargo build --release --locked --features tasks-kv "${TARGETS[@]}"
step "built in $(($(date +%s) - started)) s"

step "3/6 sign and check the binaries"
mkdir -p "$STATE/out"
# One identifier and a real certificate keep the code identity the same from
# build to build, so a macOS privacy (TCC) answer for the beta survives (the identifier stays dev.herdr.beta through the herdr-max rename) an
# upgrade; an ad-hoc binary is a new app to TCC every build
# (fork issue 236).
IDENTITY=${BETA_SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -n 's/.*"\(Apple Development: .*\)"$/\1/p' | head -1)}
[ -n "$IDENTITY" ] || die "no Apple Development signing identity in the keychain; set BETA_SIGN_IDENTITY"
want="herdr-max ${VERSION} (build ${BUILD_ID})"
BINS=()
SHAS=()
for arch in "${ARCHS[@]}"; do
  BIN=$STATE/out/herdr-macos-$arch
  cp "target/${arch}-apple-darwin/release/herdr" "$BIN"
  codesign --force --sign "$IDENTITY" --identifier "$SIGN_ID" --timestamp=none "$BIN"
  requirement=$(codesign -d -r- "$BIN" 2>&1)
  case "$requirement" in
    *"identifier \"${SIGN_ID}\" and anchor apple generic"*) ;;
    *) die "unexpected signature: ${requirement}" ;;
  esac
  minos=$(vtool -show-build "$BIN" | awk '$1 == "minos" || $1 == "version" { print int($2); exit }')
  [ -n "$minos" ] && [ "$minos" -le "$MAX_MINOS" ] || die "${arch} asks for macOS ${minos:-unknown}, over ${MAX_MINOS}"
  # The Intel one runs here through Rosetta. Without it only the version text is checked.
  if [ "$arch" = x86_64 ] && ! arch -x86_64 /usr/bin/true 2>/dev/null; then
    grep -aqF "$BUILD_ID" "$BIN" || die "the ${arch} binary does not carry build ${BUILD_ID}"
    echo "warning: no Rosetta here, the ${arch} binary was not run" >&2
  else
    got=$("$BIN" --version)
    [ "$got" = "$want" ] || die "the ${arch} binary says '${got}', expected '${want}'"
  fi
  ! grep -aqF "$HOME/" "$BIN" || die "the ${arch} binary names $HOME"
  BINS+=("$BIN")
  SHAS+=("$(shasum -a 256 "$BIN" | cut -d' ' -f1)")
  echo "$want  ${arch}  macOS ${minos}+  sha256 ${SHAS[${#SHAS[@]}-1]}"
done

if [ -n "$DRY_RUN" ]; then
  step "dry run: nothing published (${BINS[*]})"
  exit 0
fi

# The build the beta was before this one, for the ask-to-live telemetry below: the source's `beta` tag.
PREV_SHA=$(git ls-remote "$SOURCE" refs/tags/beta 2>/dev/null | cut -f1)

step "4/6 publish the beta prerelease"
BETA_NOTES="herdr-max \`${VERSION}\` (build \`${BUILD_ID}\`) from \`${REF}\` for macOS, Apple silicon and Intel."$'\n\n'"Install: \`brew install colangelo/tap/herdr-max\`"$'\n'"Upgrade: \`brew update && brew upgrade herdr-max\`"
GH_TOKEN=$(gh auth token) GITHUB_REPOSITORY=$REPO GITHUB_RUN_ID="local-$(date +%s)" \
  BETA_VERSION=$VERSION BUILD_ID=$BUILD_ID TARGET_SHA=$PUBLIC_SHA SOURCE_REF=$REF BETA_NOTES=$BETA_NOTES \
  "$SCRIPTS/beta_publish.sh" "${BINS[@]}"

if [ "$SOURCE" != "$PUBLIC_URL" ]; then
  git -C "$SRC" push --quiet --force origin "${SHA}:refs/tags/beta" ||
    echo "warning: could not move the source's beta tag (telemetry reads it)" >&2
fi

step "5/6 update Formula/herdr-max.rb and the herdr-beta and herdr alias formulas in ${TAP}"
TAPDIR=$STATE/tap
if [ ! -d "$TAPDIR/.git" ]; then
  git clone --quiet "https://github.com/${TAP}.git" "$TAPDIR"
fi
git -C "$TAPDIR" fetch --quiet origin
git -C "$TAPDIR" checkout --quiet --force -B main origin/main
"$SCRIPTS/beta_formula.sh" "$VERSION" "${SHAS[@]}" >"$TAPDIR/Formula/herdr-max.rb"
"$SCRIPTS/beta_formula.sh" --alias "$VERSION" "${SHAS[@]}" >"$TAPDIR/Formula/herdr-beta.rb"
"$SCRIPTS/beta_formula.sh" --alias=herdr "$VERSION" "${SHAS[@]}" >"$TAPDIR/Formula/herdr.rb"
git -C "$TAPDIR" add Formula/herdr-max.rb Formula/herdr-beta.rb Formula/herdr.rb
if git -C "$TAPDIR" diff --staged --quiet; then
  echo "formula already at ${VERSION}"
else
  git -C "$TAPDIR" commit --quiet -m "Update herdr-max, herdr-beta and herdr to ${VERSION}"
  git -C "$TAPDIR" push --quiet origin main
fi

step "6/6 published ${VERSION}"
# Ask-to-live telemetry: the commits in this beta count as live
# once it is published; both Macs install it right after. Optional and never fatal.
TELEMETRY=${BETA_LOCAL_TELEMETRY:-}
if [ -n "$PREV_SHA" ] && [ "$PREV_SHA" != "$SHA" ] && [ -n "$TELEMETRY" ] && [ -d "$TELEMETRY" ] &&
  [ -n "${BETA_LOCAL_TELEMETRY_REPO:-}" ]; then
  uv run --no-project --directory "$TELEMETRY" python -B -m turn_telemetry proof-from-range \
    --repo "$BETA_LOCAL_TELEMETRY_REPO" --from "$PREV_SHA" --to "$SHA" --stage live --path "$SRC" \
    || echo "telemetry: proof-from-range failed (the beta is published)" >&2
fi
echo "install: brew update && just brew-upgrade herdr-max"
echo "Linux binaries for herdr machines: just beta-linux"
