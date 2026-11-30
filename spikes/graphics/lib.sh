# shellcheck shell=bash
# Shared paths and helpers for the graphics spike. Source from bash.
#
# Lanes (runtimes):
#   up    Gcenx wine-devel 11.21 (upstream lane; no macdrv_functions, no msync)
#   sik   Sikarugir WS12WineSikarugir11.0_1 (CX lane; ships no dylibs -> Gcenx lib/ as dylib provider)
#   gptk  dappermint winecx-gptk runtime-v4.8.1 (CX lane fallback; self-contained, minos 26.0)

DEV="$HOME/Library/Application Support/wintomac-dev"
REPO="$HOME/repo/wintomac"
BIN="$REPO/spikes/testapps/bin"
SPIKE="$REPO/spikes/graphics"
RES="$SPIKE/results"
R="$DEV/renderers"

UP_ROOT="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine"
SIK_ROOT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
GPTK_ROOT="$DEV/runtimes/winecx-gptk-4.8.1/Libraries/Wine"

# Renderer trees (see spikes/INVENTORY.md)
DXMT="$R/dxmt-0.80/v0.80"
DXVKM="$R/dxvk-macos-1.10.3/20230507/dxvk-macOS-async-v1.10.3-20230507"
DXVKM_BUILTIN="$R/dxvk-macos-1.10.3/repack-builtin/dxvk-macOS-async-v1.10.3-20230507-repack-builtin"
DXVK31="$R/dxvk-3.1/dxvk-3.1"
DXVK311="$R/dxvk-3.1.1/dxvk-3.1.1"
MVK142_ICD="$R/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
KK_ICD="$R/kosmickrisp-sdk-1.4.363.0/macOS/share/vulkan/icd.d/libkosmickrisp_icd.json"
VKD3DP="$R/vkd3d-proton-macos-4.8/x86_64/vkd3d-proton-v4.8-x86_64"
VKD3DP_MVK="$R/vkd3d-proton-macos-4.8/moltenvk-universal/moltenvk-v4.8-universal"
WMGL="$R/winemetalgl-3.7.0/winemetalgl-3.7.0-x86_64/module"

BASE_OVERRIDES="mscoree,mshtml=d;winemenubuilder.exe=d;winedbg.exe=d"   # winedbg off: a crash exits instead of waiting for the hard timeout

# lane_env <lane>: sets WINE, WINESERVER, LANE and exports lane env.
lane_env() {
  LANE=$1
  unset DYLD_FALLBACK_LIBRARY_PATH WINEMSYNC WINEESYNC SikarugirAppWine11
  case $LANE in
    up)
      WINE="$UP_ROOT/bin/wine"; WINESERVER="$UP_ROOT/bin/wineserver" ;;
    sik)
      WINE="$SIK_ROOT/bin/wine"; WINESERVER="$SIK_ROOT/bin/wineserver"
      export DYLD_FALLBACK_LIBRARY_PATH="${EXTRA_DYLD_FALLBACK:+$EXTRA_DYLD_FALLBACK:}$UP_ROOT/lib:/usr/lib"
      # Sikarugir's ntdll.so _exit(1)s right after loading apisetschema.dll unless this is set
      # (found by the runtime spike, spikes/runtime/lib.sh; the Sikarugir wrapper normally sets it).
      export SikarugirAppWine11=1
      export WINEMSYNC=1 ;;
    gptk)
      WINE="$GPTK_ROOT/bin/wine"; WINESERVER="$GPTK_ROOT/bin/wineserver"
      export WINEMSYNC=1 ;;
    *) echo "unknown lane $LANE" >&2; return 2 ;;
  esac
}

prefix_path() { echo "$DEV/prefixes/gfx-$1"; }

# System-wide free memory percentage (memory_pressure -Q).
mem_free_pct() { /usr/bin/memory_pressure -Q 2>/dev/null | sed -n 's/.*free percentage: \([0-9]*\)%.*/\1/p'; }

# Block (up to 10 min) while free memory is below 20 %.
wait_for_memory() {
  local i=0 f
  while :; do
    f=$(mem_free_pct); [ -z "$f" ] && return 0
    [ "$f" -ge 20 ] && return 0
    [ $i -ge 120 ] && { echo "WARN: memory still at ${f}% free after 10 min" >&2; return 0; }
    echo "waiting for memory (${f}% free)" >&2; sleep 5; i=$((i+1))
  done
}
