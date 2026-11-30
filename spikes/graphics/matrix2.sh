#!/bin/bash
# The graphics backend matrix, second (post-crash) pass. Windowed only; fullscreen lives in fullscreen.sh.
#   matrix2.sh <group> [group...]
# Every case: hard timeout (run.sh), wineserver -k afterwards, <=300 frames (<=120 for experimental drivers).
# An experimental group stops at the first GPU-error signature (run.sh exit 10) or hard-timeout kill.
set -u
. "$(dirname "$0")/lib.sh"
RUN="bash $SPIKE/run.sh"
OVL="bash $SPIKE/overlay.sh"
W="--frames 300"                 # windowed 1280x720, vsync on
NV="--frames 300 --vsync 0"      # windowed, vsync off (throughput)
E="--frames 120"                 # experimental drivers
ENV="--frames 120 --vsync 0"
G="$GPTK_ROOT/.."                # Libraries/
DXVKM32="$DXVKM/x32"; DXVKM64="$DXVKM/x64"
D3D11_OVR="d3d11,dxgi,d3d10core=n,b"
MSMVK_ICD="$VKD3DP_MVK/MoltenVK_icd.json"

stop() { bash "$SPIKE/wenv.sh" "$1" '"$WINESERVER" -k 2>/dev/null; "$WINESERVER" -w 2>/dev/null; true'; }
leaks() { local n; n=$(pgrep -f 'wintomac-dev/(runtimes|prefixes)/(.*)(wine|\.exe)' 2>/dev/null | wc -l | tr -d ' '); echo "# leaked wine-ish processes (any spike): $n"; }

# xrun: experimental case; returns 1 (stop the driver) on GPU error or a hard-timeout kill.
xrun() {
  local out rc; out=$($RUN "$@"); rc=$?; echo "$out"
  [ $rc -eq 10 ] && { echo "# STOP: GPU error signature"; return 1; }
  echo "$out" | grep -q 'killed by hard timeout' && { echo "# STOP: hang (hard timeout)"; return 1; }
  return 0
}

group() {
case $1 in
up-base)   # Wine's own backends on the upstream lane: wined3d (GL), vkd3d, winemac GL, winevulkan
  $OVL up clear
  $RUN up-d3d11-wined3d     up d3d11tri.exe   --frames 60
  $RUN up-d3d11-wined3d-32  up d3d11tri32.exe --frames 60
  $RUN up-d3d9-wined3d      up d3d9tri.exe    $W
  $RUN up-d3d9-wined3d-nv   up d3d9tri.exe    $NV
  $RUN up-d3d9-wined3d-32   up d3d9tri32.exe  $W
  HARD_TIMEOUT=60 $RUN up-d3d9-wined3d-32ff up d3d9tri32.exe $W --ff --timeout 30
  WINE_D3D_CONFIG="renderer=vulkan" $RUN up-d3d9-wined3dvk up d3d9tri.exe $W
  $RUN up-d3d12-vkd3d       up d3d12tri.exe   $W
  $RUN up-d3d12-vkd3d-nv    up d3d12tri.exe   $NV
  $RUN up-d3d12-vkd3d-32    up d3d12tri32.exe --frames 60
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d12-vkd3d-32-mvk142 up d3d12tri32.exe --frames 60
  $RUN up-gl                up gltri.exe      $W
  $RUN up-gl-nv             up gltri.exe      $NV
  $RUN up-gl-32             up gltri32.exe    $W
  $RUN up-gl-32compat       up gltri32.exe    $W --gl compat
  $RUN up-gl-46             up gltri.exe      --frames 60 --glver 4.6
  ;;
up-vk)
  $OVL up clear
  $RUN up-vk-mvk140         up vktri.exe   $W
  $RUN up-vk-mvk140-nv      up vktri.exe   $NV
  $RUN up-vk-mvk140-32      up vktri32.exe --frames 60
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142    up vktri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142-nv up vktri.exe   $NV
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142-32 up vktri32.exe $W
  ;;
