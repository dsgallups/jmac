#!/bin/bash
# Q4: can a renderer be applied as a pinned directory overlay WITHOUT mutating the runtime?
# Renderer: DXVK-macOS 1.10.3 (d3d11 + dxgi + d3d10core), test app d3d11tri(.exe|32.exe), windowed.
# wined3d cannot run d3d11tri (FL 9_3 -> FAIL CreateVertexShader), and DXVK writes <exe>_d3d11.log /
# <exe>_dxgi.log into DXVK_LOG_PATH, so "DXVK loaded" is unambiguous.
#
#   q4-overlay.sh <lane> [mechanisms]
#   mechanisms: base dllpath prepend cxvar syslink syslink-noovr sysclone sysbuiltin dxmt-cxvar dxmt-dllpath
#
# Every mechanism runs in a fresh APFS clone of the lane's template prefix (rt/t-<lane>, made by
# q3-wow64.sh), so prefix edits never leak between mechanisms. The pinned runtime is checked
# (find -newer + file count) before/after to prove it was not mutated.
set -u
. "$(dirname "$0")/lib.sh"
lane="$1"; shift
mechs="${*:-base dllpath prepend cxvar syslink syslink-noovr sysclone sysbuiltin}"
TSV="$RES/q4-overlay.tsv"
[ -f "$TSV" ] || printf 'lane\tmechanism\tapp\tseconds\trc\tdxvk_logs\tverdict\tadapter\textra\n' > "$TSV"

DXVKN="$DEV/renderers/dxvk-macos-1.10.3/20230507/dxvk-macOS-async-v1.10.3-20230507"          # native PE (x64/, x32/)
DXVKB="$DEV/renderers/dxvk-macos-1.10.3/repack-builtin/dxvk-macOS-async-v1.10.3-20230507-repack-builtin"  # builtin-marked d3d11/d3d10core
DXMT="$DEV/renderers/dxmt-0.80/v0.80"                                                          # builtin-marked + x86_64-unix/winemetal.so
MVK142_ICD="$DEV/renderers/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
OVB="$WORK/overlays/dxvkm-1.10.3-builtin"      # WINEDLLPATH-style layout: <dir>/{x86_64,i386}-windows/*.dll
DLLS="d3d11 dxgi d3d10core"

