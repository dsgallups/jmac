#!/bin/bash
# Usage: sample.sh <seconds> [prefix-dir-name]
# Idle cost of everything running in one Wine prefix: CPU% from cumulative CPU-time deltas
# (ps TIME) over the window, plus RSS summed at the end. Processes are attributed to the prefix by
# name (steam*.exe) or by lsof showing files under prefixes/<name>, plus that prefix's wineserver.
secs="${1:-60}"; pfx="${2:-steam-cx26}"
pids_for_prefix() {
  ps -axo pid=,command= | while read -r pid cmd; do
    case "$cmd" in
      C:\\*[Ss]team*) echo "$pid" ;;
      C:\\*|*/bin/wineserver*)
        lsof -p "$pid" 2>/dev/null | grep -q "prefixes/$pfx\b\|prefixes/$pfx/" && echo "$pid" ;;
    esac
  done | sort -u
}
cpu_s() { # cumulative CPU seconds for a pid list
  ps -o time= -p "$(echo "$1" | paste -sd, -)" 2>/dev/null | awk -F'[:.]' '
    { if (NF==4) s+=$1*3600+$2*60+$3+$4/100; else if (NF==3) s+=$1*60+$2+$3/100 } END { printf "%.2f", s }'
}
P="$(pids_for_prefix)"
c0=$(cpu_s "$P"); t0=$(date +%s)
sleep "$secs"
P2="$(pids_for_prefix)"; c1=$(cpu_s "$P"); t1=$(date +%s)
rss=$(ps -o rss= -p "$(echo "$P2" | paste -sd, -)" | awk '{s+=$1} END {printf "%.0f", s/1024}')
n=$(echo "$P2" | grep -c .)
# phys_footprint (what Activity Monitor calls Memory) avoids RSS double counting of shared pages
foot=$(top -l 1 -stats pid,mem $(for p in $P2; do printf -- "-pid %s " "$p"; done) 2>/dev/null | awk 'NR>1 && $1 ~ /^[0-9]+$/ { v=$2; m=1; if (v ~ /G/) m=1024; else if (v ~ /K/) m=1/1024; gsub(/[^0-9.]/,"",v); s+=v*m } END {printf "%.0f", s}')
echo "procs=$n window_s=$((t1-t0)) cpu_pct_avg=$(awk -v a="$c0" -v b="$c1" -v w=$((t1-t0)) 'BEGIN{printf "%.1f", (b-a)*100/w}') rss_mb_sum=$rss footprint_mb_sum=$foot"
ps -o pid=,rss=,time=,command= -p "$(echo "$P2" | paste -sd, -)" | awk '{printf "  %s rss_mb=%.0f cpu=%s %s\n", $1, $2/1024, $3, substr($0, index($0,$4), 90)}'
