#!/bin/bash
# Summarise Metal HUD per-frame log lines (MTL_HUD_LOG_ENABLED=1) from a .hud/.err file.
# Each "metal-HUD:" line is: <cumulative frame #>,<a>,<b>, then 4 values per frame;
# value 1 of each group is the frame interval (ms), value 2 the GPU time (ms).
# Prints: hud_frames hud_avg_ms hud_p50_ms hud_p99_ms hud_gpu_avg_ms (first 10 frames skipped).
#   hudstats.sh <file>
f=$1
grep -a 'metal-HUD: ' "$f" 2>/dev/null | sed 's/.*metal-HUD: //' | awk -F, '
{ for (i = 4; i + 1 <= NF; i += 4) { n++; if (n > 10) { iv[++m] = $i; g += $(i+1) } } }
END {
  if (m == 0) { print "hud_frames=0"; exit }
  # insertion sort is fine for a few thousand frames
  for (i = 2; i <= m; i++) { v = iv[i]; j = i - 1; while (j > 0 && iv[j] > v) { iv[j+1] = iv[j]; j-- } iv[j+1] = v }
  s = 0; for (i = 1; i <= m; i++) s += iv[i]
  p50 = iv[int(m * 0.50) > 0 ? int(m * 0.50) : 1]; p99 = iv[int(m * 0.99) > 0 ? int(m * 0.99) : 1]
  printf "hud_frames=%d hud_avg_ms=%.2f hud_p50_ms=%.2f hud_p99_ms=%.2f hud_gpu_avg_ms=%.3f\n", m, s / m, p50, p99, g / m
}'