up-vk-kk)  # KosmicKrisp (SDK 1.4.363.0) into x86_64 Wine: expected to fail to load (arm64-only dylib)
  $OVL up clear
  VK_DRIVER_FILES="$KK_ICD" VK_LOADER_DEBUG=error,driver HARD_TIMEOUT=45 $RUN up-vk-kk up vktri.exe $E
  ;;
up-dxvkm)  # DXVK-macOS 1.10.3 (20230507 archive: has d3d9 + dxgi) on stock MoltenVK 1.4.0 (Gcenx lib) and 1.4.2
  $OVL up clear
  $OVL up apply "$DXVKM64" "$DXVKM32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm     up d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm-nv  up d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm-32  up d3d11tri32.exe --frames 60
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-mvk142    up d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-mvk142-nv up d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-mvk142-32 up d3d11tri32.exe $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm      up d3d9tri.exe    --frames 60
  WINEDLLOVERRIDES="d3d9=n,b" VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d9-dxvkm-mvk142    up d3d9tri.exe   --frames 60
  WINEDLLOVERRIDES="d3d9=n,b" VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d9-dxvkm-mvk142-32 up d3d9tri32.exe --frames 60
  $OVL up clear
  ;;
up-msmvk)  # the MoltenVK 1.4.3 fork shipped with VKD3D-Proton-MacOS 4.8 (geometry shader emulation) under DXVK-macOS
  $OVL up clear
  export VK_DRIVER_FILES="$MSMVK_ICD"
  xrun up-vk-msmvk    up vktri.exe   $E || return
  xrun up-vk-msmvk-32 up vktri32.exe $E || return
  $OVL up apply "$DXVKM64" "$DXVKM32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvkm-msmvk     up d3d9tri.exe   $E   || { $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvkm-msmvk-nv  up d3d9tri.exe   $ENV || { $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvkm-msmvk-32  up d3d9tri32.exe $E   || { $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvkm-msmvk-32ff up d3d9tri32.exe $E --ff || { $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvkm-msmvk-ex  up d3d9tri.exe   $E --ex || { $OVL up clear; return; }
  WINEDLLOVERRIDES=$D3D11_OVR xrun up-d3d11-dxvkm-msmvk    up d3d11tri.exe  $E   || { $OVL up clear; return; }
  unset VK_DRIVER_FILES
  $OVL up clear
  ;;
up-dxvk31) # upstream DXVK 3.1.1 (x64/x32) on stock MoltenVK 1.4.2 (expected: refuses, no geometryShader) then on the fork
  $OVL up clear
  $OVL up apply "$DXVK311/x64" "$DXVK311/x32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" HARD_TIMEOUT=45 $RUN up-d3d11-dxvk311-mvk142 up d3d11tri.exe $E
  WINEDLLOVERRIDES="d3d9=n,b" VK_DRIVER_FILES="$MVK142_ICD" HARD_TIMEOUT=45 $RUN up-d3d9-dxvk311-mvk142  up d3d9tri.exe  $E
  export VK_DRIVER_FILES="$MSMVK_ICD"
  WINEDLLOVERRIDES=$D3D11_OVR xrun up-d3d11-dxvk311-msmvk     up d3d11tri.exe   $E   || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES=$D3D11_OVR xrun up-d3d11-dxvk311-msmvk-nv  up d3d11tri.exe   $ENV || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES=$D3D11_OVR xrun up-d3d11-dxvk311-msmvk-32  up d3d11tri32.exe $E   || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvk311-msmvk      up d3d9tri.exe    $E   || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d9=n,b" xrun up-d3d9-dxvk311-msmvk-32   up d3d9tri32.exe  $E   || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  unset VK_DRIVER_FILES
  $OVL up clear
  ;;
