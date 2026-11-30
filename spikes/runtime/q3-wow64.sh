#!/bin/bash
# Q3: new WoW64. Fresh 64-bit prefix per lane (pinned runtime), then hello64.exe, hello32.exe and the
# 32-bit d3d9tri32.exe (windowed 320x180, 120 frames). The prefix is kept as the lane's template (Q6).
#   q3-wow64.sh [lanes]      default: ups cxg sik
set -u
. "$(dirname "$0")/lib.sh"
lanes="${*:-ups cxg sik}"
TSV="$RES/q3-wow64.tsv"
[ -f "$TSV" ] || printf 'lane\tapp\tseconds\trc\tverdict\tdetails\n' > "$TSV"

for lane in $lanes; do
  memcheck
  p="$PFX/t-$lane"; L="$RES/q3-$lane.log"; : > "$L"
  kill_server "$lane" "$p"; rm -rf "$p"
  export WTO=180
  b=$(timeit "$L" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE wineboot -i)
  s=$(timeit "$L" "$SPIKE/wrun.sh" "$lane" "$p" -- WINESERVER -w)
  printf '%s\twineboot -i\t%s\t%s\t-\tsettle=%s arch=%s syswow64_files=%s system32_files=%s\n' "$lane" "${b% *}" "${b#* }" "${s% *}" \
    "$(grep -m1 '^#arch=' "$p/system.reg" | cut -d= -f2)" \
    "$(ls "$p/drive_c/windows/syswow64" 2>/dev/null | wc -l | tr -d ' ')" \
    "$(ls "$p/drive_c/windows/system32" 2>/dev/null | wc -l | tr -d ' ')" | tee -a "$TSV"
  export WTO=60
  for app in "hello64.exe" "hello32.exe" "d3d9tri32.exe --width 320 --height 180 --frames 120 --timeout 30"; do
    memcheck
    set -- $app; exe="$1"; shift
    out="$RES/q3-$lane-${exe%.exe}.out"; : > "$out"
    r=$(timeit "$out" "$SPIKE/wrun.sh" "$lane" "$p" WINEDEBUG=err+all,fixme-all -- WINE "$BIN/$exe" "$@")
    cat "$out" >> "$L"
    v=$(grep -aE '^(PASS|FAIL) ' "$out" | tail -1 | tr -d '\r')
    d=$(grep -aE '^(arch|pointer_size|wow64|process_machine|native_machine|wine_version|adapter|resolution|fps|first_frame_ms)=' "$out" | tr -d '\r' | tr '\n' ' ')
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$lane" "$exe $*" "${r% *}" "${r#* }" "${v:-NOVERDICT}" "$d" | tee -a "$TSV"
  done
  unset WTO
  kill_server "$lane" "$p"
done
