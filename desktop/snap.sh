#!/usr/bin/env bash
# Fast headless snapshot loop for visual inspection of helilog-desktop.
#
# Renders the app offscreen (no window, no display server) with the real
# renderer and prints a PNG an agent can read. `--realtime --at N` gives the
# background HTTP fetches wall-clock time to land, so snapshots show data
# instead of the loading state.
#
#   ./snap.sh                          # /tmp/opencode/helilog/desktop.png at t=2.5s
#   OUT=flights.png AT=5 ./snap.sh     # different output / capture time
#   ./snap.sh --theme light --tree /tmp/opencode/helilog/tree.json
#   # any extra rune tooling flag is passed through: --settle, --script, --video ...
#
# Env overrides: OUT, AT, SIZE, SCALE, THEME
set -euo pipefail
cd "$(dirname "$0")"

cargo build -q

OUT="${OUT:-/tmp/opencode/helilog/desktop.png}"
AT="${AT:-2.5}"
SIZE="${SIZE:-1180x760}"
SCALE="${SCALE:-2}"
THEME="${THEME:-}"

mkdir -p "$(dirname "$OUT")"

exec ./target/debug/helilog-desktop \
  --snap "$OUT" \
  --realtime \
  --at "$AT" \
  --size "$SIZE" \
  --scale "$SCALE" \
  ${THEME:+--theme "$THEME"} \
  "$@"