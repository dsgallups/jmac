#!/bin/bash
# The graphics backend matrix. Windowed runs only (fullscreen runs live in fullscreen.sh, under the GUI lock).
#   matrix.sh <group> [group...]
# Groups: up-base up-vk up-dxvkm up-dxvk31 up-dxmt up-vkd3dp up-wmgl gptk-base gptk-dxmt gptk-dxmt080 gptk-dxvk gptk-wmgl
set -u
. "$(dirname "$0")/lib.sh"
RUN="bash $SPIKE/run.sh"
OVL="bash $SPIKE/overlay.sh"
W="--frames 600"                 # windowed, vsync on, 1280x720
NV="--frames 1200 --vsync 0"     # windowed, vsync off (throughput)
G="$GPTK_ROOT/.."                # Libraries/
DXVKM32="$DXVKM/x32"; DXVKM64="$DXVKM/x64"
D3D11_OVR="d3d11,dxgi,d3d10core=n,b"

stop() { bash "$SPIKE/wenv.sh" "$1" '"$WINESERVER" -k 2>/dev/null; "$WINESERVER" -w 2>/dev/null; true'; }

group() {
case $1 in
up-base)   # Wine's own backends: wined3d (GL), vkd3d, winemac GL
  $OVL up clear
  $RUN up-d3d11-wined3d     up d3d11tri.exe   $W
  $RUN up-d3d11-wined3d-32  up d3d11tri32.exe $W
  $RUN up-d3d9-wined3d      up d3d9tri.exe    $W
  $RUN up-d3d9-wined3d-nv   up d3d9tri.exe    $NV
  $RUN up-d3d9-wined3d-32   up d3d9tri32.exe  $W
  $RUN up-d3d9-wined3d-32ff up d3d9tri32.exe  $W --ff
  WINE_D3D_CONFIG="renderer=vulkan" $RUN up-d3d9-wined3dvk up d3d9tri.exe $W
  $RUN up-d3d12-vkd3d       up d3d12tri.exe   $W
  $RUN up-d3d12-vkd3d-nv    up d3d12tri.exe   $NV
  $RUN up-d3d12-vkd3d-32    up d3d12tri32.exe $W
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
  $RUN up-vk-mvk140-32      up vktri32.exe $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142    up vktri.exe   $W
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142-nv up vktri.exe   $NV
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-vk-mvk142-32 up vktri32.exe $W
  VK_DRIVER_FILES="$KK_ICD"     $RUN up-vk-kk        up vktri.exe   --frames 60
  ;;
up-dxvkm)  # DXVK-macOS 1.10.3 (20230507 archive: has d3d9 + dxgi) on MoltenVK
  $OVL up clear
  $OVL up apply "$DXVKM64" "$DXVKM32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm     up d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm-nv  up d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm-32  up d3d11tri32.exe $W
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-mvk142    up d3d11tri.exe $W
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-mvk142-nv up d3d11tri.exe $NV
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm      up d3d9tri.exe    $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-nv   up d3d9tri.exe    $NV
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-32   up d3d9tri32.exe  $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-32ff up d3d9tri32.exe  $W --ff
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-ex   up d3d9tri.exe    $W --ex
  WINEDLLOVERRIDES="d3d9=n,b" VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d9-dxvkm-mvk142 up d3d9tri.exe $W
  $OVL up clear
  ;;
up-dxvk31) # upstream DXVK 3.1 / 3.1.1 on MoltenVK (KosmicKrisp cannot load into x86_64 Wine)
  $OVL up clear
  $OVL up apply "$DXVK31/x64" "$DXVK31/x32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvk31        up d3d11tri.exe --frames 60
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvk31-mvk142 up d3d11tri.exe --frames 60
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$KK_ICD" $RUN up-d3d11-dxvk31-kk up d3d11tri.exe --frames 60
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvk31         up d3d9tri.exe  --frames 60
  $OVL up clear
  $OVL up apply "$DXVK311/x64" "$DXVK311/x32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvk311-mvk142 up d3d11tri.exe --frames 60
  $OVL up clear
  ;;
up-dxmt)   # negative control: DXMT on a Wine without macdrv_functions
  $OVL up clear
  $OVL up apply "$DXMT/x86_64-windows" "$DXMT/i386-windows" d3d11.dll dxgi.dll d3d10core.dll winemetal.dll
  WINEDLLPATH="$DXMT" WINEDLLOVERRIDES="$D3D11_OVR" $RUN up-d3d11-dxmt up d3d11tri.exe --frames 60
  $OVL up clear
  ;;
up-vkd3dp) # VKD3D-Proton-MacOS 4.8 (x86_64 only) with its own MoltenVK + Metal Shader Converter
  $OVL up clear
  $OVL up apply "$VKD3DP/x86_64-windows" - d3d12.dll d3d12core.dll dxgi.dll d3d11.dll d3d10core.dll
  export VK_DRIVER_FILES="$VKD3DP_MVK/MoltenVK_icd.json"
  WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b" $RUN up-d3d12-vkd3dp    up d3d12tri.exe $W
  WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b" $RUN up-d3d12-vkd3dp-nv up d3d12tri.exe $NV
  WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b" $RUN up-d3d11-vkd3dp-dxvk up d3d11tri.exe $W
  unset VK_DRIVER_FILES
  $OVL up clear
  ;;
