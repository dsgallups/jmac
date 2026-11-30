#!/bin/bash
# Regenerates the CC0 test clips that mfplay.exe plays (see COPYING).
#
#   bash testapps/media/mkclip.sh   (or: make -C testapps clips)
#
# Both clips are synthetic: 320x240 at 30 fps, 2.0 s, four solid colours for
# 0.5 s each (red, green, blue, white; mfplay's default --expect RGBW), with a
# mono 48 kHz 440 Hz sine tone (ffmpeg's `sine` source, amplitude 1/8).
#   clip.mp4  H.264 Main (libx264, keyframe every 15 frames) + AAC-LC 64 kb/s, faststart
#   clip.wmv  WMV8 (wmv2) + WMA2 in ASF
# Output is deterministic for a given ffmpeg/x264 build (-threads 1, bitexact flags).
set -euo pipefail
cd "$(dirname "$0")"
command -v ffmpeg >/dev/null || { echo "ffmpeg not found (brew install ffmpeg)" >&2; exit 2; }

inputs=(
  -f lavfi -i "color=c=0xC82828:s=320x240:r=30:d=0.5"
  -f lavfi -i "color=c=0x28C828:s=320x240:r=30:d=0.5"
  -f lavfi -i "color=c=0x2828C8:s=320x240:r=30:d=0.5"
  -f lavfi -i "color=c=0xDCDCDC:s=320x240:r=30:d=0.5"
  -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=2"
)
graph="[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0,format=yuv420p[v]"
common=(-nostdin -hide_banner -loglevel error -y)
exact=(-map_metadata -1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact)

perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
  ffmpeg "${common[@]}" "${inputs[@]}" -filter_complex "$graph" -map "[v]" -map 4:a \
  -c:v libx264 -profile:v main -preset medium -crf 18 -g 15 -keyint_min 15 -sc_threshold 0 -threads 1 \
  -c:a aac -b:a 64k -ac 1 -movflags +faststart "${exact[@]}" clip.mp4

perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
  ffmpeg "${common[@]}" "${inputs[@]}" -filter_complex "$graph" -map "[v]" -map 4:a \
  -c:v wmv2 -b:v 400k -g 15 -threads 1 -c:a wmav2 -b:a 64k -ac 1 "${exact[@]}" clip.wmv

for f in clip.mp4 clip.wmv; do
  printf '%s %s bytes sha256=%s\n' "$f" "$(stat -f %z "$f")" "$(shasum -a 256 "$f" | cut -d' ' -f1)"
done
