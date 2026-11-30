#!/bin/bash
# sweep.sh: stop this spike's wineserver, then kill any process left in the spike prefix or bundles.
# Matches wine processes by their WINEPREFIX env (ps -E) and spike binaries by path; never the caller.
. "$(dirname "$0")/../env.sh"
"$WINESERVER_BIN" -k 2>/dev/null
sleep 1
left=$(ps -axwwE -o pid=,command= | grep -F "WINEPREFIX=$WINEPREFIX" \
  | grep -E '^ *[0-9]+ (C:\\|[^ ]*/(wine|wine64|wineserver|nf-stub|GameCtl)( |$))' | awk '{print $1}')
left="$left $(ps -axo pid=,comm= | grep -E 'spike-native-feel/(apps/|cx-gptk)' | awk '{print $1}')"
for p in $left; do
  [ "$p" = "$$" ] || [ "$p" = "$PPID" ] && continue
  echo "[sweep] killing leftover pid $p: $(ps -o command= -p "$p" | cut -c1-120)"
  kill -9 "$p" 2>/dev/null
done
true
