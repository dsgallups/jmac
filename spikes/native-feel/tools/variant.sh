#!/bin/bash
# variant.sh <Variant> <tag> [open|openbg|direct|loader|patched]
#   open     open -W -n $APPS/NF-<Variant>.app (LaunchServices)
#   openbg   open -g -W -n (LaunchServices, launched without activation: does not steal focus)
#   direct   run Contents/MacOS/nf-stub from this shell (no LaunchServices launch)
#   loader   run the bundle's Contents/MacOS/wine directly with $GAME_ARGS (what a launcher that
#            spawns a per-game shim's embedded loader would do); needs an Embed* variant
#   wine     run ${WINE_EXE:-$WINE} directly with $GAME_ARGS (+ $EXTRA_ENV), no bundle
#   patched  run $SPK/cx-gptk-patched/bin/wine directly with $GAME_ARGS (doc 06 option A from a launcher)
# QUIT=1 runs quitapp: once the app is up, sends the standard quit request (NSRunningApplication.terminate,
#   = Dock > Quit / Cmd-Q) and logs how long the process takes to exit.
# TERM_AT=N sends SIGTERM to the app's pid (by bundle ID) N s after launch and logs when it is gone.
# KICK=1 re-activates at +5 s and +8 s with `open -b <bundle id>` (what a Dock click does). Default 0.
# KICK=2 does the same as soon as the app is registered, and only if it is running (no new instance).
# HARD_TIMEOUT (default 60) bounds the whole command; run.sh then runs sweep.sh.
. "$(dirname "$0")/../env.sh"
v=$1 tag=$2 how=${3:-open}
app="$APPS/NF-$v.app"
GAME_ARGS=${GAME_ARGS:-"d3d11tri.exe --frames 300"}
log="$SPK/logs/NF-$v.log"
: > "$log"
bid=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null)
kick() {
  if [ "${KICK:-0}" = 1 ]; then echo "sleep ${KICK_AT:-5}; open -b '$bid'; sleep 3; open -b '$bid';"; fi
  # KICK=2: activate as soon as LaunchServices lists a running app with this bundle ID (never launches a new one)
  if [ "${KICK:-0}" = 2 ]; then echo "for i in \$(seq 1 75); do lsappinfo find bundleid='$bid' | grep -q ASN && break; sleep 0.2; done; if lsappinfo find bundleid='$bid' | grep -q ASN; then sleep 0.4; open -b '$bid'; sleep 1; lsappinfo find bundleid='$bid' | grep -q ASN && open -b '$bid'; fi;"; fi
  if [ "${TERM_AT:-0}" != 0 ]; then echo "sleep $TERM_AT; for p in \$(lsappinfo info -only pid \$(lsappinfo find bundleid='$bid') | sed -E 's/.*=//'); do echo \"[term] SIGTERM pid \$p at \$(date +%s.%N)\" >> '$log'; kill -TERM \$p; done; t0=\$(date +%s); while lsappinfo find bundleid='$bid' | grep -q ASN; do sleep 0.1; done; echo \"[term] app gone after \$((\$(date +%s)-t0)) s\" >> '$log';"; fi
  if [ "${QUIT:-0}" = 1 ]; then echo "'$SPK/quitapp' '$bid' 20 >> '$log' 2>&1;"; fi
}
gameenv() { echo "cd '$TESTAPPS' && env WINEPREFIX='$WINEPREFIX' WINEDEBUG=-all WINEDLLOVERRIDES='$WINEDLLOVERRIDES' WINEMSYNC=1 ${EXTRA_ENV:-}"; }
case $how in
  direct)  cmd="'$app/Contents/MacOS/nf-stub' & $(kick) wait" ;;
  loader)  cmd="$(gameenv) '$app/Contents/MacOS/wine' $GAME_ARGS >> '$log' 2>&1 & $(kick) wait" ;;
  wine)    cmd="$(gameenv) '${WINE_EXE:-$WINE}' $GAME_ARGS >> '$log' 2>&1 & $(kick) wait" ;;
  patched) cmd="$(gameenv) '$SPK/cx-gptk-patched/bin/wine' $GAME_ARGS >> '$log' 2>&1 & $(kick) wait" ;;
  openbg)  cmd="open -g -W -n '$app' & $(kick) wait" ;;
  *)       cmd="open -W -n '$app' & $(kick) wait" ;;
esac
echo "[variant.sh] $how: $cmd" | cut -c1-400
bash "$NF/tools/run.sh" "$tag" "${WATCH:-18}" bash -c "$cmd"
cp "$log" "$RES/$tag.gamelog.stub" 2>/dev/null
echo "## stub + game output"
grep -E '\\[term\\]|quitapp|nf-stub|desktop=|window_client|dpi=|Setting display|^resolution|avg_ms|p50_ms|p99_ms|max_ms|^fps|^vsync|PASS|FAIL|WARN' "$log" | cut -c1-200
echo "## identity ($(head -1 "$RES/$tag.apps"))"
grep -E '^ *[0-9]+\) "|bundleID=|executable path|pid = ' "$RES/$tag.apps" | sed -E 's/ (fileType|creator|Version|flavor)=[^ ]*//g' | cut -c1-220
grep -E '^ *[0-9]+ ' "$RES/$tag.apps"
echo "## windows"
grep -vE '^screen' "$RES/$tag.windows" 2>/dev/null | cut -c1-200
