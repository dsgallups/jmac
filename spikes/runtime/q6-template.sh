#!/bin/bash
# Q6: prefix templates. APFS clone (cp -c -R) of an initialized template prefix vs a fresh wineboot,
# then prove the clone works, including after the runtime moves (export case) and the per-prefix
# paths are rewritten.
#   q6-template.sh [lanes]     default: ups cxg sik.   Needs rt/t-<lane> from q3-wow64.sh.
# Relocated-runtime case uses the warm runtime clones left by q1-dyn.sh ($WORK/q1clones/<lane>-*),
# so the Rosetta AOT cost does not pollute the timing.
set -u
. "$(dirname "$0")/lib.sh"
lanes="${*:-ups cxg sik}"
TSV="$RES/q6-template.tsv"
[ -f "$TSV" ] || printf 'lane\tstep\tseconds\trc\tresult\n' > "$TSV"
now() { /usr/bin/perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
row() { printf '%s\t%s\t%s\t%s\t%s\n' "$@" | tee -a "$TSV"; }
winpath() { /usr/bin/perl -e '$p=shift; $p=~s{/}{\\\\}g; print "Z:$p"' "$1"; }   # unix path -> registry-escaped Z:\\... form

for lane in $lanes; do
  memcheck
  T="$PFX/t-$lane"; kill_server "$lane" "$T"
  [ -f "$T/system.reg" ] || { echo "no template for $lane" >&2; continue; }
  row "$lane" "template-size" "-" "-" "$(du -sm "$T" | cut -f1) MB, $(find "$T" | wc -l | tr -d ' ') entries"

  # 1. clone timing (3x)
  for i in 1 2 3; do
    C="$PFX/q6-$lane-c$i"; rm -rf "$C"
    t0=$(now); cp -c -R "$T" "$C"; t1=$(now)
    row "$lane" "cp -c -R template #$i" "$(echo "$t1 - $t0" | bc)" 0 "$(find "$C" | wc -l | tr -d ' ') entries"
  done
  rm -rf "$PFX/q6-$lane-c2" "$PFX/q6-$lane-c3"
  C="$PFX/q6-$lane-c1"
  printf -v sdT '/tmp/.wine-%d/server-%x-%x' "$(id -u)" $(stat -f '%d %i' "$T")
  printf -v sdC '/tmp/.wine-%d/server-%x-%x' "$(id -u)" $(stat -f '%d %i' "$C")
  row "$lane" "server dirs" "-" "-" "template ${sdT##*/} vs clone ${sdC##*/} (keyed by dev+inode -> independent wineservers)"

  # 2. the clone works as-is (same user, same runtime path): first command, then the test apps
  export WTO=90
  out="$RES/q6-$lane-c1.out"; : > "$out"
  ts0=$(stat -f %m "$C/.update-timestamp")
  r=$(timeit "$out" "$SPIKE/wrun.sh" "$lane" "$C" -- WINE cmd /c echo clone-ok)
  row "$lane" "clone: first cmd /c echo (starts wineserver)" "${r% *}" "${r#* }" "$(grep -a 'clone-ok' "$out" | tr -d '\r' | head -1) update-timestamp $( [ "$ts0" = "$(stat -f %m "$C/.update-timestamp")" ] && echo unchanged || echo REWRITTEN)"
  for app in hello64.exe hello32.exe "d3d9tri32.exe --width 320 --height 180 --frames 60 --timeout 30"; do
    set -- $app; exe=$1; shift
    : > "$out.app"
    r=$(timeit "$out.app" "$SPIKE/wrun.sh" "$lane" "$C" -- WINE "$BIN/$exe" "$@")
    row "$lane" "clone: $exe" "${r% *}" "${r#* }" "$(grep -aE '^(PASS|FAIL) ' "$out.app" | tail -1 | tr -d '\r')"
  done
  kill_server "$lane" "$C"

  # 3. relocated runtime (export case): same clone, runtime at a different path (warm clone from Q1)
  R2=$(ls -d "$WORK/q1clones/$lane"-[0-9]* 2>/dev/null | tail -1)
  if [ -n "$R2" ]; then
    export ROOT_OVERRIDE="$R2"
    [ "$lane" = sik ] && { P2=$(ls -d "$WORK/q1clones/sik-provider-"* | tail -1); export LIB_OVERRIDE="$P2"; }
    old=$(unset ROOT_OVERRIDE; lane_root "$lane")
    nstale=$(cat "$C/system.reg" "$C/user.reg" | grep -F -c "$(winpath "$old")")
    : > "$out.reloc"
    r=$(timeit "$out.reloc" "$SPIKE/wrun.sh" "$lane" "$C" -- WINE "$BIN/hello64.exe")
    row "$lane" "relocated runtime, no fixup: hello64" "${r% *}" "${r#* }" "$(grep -aE '^(PASS|FAIL) ' "$out.reloc" | tail -1 | tr -d '\r'); registry values still naming the old runtime path: $nstale"
    kill_server "$lane" "$C"
    # fixup: rewrite Z:\<old runtime>\ -> Z:\<new runtime>\ in the .reg files (wineserver is down)
    o=$(winpath "$old"); n=$(winpath "$R2")
    /usr/bin/perl -pi -e 'BEGIN{$o=shift; $n=shift} s/\Q$o\E/$n/g' "$o" "$n" "$C/system.reg" "$C/user.reg" "$C/userdef.reg"
    left=$(cat "$C/system.reg" "$C/user.reg" | grep -F -c "$o")
    newc=$(cat "$C/system.reg" "$C/user.reg" | grep -F -c "$n")
    : > "$out.fix"
    r=$(timeit "$out.fix" "$SPIKE/wrun.sh" "$lane" "$C" -- WINE "$BIN/hello32.exe")
    row "$lane" "relocated runtime, after path rewrite: hello32" "${r% *}" "${r#* }" "$(grep -aE '^(PASS|FAIL) ' "$out.fix" | tail -1 | tr -d '\r'); old-path values left=$left, new-path values=$newc"
    kill_server "$lane" "$C"
    # did Wine keep the rewritten values (it rewrites the .reg files when wineserver exits)?
    row "$lane" "after wineserver exit" "-" "-" "new-path values persisted=$(cat "$C/system.reg" "$C/user.reg" | grep -F -c "$n"), update-timestamp $( [ "$ts0" = "$(stat -f %m "$C/.update-timestamp")" ] && echo unchanged || echo REWRITTEN)"
    unset ROOT_OVERRIDE LIB_OVERRIDE
  fi
  unset WTO
  rm -rf "$C"
done
