#!/bin/bash
# gmwatch.sh <outprefix> <seconds>
# Samples Game Mode state while a test runs:
#   <outprefix>.gamelog  unified log of gamepolicyd / GamePolicyAgent (debug level)
#   <outprefix>.poll     every 0.5 s: notify state of the Game Mode keys + frontmost app (lsappinfo)
#   <outprefix>.displays connected displays at start
#   <outprefix>.windows  winsnap once a spike window is on screen (else at $SNAP_MAX s): display modes, menu-bar windows, spike windows (layer, bounds)
#   <outprefix>.apps     lsappinfo entries of this spike's processes at the same moment (Dock / Cmd-Tab identity)
. "$(dirname "$0")/../env.sh"
out=$1 secs=${2:-15}
log stream --level debug --style compact \
  --predicate 'process == "gamepolicyd" OR process == "GamePolicyAgent" OR subsystem BEGINSWITH[c] "com.apple.gamepolicy"' \
  > "$out.gamelog" 2>&1 &
lp=$!
keys="com.apple.system.game_mode_status_changed com.apple.system.fullscreen_gaming_session_changed com.apple.system.gaming_session_changed com.apple.system.active_games_changed com.apple.system.performance_gaming_mode_changed"
: > "$out.poll"
( system_profiler SPDisplaysDataType 2>/dev/null | sed -n '/Displays:/,$p' | grep -E ':$|Resolution|UI Looks|Main Display' > "$out.displays" ) &
( # snapshot as soon as a spike window is on screen (polled every 0.5 s, up to SNAP_MAX s), else at SNAP_MAX
    for ((j = 0; j < ${SNAP_MAX:-14} * 2; j++)); do
      sleep 0.5
      "$SPK/winsnap" spike-native-feel > "$out.windows" 2>&1
      grep -q 'exe=/' "$out.windows" && { sleep "${SNAP_DELAY:-1}"; break; }
    done
    echo "# snapshot at $(date +%T)" > "$out.apps"
    lsappinfo list 2>&1 | awk '/^ *[0-9]+\) "/{if (e ~ /spike-native-feel/) print e; e=""} {e=e $0 "\n"} END{if (e ~ /spike-native-feel/) print e}' >> "$out.apps"
    ps -axo pid,ppid,comm | grep -E 'spike-native-feel|nf-stub|GameCtl|d3d11tri|inputtest' | grep -v grep >> "$out.apps"
    "$SPK/winsnap" spike-native-feel > "$out.windows" 2>&1
) &
n=$((secs * 2))
for ((i = 0; i < n; i++)); do
  line="t=$(perl -MTime::HiRes=time -MPOSIX=strftime -e 'my $t=time; printf "%s.%03d", strftime("%H:%M:%S",localtime $t), ($t-int $t)*1000')"
  for k in $keys; do line+=" ${k#com.apple.system.}=$(notifyutil -g "$k" | awk '{print $2}')"; done
  asn=$(lsappinfo front)
  line+=" front=$(lsappinfo info -only name "$asn" | sed -E 's/.*"="?([^"]*)"?/\1/') bid=$(lsappinfo info -only bundleid "$asn" | sed -E 's/.*"="?([^"]*)"?/\1/') pid=$(lsappinfo info -only pid "$asn" | sed -E 's/.*=//')"
  echo "$line" >> "$out.poll"
  sleep 0.5
done
kill $lp 2>/dev/null
