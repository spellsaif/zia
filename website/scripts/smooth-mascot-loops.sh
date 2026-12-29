#!/usr/bin/env bash
# Retimes 12-frame mascot GIFs into a continuous, transparency-preserving 60 fps
# motion-compensated WebP loop. Repeated source cycles preserve the loop seam.
set -euo pipefail
cd "$(dirname "$0")/../dist"
render() {
 input="$1"; output="${input%.gif}.webp"
 ffmpeg -hide_banner -loglevel error -threads 2 -filter_complex_threads 2 -stream_loop 2 -ignore_loop 1 -i "$input" \
  -filter_complex '[0:v]fps=50/9,format=rgba,split[c][g];[g]drawbox=x=0:y=0:w=iw:h=ih:color=0x00ff00@1:t=fill:replace=1[g2];[g2][c]overlay=shortest=1:format=rgb,format=yuv444p,minterpolate=fps=60:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1,trim=start=2.16:end=4.32,setpts=PTS-STARTPTS,format=rgba,colorkey=0x00ff00:0.18:0.11,despill=type=green:mix=0.65:expand=0.15,format=yuva420p[out]' \
  -map '[out]' -c:v libwebp_anim -lossless 0 -quality 85 -compression_level 5 -loop 1 -y "$output"
  case "$input" in *welcome*|*install*) beat=440;; *coding*) beat=200;; *) beat=320;; esac
  node ../scripts/rest-beat.cjs "$output" "$beat"
 printf '%s: %s frames\n' "$output" "$(identify "$output" | wc -l)"
}
export -f render
printf '%s\0' mascot/welcome.gif mascot/benchmark.gif mascot/engine.gif mascot/install.gif mascot/docs.gif zia-coding.gif | xargs -0 -n1 -P3 bash -c 'render "$1"' _
