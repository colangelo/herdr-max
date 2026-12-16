#!/usr/bin/env bash
# targeted-filter.sh <base> [<head>]: prints the nextest filter for the tests that cover the files changed
# between <base> and <head> (default HEAD), for the fast release path (fork issue 487). A src/ file maps to
# its module's first two segments (src/client/shell/display_panes.rs -> test(/^client::shell::/)), a tests/
# file to its test binary. Prints "all()" when a change can reach everything (Cargo.toml, Cargo.lock,
# build.rs, src/main.rs, src/lib.rs, crates/, vendor/), and "none" when no Rust code changed.
# Any src/ change also runs the tests/architecture_* binaries: they scan the whole src tree (which file may
# name which layer), so no module filter reaches them (0.17.5 went red on one, fork issue 514).
set -euo pipefail
base=$1; head=${2:-HEAD}
parts=()
all=0
while IFS= read -r f; do
  case "$f" in
    Cargo.toml|Cargo.lock|build.rs|rust-toolchain.toml|src/main.rs|src/lib.rs|crates/*|vendor/*|.config/nextest.toml) all=1 ;;
    src/*.rs)
      parts+=("binary(/^architecture_/)")
      m=${f#src/}; m=${m%.rs}; m=${m%/mod}
      IFS=/ read -r -a seg <<< "$m"
      if [ "${#seg[@]}" -ge 2 ]; then p="${seg[0]}::${seg[1]}"; else p="${seg[0]}"; fi
      parts+=("test(/^${p}::/)") ;;
    src/*) parts+=("binary(/^architecture_/)")
      parts+=("test(/^$(dirname "${f#src/}" | cut -d/ -f1)::/)") ;;
    tests/*.rs)
      b=$(basename "${f#tests/}" .rs)
      if [ "$(dirname "$f")" = tests ]; then parts+=("binary(${b})"); else all=1; fi ;;
    tests/*) all=1 ;;
  esac
done < <(git diff --name-only "$base" "$head")
if [ $all = 1 ]; then echo "all()"; exit 0; fi
if [ ${#parts[@]} -eq 0 ]; then echo "none"; exit 0; fi
printf '%s\n' "${parts[@]}" | sort -u | paste -sd'|' - | sed 's/|/ | /g'
