#!/bin/bash
# tools/m0r/r1/run.sh: WP-0R.1 runs (R1: DirectShim on Sikarugir's loader).
#
#   run.sh shim                 task 1: build, sign, lsregister and pre-warm the shim (mkshim.sh)
#   run.sh windowed [N] [F]     tasks 2, 3, 5: N windowed runs (default 20) of d3d11tri.exe --frames F
#                               (default 240) spawned directly through the shim, DXMT via WINEDLLPATH_DXMT
#   run.sh fullscreen           task 2/3: ONE fullscreen run, unattended assertions (identity +
#                               FullScreenGrant to the shim pid; paused accepted). Needs R1_APPROVED_WINDOW=1
#   run.sh alite                task 4 (A-lite): fullscreen + activation (`open -b`), Game Mode on and the
#                               time to it, focus= recorded. Needs R1_APPROVED_WINDOW=1 and an unlocked screen
#   run.sh summary              aggregates every run → $DEV/m0r/r1/{summary.kv,summary.txt,gamepolicyd.log}
#   run.sh accept               the WP's acceptance commands (leak line under the wine lock)
#   run.sh status               locks and leftover Wine processes
#
# Every run: ≥ 20 % free memory, $DEV/wine.lock for the run's lifetime ($DEV/gui.lock first for
# fullscreen), a gamepolicyd `log stream`, `r1 run` with a 60 s hard deadline, then wineserver -k, a
# sweep of R1's prefix and a leak check. Runs are strictly sequential (one GPU test at a time).
. "$(dirname "$0")/env.sh"