up-vkd3dp) # VKD3D-Proton-MacOS 4.8 (x86_64 only) with its own MoltenVK fork + Metal Shader Converter
  $OVL up clear
  $OVL up apply "$VKD3DP/x86_64-windows" - d3d12.dll d3d12core.dll
  export VK_DRIVER_FILES="$MSMVK_ICD"
  WINEDLLOVERRIDES="d3d12,d3d12core=n,b" xrun up-d3d12-vkd3dp    up d3d12tri.exe $E   || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d12,d3d12core=n,b" xrun up-d3d12-vkd3dp-nv up d3d12tri.exe $ENV || { unset VK_DRIVER_FILES; $OVL up clear; return; }
  WINEDLLOVERRIDES="d3d12,d3d12core=n,b" HARD_TIMEOUT=45 xrun up-d3d12-vkd3dp-32 up d3d12tri32.exe --frames 30 || true
  unset VK_DRIVER_FILES
  $OVL up clear
  ;;
up-dxmt)   # negative control: DXMT v0.80 on a Wine without macdrv_functions
  $OVL up clear
  $OVL up apply "$DXMT/x86_64-windows" - d3d11.dll dxgi.dll d3d10core.dll winemetal.dll
  WINEDEBUG="+loaddll" WINEDLLPATH="$DXMT" WINEDLLOVERRIDES="$D3D11_OVR" $RUN up-d3d11-dxmt up d3d11tri.exe --frames 30
  $OVL up clear
  ;;
gptk-base)
  $OVL gptk clear
  $RUN gptk-d3d11-wined3d   gptk d3d11tri.exe   --frames 60
  $RUN gptk-d3d9-wined3d    gptk d3d9tri.exe    $W
  $RUN gptk-d3d9-wined3d-32 gptk d3d9tri32.exe  $W
  $RUN gptk-d3d12-vkd3d     gptk d3d12tri.exe   $W
  $RUN gptk-d3d12-vkd3d-32  gptk d3d12tri32.exe --frames 60
  $RUN gptk-gl              gptk gltri.exe      $W
  $RUN gptk-gl-32           gptk gltri32.exe    $W
  $RUN gptk-vk              gptk vktri.exe      $W
  $RUN gptk-vk-nv           gptk vktri.exe      $NV
  $RUN gptk-vk-32           gptk vktri32.exe    $W
  ;;
gptk-dxmt) # DXMT as bundled in winecx-gptk 4.8.1 (runtime's winemetal.{dll,so} + Libraries/DXMT native PE DLLs)
  $OVL gptk clear
  $OVL gptk apply "$G/DXMT/x64" "$G/DXMT/x32" d3d11.dll dxgi.dll d3d10core.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt      gptk d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-nv   gptk d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-32   gptk d3d11tri32.exe $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-32nv gptk d3d11tri32.exe $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-blt  gptk d3d11tri.exe   $W --swap blt
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-fl10 gptk d3d11tri.exe   $W --maxfl 10_0 --profile 4_0
  $OVL gptk clear
  ;;
gptk-dxvk) # DXVK 1.10.3 as bundled in winecx-gptk (d3d11/d3d10core/dxgi) on its MoltenVK 1.4.2, + Gcenx d3d9
  $OVL gptk clear
  $OVL gptk apply "$G/DXVK/x64" "$G/DXVK/x32" d3d11.dll dxgi.dll d3d10core.dll
  $OVL gptk apply "$DXVKM64" "$DXVKM32" d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk    gptk d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk-nv gptk d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk-32 gptk d3d11tri32.exe $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN gptk-d3d9-dxvkm    gptk d3d9tri.exe    --frames 60
  WINEDLLOVERRIDES="d3d9=n,b" $RUN gptk-d3d9-dxvkm-32 gptk d3d9tri32.exe  --frames 60
  $OVL gptk clear
  ;;
