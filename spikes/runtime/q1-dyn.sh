#!/bin/bash
# Q1 (runtime evidence): run each lane from a fresh APFS clone at a unique path, with no DYLD_* variables
# (the sik lane gets a fresh clone of the Gcenx lib/ as its provider), and record every file under those
# unique paths that any process maps (lsof, sampled every 0.4 s). Since dyld can only search the lane's
# rpaths and the default fallback (/usr/local/lib holds only libASAF here, ~/lib does not exist), a
# library that is needed but absent from the sample would have come from somewhere else.
# The first wineboot on a fresh clone also re-measures the Rosetta "plain clone" cost (Q2).
#   q1-dyn.sh [lanes]      lanes: ups cxg sik (default: all)
set -u
. "$(dirname "$0")/lib.sh"
lanes="${*:-ups cxg sik}"
C="$WORK/q1clones"; mkdir -p "$C"
SUM="$RES/q1d-summary.txt"
now() { /usr/bin/perl -MTime::HiRes=time -e 'printf "%.3f", time'; }

for lane in $lanes; do
  memcheck
  stamp=$(date +%H%M%S)
  src="$(lane_root "$lane")"; dst="$C/$lane-$stamp"
  t0=$(now); cp -c -R "$src" "$dst"; t1=$(now)
  export ROOT_OVERRIDE="$dst"
  prov=""
  if [ "$lane" = sik ]; then prov="$C/sik-provider-$stamp"; cp -c -R "$UPS/lib" "$prov"; export LIB_OVERRIDE="$prov"; fi
  p="$PFX/q1d-$lane"; L="$RES/q1d-$lane.log"; S="$RES/q1d-$lane.lsof"; : > "$L"; : > "$S"
  kill_server "$lane" "$p"; rm -rf "$p"
  lsof_sampler "$S" "$dst/" ${prov:+"$prov/"} & SP=$!
  export WTO=240
  b=$(timeit "$L" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE wineboot -i)
  s=$(timeit "$L" "$SPIKE/wrun.sh" "$lane" "$p" -- WINESERVER -w)
  export WTO=60
  res=""
  for app in "hello64.exe" "hello32.exe" \
             "vktri.exe --width 320 --height 180 --frames 60 --timeout 30" \
             "d3d9tri32.exe --width 320 --height 180 --frames 60 --timeout 30"; do
    memcheck
    set -- $app; exe="$1"; shift
    echo "=== $exe $* ($(date '+%H:%M:%S'))" >> "$L"
    r=$(timeit "$L" "$SPIKE/wrun.sh" "$lane" "$p" WINEDEBUG=err+all,fixme-all -- WINE "$BIN/$exe" "$@")
    v=$(grep -aE '^(PASS|FAIL) ' "$L" | tail -1 | tr -d '\r')
    res="$res $exe=[$r ${v:-NOVERDICT}]"
  done
  kill_server "$lane" "$p"
  sleep 1; kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
  unset ROOT_OVERRIDE LIB_OVERRIDE WTO
  {
    echo "### $lane  clone: $dst  (cp -c -R: $(echo "$t1 - $t0" | bc) s)${prov:+  provider clone: $prov}"
    echo "wineboot(first, fresh clone)=${b}  settle=${s}"
    echo "apps:$res"
    echo "-- files mapped from the unique paths, excluding Wine's own PE/unix modules (count of samples, path):"
    grep -vE "^(mdworker|mds|perl|cp|lsof)" "$S" | cut -f2 | grep -E '\.(dylib|so)$|\.framework/' | sed "s|^$dst|<RUNTIME>|; s|^${prov:-/nonexistent}|<PROVIDER>|" \
      | grep -vE '^<RUNTIME>/lib/wine/' | sort | uniq -c | sort -rn | sed 's/^/   /'
    echo "   Wine unix modules seen: $(cut -f2 "$S" | grep "^$dst/lib/wine/x86_64-unix/" | sed 's|.*/||' | sort -u | tr '\n' ' ')"
    echo "   processes seen: $(cut -f1 "$S" | sort -u | tr '\n' ' ')"
    echo "-- key libraries by process (process: lib):"
    grep -vE "^(mdworker|mds|perl|cp|lsof)" "$S" | sed "s|$dst/lib/|RT:|; s|${prov:-/nonexistent}/|PROV:|" | grep -E "freetype|vulkan|MoltenVK|SDL2|gnutls|inotify|libgstreamer" | sort -u | sed "s/^/   /"
    echo "-- dyld / missing-library errors in Wine output:"
    grep -aiE 'Library not loaded|image not found|dlopen.*fail|failed to load|not compiled in|could not load|cannot find' "$L" | sed -E 's/^[0-9a-f]{4}://' | sort | uniq -c | head -15
    echo
  } >> "$SUM"
done
cat "$SUM"