HOLD_WINE=0 HOLD_GUI=0 LOGPID= CUR_ENV=
cleanup() {
  [ -n "$LOGPID" ] && kill "$LOGPID" 2>/dev/null
  if [ "$HOLD_WINE" = 1 ]; then
    [ -n "$CUR_ENV" ] && r1_sweep "$CUR_ENV"
    wtm_unlock wine; HOLD_WINE=0
  fi
  if [ "$HOLD_GUI" = 1 ]; then wtm_unlock gui; HOLD_GUI=0; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

kvget() { sed -n "s/^$2=//p" "$1" 2>/dev/null | tail -1; }   # kvget <file> <key>

need_shim() {
  r1_build || { r1_log "cannot build r1"; exit 1; }
  if [ ! -x "$R1_EXE" ] || [ ! -f "$R1_PFX/system.reg" ] || [ ! -f "$R1_APPS/d3d11tri.exe" ]; then
    bash "$R1_TOOLS/mkshim.sh" || exit 1
  fi
}

# one_run <tag> <windowed|fullscreen|alite> <frames>
one_run() {
  local tag=$1 mode=$2 frames=$3 dir="$R1_RUNS/$1" locked rc pid i
  local -a gargs extra kick
  gargs=() extra=() kick=()
  case $mode in
    windowed)   gargs=(--frames "$frames") ;;
    fullscreen) gargs=(--fullscreen --frames "$frames") ;;
    alite)      gargs=(--fullscreen --frames "$frames"); extra=(MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1); kick=(--kick) ;;
    *) r1_log "bad mode $mode"; return 2 ;;
  esac
  r1_memcheck || return 1
  rm -rf "$dir"; mkdir -p "$dir"
  if [ "$mode" != windowed ]; then wtm_lock gui || return 1; HOLD_GUI=1; fi
  r1_lock_wine_quiet || { [ "$HOLD_GUI" = 1 ] && { wtm_unlock gui; HOLD_GUI=0; }; return 1; }
  HOLD_WINE=1
  CUR_ENV="$dir/plan.env"
  r1_write_env "$CUR_ENV" ${extra[@]+"${extra[@]}"}
  if ! r1_leak_report > "$dir/leaks.before"; then
    r1_log "$tag: leftovers before the run ($(cat "$dir/leaks.before")); sweeping"
    r1_sweep "$CUR_ENV"
  fi
  locked=$(r1_screen_locked)

  /usr/bin/log stream --level debug --style compact --predicate "$GP_PREDICATE" > "$dir/gamepolicyd.log" 2>&1 &
  LOGPID=$!
  for i in $(seq 1 50); do grep -q 'Filtering the log data' "$dir/gamepolicyd.log" 2>/dev/null && break; sleep 0.1; done
  sleep 0.5

  # Process snapshot while the game runs: which pids are R1's, and what the acceptance pattern sees.
  ( sleep 2.5
    { echo "# R1 processes (WINEPREFIX=R1 prefix in env, or executable in R1's shim bundle)"
      for i in $(r1_pids_ours); do ps -o pid=,ppid=,pgid=,command= -p "$i" | cut -c1-200; done
      echo "# matched by the acceptance pattern (pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine')"
      for i in $(r1_pids_acceptance); do ps -o pid=,command= -p "$i" | cut -c1-200; done
      echo "# every Wine process on the machine (maps an ntdll.so or is a wineserver)"
      for i in $(r1_pids_wine_all); do ps -o pid=,ppid=,command= -p "$i" | cut -c1-200; done
    } > "$dir/procs.txt" 2>&1 ) &
  "$R1_BIN" run --env-file "$CUR_ENV" --out "$dir" --cwd "$R1_APPS" --bundle-id "$R1_BID" \
    --server-linger 3 --deadline-s 60 --tail-s 10 --screen-locked "$locked" ${kick[@]+"${kick[@]}"} \
    -- "$R1_EXE" "$R1_APPS/d3d11tri.exe" "${gargs[@]}" > /dev/null 2> "$dir/r1.err"
  rc=$?

  sleep 2
  kill "$LOGPID" 2>/dev/null; wait "$LOGPID" 2>/dev/null; LOGPID=
  pid=$(sed -n 's/^shim_pid=//p' "$dir/run.kv" 2>/dev/null)
  [ -n "$pid" ] && "$R1_BIN" gamelog --log "$dir/gamepolicyd.log" --pid "$pid" > "$dir/gamelog.kv"

  r1_sweep "$CUR_ENV"
  local report n
  report=$(r1_leak_report)
  n=$(echo "$report" | sed -E 's/^leaks=([0-9]+) .*/\1/')
  wtm_unlock wine; HOLD_WINE=0; CUR_ENV=
  if [ "$HOLD_GUI" = 1 ]; then wtm_unlock gui; HOLD_GUI=0; fi

  {
    echo "tag=$tag"
    echo "mode=$mode"
    echo "frames_arg=$frames"
    echo "screen_locked=$locked"
    echo "r1_rc=$rc"
    echo "leaks_after=$n"
    echo "leak_report=$report"
  } >> "$dir/run.kv"
  g() { kvget "$dir/$2" "$1"; }
  r1_log "$tag $mode: $(g verdict_line run.kv) fl=$(g app.feature_level run.kv) fps=$(g app.fps run.kv) | ls=\"$(g ls_name run.kv)\" $(g ls_bundle_id run.kv) pid_match=$(g ls_pid_match run.kv) | gp found=$(g found_game gamelog.kv) $(g label_reason gamelog.kv) grants=$(g grants gamelog.kv) mode=$(g game_mode gamelog.kv) | linger=$(g linger_ms run.kv)ms dock_gone=$(g ls_gone_after_exit_ms run.kv)ms server_gone=$(g server_gone_after_exit_ms run.kv)ms | focus=$(g focus run.kv) leaks=$n"
  [ "$rc" = 0 ]
}

approved_window() {
  if [ "${R1_APPROVED_WINDOW:-0}" != 1 ]; then
    r1_log "PENDING: '$1' is a fullscreen run; it runs only in a window the user approved (set R1_APPROVED_WINDOW=1)."
    exit 3
  fi
  if [ "$(r1_screen_locked)" = 1 ]; then r1_log "screen is locked; not running '$1'"; exit 3; fi
}

