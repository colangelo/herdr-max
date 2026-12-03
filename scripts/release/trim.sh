#!/bin/sh
# Trim herdr build caches (manager-lab 2026-12-01: target.noindex grew +28 GiB in 4 h between releases).
# Run in an m4m-heavy slot (macos-setup #137). Slots do not exclude each other, so a target over 15 GiB is cleaned
# whole only while no rustc runs anywhere (another slot may be building in it); target is a symlink to target.noindex.
for t in /Users/ac/_sync/dev/herdr/target.noindex /Users/ac/dev/worktrees/herdr/.target-shared /Users/ac/.local/state/woodpecker-herdr/target; do
  [ -d "$t" ] || continue
  # Incremental session dirs older than 3 h go; fresh ones stay so the next fast release compiles warm (#487).
  find "$t" -maxdepth 2 -type d -name incremental -prune -exec sh -c 'find "$1" -mindepth 1 -maxdepth 1 -mmin +180 -exec rm -rf {} +' _ {} \; 2>/dev/null
  kb=$(du -sk "$t" 2>/dev/null | cut -f1)
  if [ "${kb:-0}" -gt 15728640 ] && ! pgrep -x rustc >/dev/null; then cargo clean --target-dir "$t" >/dev/null 2>&1; mkdir -p "$t"; fi
done
# A worktree's own target/ (a builder or a Claude subagent that did not use .target-shared) is deleted once it has
# not been written for 2 hours: builds belong in .target-shared, which is capped above (manager-lab 2026-12-02:
# an 11 GiB subagent target inside the synced tree).
for t in /Users/ac/dev/worktrees/herdr/*/target /Users/ac/_sync/dev/herdr/.claude/worktrees/*/target; do
  [ -d "$t" ] && [ ! -L "$t" ] || continue
  [ -n "$(find "$t" -maxdepth 3 -mmin -120 -print -quit 2>/dev/null)" ] && continue
  rm -rf "$t"
done
# Private script copies of finished release runs (release.sh, land.sh) go after a day.
find "$HOME/.local/state/herdr-land" -maxdepth 1 -type d -name 'run.*' -mmin +1440 -exec rm -rf {} + 2>/dev/null
df -h /System/Volumes/Data | tail -1 | awk '{print "TRIMMED free="$4}'