sik-base)  # Sikarugir 11.0_1 (CX primary) with Gcenx 11.21 lib/ as dylib provider; Wine's own backends
  $OVL sik clear
  $RUN sik-d3d9-wined3d     sik d3d9tri.exe    $W
  $RUN sik-d3d9-wined3d-32  sik d3d9tri32.exe  $W
  $RUN sik-d3d11-wined3d    sik d3d11tri.exe   --frames 30
  $RUN sik-gl               sik gltri.exe      $W
  $RUN sik-vk-default       sik vktri.exe      $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-vk-mvk142    sik vktri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-vk-mvk142-32 sik vktri32.exe $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-d3d12-vkd3d-mvk142 sik d3d12tri.exe $W
  ;;
sik-dxmt-probe) # does WINEDLLPATH_DXMT (Sikarugir ntdll) let stock DXMT v0.80 builtins win over Wine's d3d11? (no prefix changes)
  $OVL sik clear
  WINEDEBUG="+loaddll" WINEDLLPATH_DXMT="$DXMT" WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-probe sik d3d11tri.exe --frames 60
  ;;
sik-dxmt)  # stock DXMT v0.80 via WINEDLLPATH_DXMT (directory overlay; nothing copied into the prefix or runtime)
  $OVL sik clear
  export WINEDLLPATH_DXMT="$DXMT"
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt      sik d3d11tri.exe   $W
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-nv   sik d3d11tri.exe   $NV
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-32   sik d3d11tri32.exe $W
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-32nv sik d3d11tri32.exe $NV
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-fl10 sik d3d11tri.exe   $W --maxfl 10_0 --profile 4_0
  WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" $RUN sik-d3d11-dxmt-blt sik d3d11tri.exe $W --swap blt
  unset WINEDLLPATH_DXMT
  ;;
sik-dxvk)  # DXVK-macOS repack-builtin (d3d11/d3d10core) via WINEDLLPATH_DXVK on MoltenVK 1.4.2
  $OVL sik clear
  export WINEDLLPATH_DXVK="$DXVKM_BUILTIN" VK_DRIVER_FILES="$MVK142_ICD"
  WINEDEBUG="+loaddll" WINEDLLOVERRIDES="d3d11,d3d10core=b" $RUN sik-d3d11-dxvkm-probe sik d3d11tri.exe --frames 60
  WINEDLLOVERRIDES="d3d11,d3d10core=b" $RUN sik-d3d11-dxvkm    sik d3d11tri.exe   $W
  WINEDLLOVERRIDES="d3d11,d3d10core=b" $RUN sik-d3d11-dxvkm-32 sik d3d11tri32.exe $W
  unset WINEDLLPATH_DXVK VK_DRIVER_FILES
  ;;
wvk)       # wined3d's Vulkan renderer (WINE_D3D_CONFIG=renderer=vulkan) on all three lanes, D3D9 and D3D11
  export WINE_D3D_CONFIG="renderer=vulkan"
  $OVL up clear
  $RUN up-d3d9-wined3dvk-32      up d3d9tri32.exe  $W
  $RUN up-d3d9-wined3dvk-32ff    up d3d9tri32.exe  $W --ff
  $RUN up-d3d9-wined3dvk-ex      up d3d9tri.exe    $W --ex
  $RUN up-d3d9-wined3dvk-nv      up d3d9tri.exe    $NV
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d9-wined3dvk-mvk142    up d3d9tri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d9-wined3dvk-mvk142-32 up d3d9tri32.exe $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-wined3dvk-mvk142    up d3d11tri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-wined3dvk-mvk142-32 up d3d11tri32.exe $W
  $OVL gptk clear
  $RUN gptk-d3d9-wined3dvk       gptk d3d9tri.exe   $W
  $RUN gptk-d3d9-wined3dvk-32    gptk d3d9tri32.exe $W
  $RUN gptk-d3d11-wined3dvk      gptk d3d11tri.exe  $W
  $OVL sik clear
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-d3d9-wined3dvk     sik d3d9tri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-d3d9-wined3dvk-32  sik d3d9tri32.exe $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN sik-d3d11-wined3dvk    sik d3d11tri.exe  $W
  unset WINE_D3D_CONFIG
  ;;
