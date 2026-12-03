#!/usr/bin/env bash
# Trims the shared herdr cargo target on m4m when it is above the cap. On
# macOS a debug build leaves split-debuginfo object files (*.rcgu.o) in deps/,
# new names each build, never removed; and incremental/ keeps one session dir
# per crate hash, so every branch adds its own. Deletes object files untouched
# for 30 min and incremental dirs untouched for 3 h. Safe beside a running
# build: cargo never reads old object files back, and a dir it uses is fresh.
set -euo pipefail
T=${1:-$HOME/dev/worktrees/herdr/.target-shared}
CAP_GIB=${CAP_GIB:-30}
used=$(du -sk "$T" | awk '{print int($1/1048576)}')
if [ "$used" -le "$CAP_GIB" ]; then echo "trim: $T at ${used} GiB, under ${CAP_GIB}"; exit 0; fi
find "$T"/*/deps -maxdepth 1 -name '*.rcgu.o' -mmin +30 -delete
find "$T"/*/incremental -mindepth 1 -maxdepth 1 -type d -mmin +180 -exec rm -rf {} +
after=$(du -sk "$T" | awk '{print int($1/1048576)}')
echo "trim: $T ${used} -> ${after} GiB"
