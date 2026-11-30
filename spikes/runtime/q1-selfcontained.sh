#!/bin/bash
# SUPERSEDED by q1-dyn.sh: DYLD_PRINT_LIBRARIES made every Wine command return rc=1 and interleaved output.
# Q1: is each lane self-contained, or does it need a dylib provider via DYLD_FALLBACK_LIBRARY_PATH?
#   q1-selfcontained.sh [configs]   configs: sik-bare sik-cxg sik cxg ups (default: all)
# For each config: fresh prefix, DYLD_PRINT_LIBRARIES=1, run wineboot -i, hello64, vktri (windowed),
# d3d9tri32 (windowed); then list every non-system dylib that was loaded and where it came from.
set -u
. "$(dirname "$0")/lib.sh"
configs="${*:-sik-bare sik-cxg sik cxg ups}"
SUM="$RES/q1-summary.txt"

for cfg in $configs; do
  p="$PFX/q1-$cfg"; L="$RES/q1-$cfg.log"; : > "$L"
  kill_server "$cfg" "$p"; rm -rf "$p"
  run() { echo "=== $* ($(date '+%H:%M:%S'))" >> "$L"; r=$(timeit "$L" "$SPIKE/wrun.sh" "$cfg" "$p" WINEDEBUG=err+all,fixme-all DYLD_PRINT_LIBRARIES=1 -- "$@"); echo "rc/time: $r" >> "$L"; echo "$r"; }
  b=$(run WINE wineboot -i); run WINESERVER -w >/dev/null
  h=$(run WINE "$BIN/hello64.exe")
  v=$(run WINE "$BIN/vktri.exe" --width 320 --height 180 --frames 30 --timeout 30)
  d=$(run WINE "$BIN/d3d9tri32.exe" --width 320 --height 180 --frames 30 --timeout 30)
  kill_server "$cfg" "$p"
  root="$(lane_root "$cfg")"
  {
    echo "### $cfg  (runtime: $root)"
    echo "wineboot: ${b}   hello64: ${h}   vktri: ${v}   d3d9tri32: ${d}"
    echo "verdict lines: $(grep -E '^(PASS|FAIL) ' "$L" | tr -d '\r' | tr '\n' ';')"
    echo "-- non-system dylibs loaded (count of load events, path):"
    grep -aE '^dyld\[[0-9]+\]: ' "$L" | sed -E 's/^dyld\[[0-9]+\]: //' | grep -vE '^(/usr/lib/|/System/)' \
      | grep -vE '/lib/wine/x86_64-unix/|/bin/wine(server)?$|/x86_64-unix/wine$' | sort | uniq -c | sort -rn \
      | sed "s|$GCENX_LIB|<GCENX_LIB>|; s|$CXG_LIB|<CXG_LIB>|" | head -40
    echo "-- dyld / missing-library errors:"
    grep -aiE 'Library not loaded|image not found|dlopen.*fail|cannot find .*(freetype|gnutls|vulkan|sdl)|not compiled in|could not load|could not exec|libinotify' "$L" | sort | uniq -c | head -20
    echo
  } >> "$SUM"
done
cat "$SUM"