wmgl)      # WineMetalGL 3.7.0: winemetalgl builtin via WINEDLLPATH + opengl32.dll (native forwarder) AND winemetalgl.dll in system32/syswow64
  for L in up gptk sik; do
    $OVL $L clear
    $OVL $L apply "$WMGL/x86_64-windows" "$WMGL/i386-windows" opengl32.dll winemetalgl.dll
    export WINEDLLPATH="$WMGL"
    WINEDLLOVERRIDES="opengl32=n" xrun $L-gl-wmgl        $L gltri.exe   $E || break
    WINEDLLOVERRIDES="opengl32=n" xrun $L-gl-wmgl-nv     $L gltri.exe   $ENV || break
    WINEDLLOVERRIDES="opengl32=n" xrun $L-gl-wmgl-46     $L gltri.exe   $E --glver 4.6 || break
    WINEDLLOVERRIDES="opengl32=n" xrun $L-gl-wmgl-32     $L gltri32.exe $E || break
    WINEDLLOVERRIDES="opengl32=n" xrun $L-gl-wmgl-32compat $L gltri32.exe $E --gl compat || break
    unset WINEDLLPATH
    $OVL $L clear
    stop $L
  done
  unset WINEDLLPATH; for L in up gptk sik; do $OVL $L clear; done
  ;;
sik-d3dm)  # PENDING: D3DMetal (user-imported GPTK) on the Sikarugir lane. Needs $D3DM_IMPORT/redist/lib/{external,wine}
  # imported unmodified from the user's own Evaluation_environment_for_Windows_games_<ver>.dmg (see docs/spikes/02-graphics.md).
  D3DM_IMPORT="${D3DM_IMPORT:-$DEV/addons/d3dmetal/current}"
  if [ ! -f "$D3DM_IMPORT/redist/lib/external/libd3dshared.dylib" ]; then
    echo "SKIP sik-d3dm: no GPTK import at $D3DM_IMPORT (pending user import)"; return
  fi
  $OVL sik clear
  export WINEDLLPATH_D3DMETAL="$D3DM_IMPORT/redist/lib/wine"
  export CX_APPLEGPTK_LIBD3DSHARED_PATH="$D3DM_IMPORT/redist/lib/external/libd3dshared.dylib"
  export EXTRA_DYLD_FALLBACK="$D3DM_IMPORT/redist/lib/external"   # lane_env prepends it to the Gcenx lib/ provider
  export WINEESYNC=1 WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,d3d10,dxgi=b"
  WINEDEBUG="+loaddll" xrun sik-d3d12-d3dm-probe sik d3d12tri.exe --frames 60 || return
  xrun sik-d3d12-d3dm      sik d3d12tri.exe   $W  || return
  xrun sik-d3d12-d3dm-nv   sik d3d12tri.exe   $NV || return
  xrun sik-d3d11-d3dm      sik d3d11tri.exe   $W  || return
  HARD_TIMEOUT=45 xrun sik-d3d12-d3dm-32 sik d3d12tri32.exe --frames 30 || true   # expected FAIL: x64-only
  unset WINEDLLPATH_D3DMETAL CX_APPLEGPTK_LIBD3DSHARED_PATH WINEESYNC WINEDLLOVERRIDES EXTRA_DYLD_FALLBACK
  ;;
*) echo "unknown group $1" >&2 ;;
esac
}

for g in "$@"; do
  echo "## group $g  (mem free $(mem_free_pct)%)"
  group "$g"
  case $g in wvk|wmgl) stop up; stop gptk; stop sik ;; *) stop "${g%%-*}" ;; esac
  leaks
done
