#!/bin/bash
# One fullscreen run of the best windowed-verified backend per API, under the shared GUI lock.
#   fullscreen.sh <api>     api = d3d11 | d3d9 | d3d12 | gl | vk
# The lock is taken right before the run and released right after (trap), so other spikes can interleave.
set -u
. "$(dirname "$0")/lib.sh"
RUN="bash $SPIKE/run.sh"
OVL="bash $SPIKE/overlay.sh"
F="--fullscreen --frames 240"
LOCK="$DEV/gui.lock"

lock()   { until mkdir "$LOCK" 2>/dev/null; do sleep 5; done; echo "# gui.lock acquired $(date +%T)"; }
unlock() { rmdir "$LOCK" 2>/dev/null && echo "# gui.lock released $(date +%T)"; }
trap unlock EXIT

case $1 in
d3d11) # stock DXMT v0.80 on the Sikarugir lane (directory overlay)
  $OVL sik clear; lock
  WINEDLLPATH_DXMT="$DXMT" WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=b" HARD_TIMEOUT=60 $RUN fs-sik-d3d11-dxmt sik d3d11tri.exe $F ;;
d3d9)  # wined3d Vulkan renderer on MoltenVK 1.4.2, Sikarugir lane
  $OVL sik clear; lock
  WINE_D3D_CONFIG="renderer=vulkan" VK_DRIVER_FILES="$MVK142_ICD" HARD_TIMEOUT=60 $RUN fs-sik-d3d9-wined3dvk sik d3d9tri.exe $F ;;
d3d12) # Wine's vkd3d on MoltenVK 1.4.2, Sikarugir lane (D3DMetal pending, VKD3D-Proton stopped)
  $OVL sik clear; lock
  VK_DRIVER_FILES="$MVK142_ICD" HARD_TIMEOUT=60 $RUN fs-sik-d3d12-vkd3d sik d3d12tri.exe $F ;;
gl)    # WineMetalGL 3.7.0, Sikarugir lane
  $OVL sik clear; $OVL sik apply "$WMGL/x86_64-windows" "$WMGL/i386-windows" opengl32.dll winemetalgl.dll; lock
  WINEDLLPATH="$WMGL" WINEDLLOVERRIDES="opengl32=n" HARD_TIMEOUT=60 $RUN fs-sik-gl-wmgl sik gltri.exe $F
  unlock; $OVL sik clear ;;
vk)    # winevulkan on MoltenVK 1.4.2, Sikarugir lane
  $OVL sik clear; lock
  VK_DRIVER_FILES="$MVK142_ICD" HARD_TIMEOUT=60 $RUN fs-sik-vk-mvk142 sik vktri.exe $F ;;
*) echo "usage: fullscreen.sh d3d11|d3d9|d3d12|gl|vk" >&2; exit 2 ;;
esac