summary() {
  r1_build || exit 1
  local d tag mode pid
  "$R1_BIN" summary --runs "$R1_RUNS" --bundle-id "$R1_BID" --name "$R1_NAME" --out "$R1/summary.kv" --table "$R1/runs.md" > "$R1/summary.txt" || exit 1
  : > "$R1/gamepolicyd.log.new"
  for d in "$R1_RUNS"/*/; do
    [ -f "$d/run.kv" ] || continue
    tag=$(sed -n 's/^tag=//p' "$d/run.kv" | tail -1); mode=$(sed -n 's/^mode=//p' "$d/run.kv" | tail -1)
    pid=$(sed -n 's/^shim_pid=//p' "$d/run.kv")
    echo "=== r1 run $tag mode=$mode shim_pid=$pid" >> "$R1/gamepolicyd.log.new"
    cat "$d/gamepolicyd.log" >> "$R1/gamepolicyd.log.new" 2>/dev/null
  done
  mv "$R1/gamepolicyd.log.new" "$R1/gamepolicyd.log"
  cat "$R1/summary.txt"
}

accept() {
  local ok=0
  cd "$R1_REPO" || exit 1
  if grep -q 'labelReason=infoPlist' "$DEV/m0r/r1/gamepolicyd.log" && grep -q 'FullScreenGrant' "$DEV/m0r/r1/gamepolicyd.log"; then
    echo "accept 1 (gamepolicyd infoPlist + FullScreenGrant): PASS"
  else
    echo "accept 1 (gamepolicyd infoPlist + FullScreenGrant): FAIL (infoPlist lines: $(cat "$DEV/m0r/r1/gamepolicyd.log" 2>/dev/null | grep -c 'labelReason=infoPlist'), FullScreenGrant lines: $(cat "$DEV/m0r/r1/gamepolicyd.log" 2>/dev/null | grep -c 'FullScreenGrant'))"; ok=1
  fi
  if grep -Eq '^verdict: (PASS|FAIL)' docs/design/m0r/r1-directshim.md; then
    echo "accept 2 (doc verdict PASS|FAIL): PASS ($(grep -E '^verdict:' docs/design/m0r/r1-directshim.md | cut -c1-80))"
  else
    echo "accept 2 (doc verdict PASS|FAIL): FAIL ($(grep -E '^verdict:' docs/design/m0r/r1-directshim.md | cut -c1-80))"; ok=1
  fi
  wtm_lock wine || exit 1; HOLD_WINE=1
  if test "$(pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine' | wc -l)" -eq 0; then
    echo "accept 3 (no Wine process left): PASS ($(r1_leak_report))"
  else
    echo "accept 3 (no Wine process left): FAIL ($(r1_leak_report))"; ok=1
  fi
  wtm_unlock wine; HOLD_WINE=0
  return $ok
}

case ${1:-} in
  shim) r1_build && bash "$R1_TOOLS/mkshim.sh" "${@:2}" ;;
  windowed)
    need_shim
    n=${2:-20} frames=${3:-240} fails=0
    rm -rf "$R1_RUNS"/w[0-9][0-9]
    for i in $(seq 1 "$n"); do
      one_run "$(printf 'w%02d' "$i")" windowed "$frames" || fails=$((fails + 1))
      sleep 3
    done
    r1_log "windowed: $n runs, $fails with a non-zero r1 exit"
    summary ;;
  fullscreen)
    approved_window fullscreen; need_shim
    one_run fs01 fullscreen 300; summary ;;
  alite)
    approved_window alite; need_shim
    one_run al01 alite 360; summary ;;
  summary) summary ;;
  accept) accept ;;
  status)
    for l in gui wine; do
      if [ -d "$DEV/$l.lock" ]; then echo "$l.lock: held by $(cat "$DEV/$l.lock.owner" 2>/dev/null)"; else echo "$l.lock: free"; fi
    done
    r1_leak_report ;;
  *) sed -n '2,20p' "$0"; exit 2 ;;
esac
