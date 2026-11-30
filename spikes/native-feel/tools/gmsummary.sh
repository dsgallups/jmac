#!/bin/bash
# gmsummary.sh <outprefix>: one-screen summary of a gmwatch capture.
p=$1
echo "## gamepolicyd decisions"
grep -E '\[com\.apple\.(gamepolicyd|GamePolicyAgent):(Common|Policy)\]' "$p.gamelog" \
  | grep -E 'Found game|Games added|Grant|Game mode (status is now|enabled|disabled|is now|is on|is off|is paused)|Full screen gaming|Game exited' \
  | grep -vE 'Invalidated assertion' | sed -E 's/^[0-9-]+ ([0-9:.]+) .*\] /\1 /' | cut -c1-230
echo "## notify-state transitions (game_mode, fullscreen_session, front app)"
awk '{gm=$2; fs=$3; fr=$7" "$8" "$9; k=gm" "fs" "fr; if (k!=last) print $1, gm, fs, fr; last=k}' "$p.poll"