up-wmgl)   # WineMetalGL 3.7.0: new builtin via WINEDLLPATH + forwarding opengl32.dll in system32/syswow64
  $OVL up clear
  $OVL up apply "$WMGL/x86_64-windows" "$WMGL/i386-windows" opengl32.dll
  export WINEDLLPATH="$WMGL"
  WINEDLLOVERRIDES="opengl32=n" $RUN up-gl-wmgl        up gltri.exe   $W
  WINEDLLOVERRIDES="opengl32=n" $RUN up-gl-wmgl-nv     up gltri.exe   $NV
  WINEDLLOVERRIDES="opengl32=n" $RUN up-gl-wmgl-46     up gltri.exe   $W --glver 4.6
  WINEDLLOVERRIDES="opengl32=n" $RUN up-gl-wmgl-32     up gltri32.exe $W
  WINEDLLOVERRIDES="opengl32=n" $RUN up-gl-wmgl-32compat up gltri32.exe $W --gl compat
  unset WINEDLLPATH
  $OVL up clear
  ;;
up-msmvk)  # the patched MoltenVK 1.4.3 from VKD3D-Proton-MacOS 4.8 under the DXVK builds that stock MoltenVK rejects
  $OVL up clear
  export VK_DRIVER_FILES="$VKD3DP_MVK/MoltenVK_icd.json"
  $RUN up-vk-msmvk up vktri.exe $W
  $RUN up-vk-msmvk-32 up vktri32.exe $W
  $OVL up apply "$DXVKM64" "$DXVKM32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-msmvk    up d3d9tri.exe   $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvkm-msmvk-32 up d3d9tri32.exe $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvkm-msmvk   up d3d11tri.exe  $W
  $OVL up clear
  $OVL up apply "$DXVK311/x64" "$DXVK311/x32" d3d11.dll dxgi.dll d3d10core.dll d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvk311-msmvk    up d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN up-d3d11-dxvk311-msmvk-32 up d3d11tri32.exe $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvk311-msmvk     up d3d9tri.exe    $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN up-d3d9-dxvk311-msmvk-32  up d3d9tri32.exe  $W
  unset VK_DRIVER_FILES
  $OVL up clear
  ;;
up-32mvk142) # 32-bit paths that failed on MoltenVK 1.4.0, retried on 1.4.2
  $OVL up clear
  VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d12-vkd3d-32-mvk142 up d3d12tri32.exe $W
  $OVL up apply "$DXVKM64" "$DXVKM32" d3d11.dll dxgi.dll d3d10core.dll
  WINEDLLOVERRIDES=$D3D11_OVR VK_DRIVER_FILES="$MVK142_ICD" $RUN up-d3d11-dxvkm-32-mvk142b up d3d11tri32.exe $W
  $OVL up clear
  ;;
gptk-base)
  $OVL gptk clear
  $RUN gptk-d3d11-wined3d   gptk d3d11tri.exe   --frames 60
  $RUN gptk-d3d9-wined3d    gptk d3d9tri.exe    $W
  $RUN gptk-d3d9-wined3d-32 gptk d3d9tri32.exe  $W
  $RUN gptk-d3d12-vkd3d     gptk d3d12tri.exe   $W
  $RUN gptk-d3d12-vkd3d-32  gptk d3d12tri32.exe $W
  $RUN gptk-gl              gptk gltri.exe      $W
  $RUN gptk-gl-32           gptk gltri32.exe    $W
  $RUN gptk-vk              gptk vktri.exe      $W
  $RUN gptk-vk-nv           gptk vktri.exe      $NV
  $RUN gptk-vk-32           gptk vktri32.exe    $W
  ;;
gptk-dxmt) # DXMT as bundled in winecx-gptk 4.8.1 (runtime's winemetal.{dll,so} + Libraries/DXMT PE DLLs)
  $OVL gptk clear
  $OVL gptk apply "$G/DXMT/x64" "$G/DXMT/x32" d3d11.dll dxgi.dll d3d10core.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt     gptk d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-nv  gptk d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-32  gptk d3d11tri32.exe $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-32nv gptk d3d11tri32.exe $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-blt gptk d3d11tri.exe   $W --swap blt
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxmt-fl10 gptk d3d11tri.exe  $W --maxfl 10_0 --profile 4_0
  $OVL gptk clear
  ;;
gptk-dxvk) # DXVK 1.10.3 as bundled in winecx-gptk (d3d11/d3d10core/dxgi; no d3d9) + Gcenx d3d9
  $OVL gptk clear
  $OVL gptk apply "$G/DXVK/x64" "$G/DXVK/x32" d3d11.dll dxgi.dll d3d10core.dll
  $OVL gptk apply "$DXVKM64" "$DXVKM32" d3d9.dll
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk    gptk d3d11tri.exe   $W
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk-nv gptk d3d11tri.exe   $NV
  WINEDLLOVERRIDES=$D3D11_OVR $RUN gptk-d3d11-dxvk-32 gptk d3d11tri32.exe $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN gptk-d3d9-dxvkm    gptk d3d9tri.exe    $W
  WINEDLLOVERRIDES="d3d9=n,b" $RUN gptk-d3d9-dxvkm-32 gptk d3d9tri32.exe  $W
  $OVL gptk clear
  ;;
gptk-wmgl)
  $OVL gptk clear
  $OVL gptk apply "$WMGL/x86_64-windows" "$WMGL/i386-windows" opengl32.dll
  export WINEDLLPATH="$WMGL"
  WINEDLLOVERRIDES="opengl32=n" $RUN gptk-gl-wmgl    gptk gltri.exe   $W
  WINEDLLOVERRIDES="opengl32=n" $RUN gptk-gl-wmgl-46 gptk gltri.exe   $W --glver 4.6
  WINEDLLOVERRIDES="opengl32=n" $RUN gptk-gl-wmgl-32 gptk gltri32.exe $W
  unset WINEDLLPATH
  $OVL gptk clear
  ;;
*) echo "unknown group $1" >&2 ;;
esac
}

for g in "$@"; do
  echo "## group $g"
  group "$g"
  stop "${g%%-*}"
done