# Build the builtin-layout overlay once: official repack-builtin d3d11/d3d10core, plus dxgi from the
# 20230507 archive with Wine's builtin signature ("Wine builtin DLL\0" at offset 0x40, inside the DOS
# stub; e_lfanew is 0x80) written into a copy. The pinned renderer trees are never modified.
mk_overlay() {
  [ -f "$OVB/.done" ] && return 0
  rm -rf "$OVB"; mkdir -p "$OVB/x86_64-windows" "$OVB/i386-windows"
  for a in "x86_64-windows:x64" "i386-windows:x32"; do
    d=${a%%:*}; s=${a##*:}
    cp "$DXVKB/$d/d3d11.dll" "$DXVKB/$d/d3d10core.dll" "$OVB/$d/"
    cp "$DXVKN/$s/dxgi.dll" "$OVB/$d/dxgi.dll"
    /usr/bin/perl -e 'open(F,"+<",$ARGV[0]) or die; binmode F; seek(F,0x40,0); print F "Wine builtin DLL\0"; close F' "$OVB/$d/dxgi.dll"
  done
  touch "$OVB/.done"
}
mk_overlay

root="$(lane_root "$lane")"
stamp="$WORK/q4-stamp-$lane"; touch "$stamp"; n0=$(find "$root" | wc -l | tr -d ' ')

# lane-specific Vulkan driver: sik needs an ICD (Q1); ups uses the same file for parity; cxg ignores it.
VK=(VK_DRIVER_FILES="$MVK142_ICD")
OVR="winemenubuilder.exe=d"

place() { # mode(link|clone) srcdir64 srcdir32 pfx
  local mode=$1 s64=$2 s32=$3 p=$4 d
  for d in $DLLS; do
    for pair in "$s64:system32" "$s32:syswow64"; do
      local src="${pair%%:*}/$d.dll" dst="$p/drive_c/windows/${pair##*:}/$d.dll"
      [ -f "$src" ] || continue
      mv "$dst" "$dst.wtm-orig" 2>/dev/null
      if [ "$mode" = link ]; then ln -s "$src" "$dst"; else cp -c "$src" "$dst"; fi
    done
  done
}

for m in $mechs; do
  for app in d3d11tri.exe d3d11tri32.exe; do
    memcheck
    p="$PFX/q4-$lane-$m"; kill_server "$lane" "$p"; rm -rf "$p"; cp -c -R "$PFX/t-$lane" "$p"
    logs="$WORK/q4-dxvklogs/$lane-$m-${app%.exe}"; rm -rf "$logs"; mkdir -p "$logs"
    extra=(); note=""
    case "$m" in
      base)          ;;
      dllpath)       extra=(WINEDLLPATH="$OVB") ;;
      prepend)       extra=(WINEDLLPATH_PREPEND="$OVB") ;;
      cxvar)         extra=(WINEDLLPATH_DXVK="$OVB") ;;
      syslink)       place link "$DXVKN/x64" "$DXVKN/x32" "$p"; extra=(WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b;$OVR") ;;
      syslink-noovr) place link "$DXVKN/x64" "$DXVKN/x32" "$p" ;;
      sysclone)      place clone "$DXVKN/x64" "$DXVKN/x32" "$p"; extra=(WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b;$OVR") ;;
      sysbuiltin)    place clone "$OVB/x86_64-windows" "$OVB/i386-windows" "$p"; extra=(WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b;$OVR") ;;
      dxmt-cxvar)    extra=(WINEDLLPATH_DXMT="$DXMT" WINEMSYNC=1); note="dxmt" ;;
      dxmt-dllpath)  extra=(WINEDLLPATH="$DXMT" WINEMSYNC=1); note="dxmt" ;;
      *) echo "unknown mechanism $m" >&2; continue ;;
    esac
    out="$RES/q4-$lane-$m-${app%.exe}.out"; : > "$out"
    export WTO=60
    r=$(timeit "$out" "$SPIKE/wrun.sh" "$lane" "$p" WINEDEBUG=err+all,fixme-all DXVK_LOG_LEVEL=info DXVK_LOG_PATH="$logs" \
          "${VK[@]}" ${extra[@]+"${extra[@]}"} -- WINE "$BIN/$app" --width 320 --height 180 --frames 60 --timeout 30)
    unset WTO
    kill_server "$lane" "$p"
    v=$(grep -aE '^(PASS|FAIL) ' "$out" | tail -1 | tr -d '\r')
    a=$(grep -aE '^adapter=' "$out" | tail -1 | cut -d= -f2- | tr -d '\r')
    fl=$(grep -aE '^feature_level=' "$out" | tail -1 | cut -d= -f2- | tr -d '\r')
    dl=$(cd "$logs" && ls 2>/dev/null | tr '\n' ',' ); dl=${dl%,}
    # DXMT has no log file; record whether the run's process mapped winemetal.so (lsof is too slow
    # here), so use the Wine debug output instead: DXMT prints "DXMT" / "winemetal" lines at err level.
    x="fl=${fl:-?}"
    [ -n "$note" ] && x="$x dxmt_lines=$(grep -aciE 'dxmt|winemetal' "$out")"
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$lane" "$m" "$app" "${r% *}" "${r#* }" "${dl:-none}" "${v:-NOVERDICT}" "${a:-?}" "$x" | tee -a "$TSV"
    rm -rf "$p"
  done
done
n1=$(find "$root" | wc -l | tr -d ' '); nn=$(find "$root" -newer "$stamp" | wc -l | tr -d ' ')
echo "runtime integrity ($lane): entries before=$n0 after=$n1, entries newer than start=$nn" | tee -a "$RES/q4-integrity.txt"
