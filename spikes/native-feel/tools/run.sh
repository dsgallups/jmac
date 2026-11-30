#!/bin/bash
# run.sh <tag> <watch-seconds> <command...>
# Takes the GUI lock (LOCK=0 skips it), starts gmwatch, runs the command under a hard timeout
# (HARD_TIMEOUT, default 60 s), waits for gmwatch, releases the lock, then sweep.sh (wineserver -k +
# leftover kill) and prints the summary. Results land in spikes/native-feel/results/<tag>.*
. "$(dirname "$0")/../env.sh"
tag=$1 secs=$2; shift 2
[ "${LOCK:-1}" = 1 ] && gui_lock && echo "[run.sh] lock acquired $(date +%T) tag=$tag"
bash "$NF/tools/gmwatch.sh" "$RES/$tag" "$secs" &
w=$!
sleep 1
perl -e 'alarm shift; exec @ARGV' "${HARD_TIMEOUT:-60}" "$@" > "$RES/$tag.out" 2>&1
echo "[run.sh] command exit=$? $(date +%T)"
wait $w
[ "${LOCK:-1}" = 1 ] && gui_unlock && echo "[run.sh] lock released $(date +%T)"
bash "$NF/tools/sweep.sh"
bash "$NF/tools/gmsummary.sh" "$RES/$tag"
