#!/bin/bash
# Q5: msync / esync per lane, with evidence that they are active.
#   q5-sync.sh [lanes]       default: ups cxg sik
# For each lane and mode (none, msync=WINEMSYNC=1, esync=WINEESYNC=1, both), in a fresh APFS clone of the
# lane's template prefix:
#   1. start the prefix's wineserver by hand in the foreground (-f) with the mode's env, stderr -> log
#   2. run synctest.exe and synctest32.exe (spikes/runtime/synctest) with the same env
#   3. snapshot the server's open files (POSIX shm / Mach ports) with lsof
#   4. msync mode only: run one client WITHOUT WINEMSYNC against the msync server (mismatch check)
set -u
. "$(dirname "$0")/lib.sh"
lanes="${*:-ups cxg sik}"
TSV="$RES/q5-sync.tsv"
[ -f "$TSV" ] || printf 'lane\tmode\tapp\trc\tverdict\tpingpong_us\twait_signaled_us\treset_set_us\twfmo_us\tsem_us\tmutex_us\n' > "$TSV"
ST="$WORK/bin"

server_pid() { # prefix -> pid of the wineserver whose cwd is this prefix's server dir
  local d; d=$(printf '/tmp/.wine-%d/server-%x-%x' "$(id -u)" $(stat -f '%d %i' "$1"))
  lsof -n -P -a -d cwd -c wineserver -Fpn 2>/dev/null | awk -v d="$d" '/^p/{p=substr($0,2)} /^n/{if (substr($0,2)==d) print p}'
}

for lane in $lanes; do
  for mode in none msync esync both; do
    memcheck
    case $mode in
      none)  menv=() ;;
      msync) menv=(WINEMSYNC=1) ;;
      esync) menv=(WINEESYNC=1) ;;
      both)  menv=(WINEMSYNC=1 WINEESYNC=1) ;;
    esac
    p="$PFX/q5-$lane"; kill_server "$lane" "$p"; rm -rf "$p"; cp -c -R "$PFX/t-$lane" "$p"
    SLOG="$RES/q5-$lane-$mode-server.log"; : > "$SLOG"
    ( WTO=150 wrun "$lane" "$p" ${menv[@]+"${menv[@]}"} -- WINESERVER -f -p5 >> "$SLOG" 2>&1 ) &
    sleep 1.5
    spid=$(server_pid "$p")
    for app in synctest.exe synctest32.exe; do
      out="$RES/q5-$lane-$mode-${app%.exe}.out"; : > "$out"
      r=$(WTO=90 timeit "$out" "$SPIKE/wrun.sh" "$lane" "$p" ${menv[@]+"${menv[@]}"} -- WINE "$ST/$app" --iters 20000)
      g() { grep -aE "^$1=" "$out" | tail -1 | cut -d= -f2 | tr -d '\r'; }
      v=$(grep -aE '^(PASS|FAIL) ' "$out" | tail -1 | tr -d '\r')
      printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$lane" "$mode" "$app" "${r#* }" "${v:-NOVERDICT}" \
        "$(g pingpong_us)" "$(g wait_signaled_us)" "$(g reset_set_us)" "$(g wfmo_us)" "$(g sem_release_wait_us)" "$(g mutex_wait_release_us)" | tee -a "$TSV"
    done
    {
      echo "--- lsof of wineserver pid=${spid:-?} (shm / ports / pipes summary)"
      [ -n "$spid" ] && lsof -n -P -p "$spid" 2>/dev/null | awk 'NR>1{print $5}' | sort | uniq -c
      [ -n "$spid" ] && lsof -n -P -p "$spid" 2>/dev/null | grep -iE 'PSXSHM|msync|esync|shm' | head -5
    } >> "$SLOG"
    if [ "$mode" = msync ]; then
      mm="$RES/q5-$lane-mismatch.out"; : > "$mm"
      r=$(WTO=30 timeit "$mm" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE cmd /c echo mismatch-ok)
      echo "mismatch client (no WINEMSYNC) against msync server: rc=${r#* } :: $(grep -av '^#timeit' "$mm" | tr -d '\r' | grep -v '^$' | head -3 | tr '\n' '|')" | tee -a "$SLOG"
    fi
    kill_server "$lane" "$p"
    wait 2>/dev/null
    rm -rf "$p"
  done
done
