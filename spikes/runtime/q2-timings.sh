#!/bin/bash
# Q2: wineboot timings (cold = Rosetta AOT cache miss, warm), plus `cmd /c echo` latency.
#   q2-timings.sh <sik|cxg|ups> [steps]     steps: any of cold plain warm nomono echo (default: all)
# Writes results/q2-<lane>.tsv and results/q2-<lane>.log (raw Wine output).
set -u
. "$(dirname "$0")/lib.sh"
lane="$1"; shift
steps="${*:-cold plain warm nomono echo}"
C="$WORK/clones"
TSV="$RES/q2-$lane.tsv"; LOG="$RES/q2-$lane.log"
[ -f "$TSV" ] || printf 'lane\tvariant\tprefix\twineboot_s\tsettle_s\ttotal_s\trc\tprefix_mb\toahd_busy_s\n' > "$TSV"

# Background sampler: how long at least one Rosetta oahd-helper (AOT translator) was alive.
sampler_start() { ( while :; do echo "$(pgrep -x oahd-helper | wc -l | tr -d ' ')"; sleep 0.25; done ) > "$WORK/oahd.samples" 2>/dev/null & SAMPLER=$!; }
sampler_stop() { kill "$SAMPLER" 2>/dev/null; wait "$SAMPLER" 2>/dev/null; awk '$1>0{n++} END{printf "%.2f", n*0.25}' "$WORK/oahd.samples"; }

# boot VARIANT PREFIXNAME [VAR=VALUE...]   (ROOT_OVERRIDE / LIB_OVERRIDE taken from the environment)
boot() {
  local variant="$1" name="$2"; shift 2
  local p="$PFX/$lane-$name"
  kill_server "$lane" "$p"; rm -rf "$p"
  echo "=== $variant $p $(date '+%H:%M:%S') ROOT_OVERRIDE=${ROOT_OVERRIDE:-} LIB_OVERRIDE=${LIB_OVERRIDE:-} $*" >> "$LOG"
  sampler_start
  local r1 r2; r1=$(timeit "$LOG" "$SPIKE/wrun.sh" "$lane" "$p" "$@" -- WINE wineboot -i)
  r2=$(timeit "$LOG" "$SPIKE/wrun.sh" "$lane" "$p" "$@" -- WINESERVER -w)
  local busy; busy=$(sampler_stop)
  local t1=${r1% *} rc=${r1#* } t2=${r2% *}
  local mb; mb=$(du -sm "$p" 2>/dev/null | cut -f1)
  printf '%s\t%s\t%s\t%s\t%s\t%.3f\t%s\t%s\t%s\n' "$lane" "$variant" "$lane-$name" "$t1" "$t2" "$(echo "$t1 + $t2" | bc)" "$rc" "$mb" "$busy" | tee -a "$TSV"
}

for step in $steps; do case "$step" in
  cold)
    # Rosetta cache miss: re-signed clone (new bytes). Run twice: 1st = cold, 2nd = same clone warm.
    export ROOT_OVERRIDE="$C/$lane-resigned"
    [ "$lane" = sik ] && export LIB_OVERRIDE="$C/sik-provider-resigned"
    boot cold-resigned-1 cold1
    boot cold-resigned-2 cold2
    unset ROOT_OVERRIDE LIB_OVERRIDE ;;
  plain)
    # Same bytes at a new path: warm => the AOT cache is content-keyed, cold => path-keyed.
    export ROOT_OVERRIDE="$C/$lane-plain"
    boot plain-clone plain1
    unset ROOT_OVERRIDE ;;
  warm)
    for i in 1 2 3; do boot warm "w$i"; done ;;
  nomono)
    for i in 1 2; do boot warm-no-mono-gecko "nm$i" WINEDLLOVERRIDES="mscoree,mshtml=;winemenubuilder.exe=d"; done ;;
  echo)
    p="$PFX/$lane-w1"
    ELOG="$RES/q2-$lane-echo.tsv"; printf 'lane\tmode\trun\tseconds\trc\tstdout\n' > "$ELOG"
    # (a) cold server: every run starts wineserver + the prefix's services from scratch
    for i in 1 2 3 4 5; do
      kill_server "$lane" "$p"
      : > "$WORK/echo.out"
      r=$(timeit "$WORK/echo.out" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE cmd /c echo ok)
      printf '%s\tserver-cold\t%s\t%s\t%s\t%s\n' "$lane" "$i" "${r% *}" "${r#* }" "$(grep -v '^#timeit' "$WORK/echo.out" | tr -d '\r' | grep -v '^$' | tr '\n' '|')" | tee -a "$ELOG"
    done
    # (b) warm server: persistent wineserver, one untimed warm-up run, then 10 timed runs
    kill_server "$lane" "$p"
    "$SPIKE/wrun.sh" "$lane" "$p" -- WINESERVER -p >> "$LOG" 2>&1
    "$SPIKE/wrun.sh" "$lane" "$p" -- WINE cmd /c echo warmup >> "$LOG" 2>&1
    for i in 1 2 3 4 5 6 7 8 9 10; do
      : > "$WORK/echo.out"
      r=$(timeit "$WORK/echo.out" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE cmd /c echo ok)
      printf '%s\tserver-warm\t%s\t%s\t%s\t%s\n' "$lane" "$i" "${r% *}" "${r#* }" "$(grep -v '^#timeit' "$WORK/echo.out" | tr -d '\r' | grep -v '^$' | tr '\n' '|')" | tee -a "$ELOG"
    done
    kill_server "$lane" "$p" ;;
esac; done
