#!/usr/bin/env bash
# Regenerate transparent 60 FPS loops from original GIF keyframes. Pose-preserving
# temporal interpolation avoids double eyes, broken prop outlines and green spill.
set -euo pipefail
cd "$(dirname "$0")/../dist"
render() {
  input="$1"; output="${input%.gif}.webp"
  node ../scripts/clean-mascot-motion.cjs "$input" "$output"
  case "$input" in *welcome*|*install*) beat=240;; *coding*) beat=120;; *) beat=160;; esac
  node ../scripts/rest-beat.cjs "$output" "$beat" 2200
}
export -f render
printf '%s\0' mascot/welcome.gif mascot/benchmark.gif mascot/engine.gif mascot/install.gif mascot/docs.gif zia-coding.gif | xargs -0 -n1 -P3 bash -c 'render "$1"' _
