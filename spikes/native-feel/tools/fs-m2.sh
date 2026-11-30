#!/bin/bash
# fs-m2.sh: the single fullscreen D3D11 run of attempt 2. Launch model M2 (launcher posix_spawns the shim
# bundle's loader, which is its CFBundleExecutable), DXMT exclusive fullscreen, vsync on, 300 frames, Metal HUD
# log, activation via `open -b` once registered. Refuses to run while the screen is locked or memory is low.
. "$(dirname "$0")/../env.sh"
if "$SPK/sess" | grep -q 'ScreenIsLocked=1'; then echo "screen locked; not running"; exit 1; fi
free=$(memory_pressure -Q | awk -F': ' '/free percentage/ {print $2+0}')
[ "${free:-0}" -lt 20 ] && { echo "memory free ${free}% < 20%; not running"; exit 1; }
GAME_ARGS="d3d11tri.exe --fullscreen --frames 300" EXTRA_ENV="MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1" \
  KICK=2 SNAP_DELAY=1.2 HARD_TIMEOUT=50 WATCH=14 bash "$NF/tools/variant.sh" LoaderMain fs-m2-LoaderMain loader
bash "$REPO/spikes/graphics/hudstats.sh" "$SPK/logs/NF-LoaderMain.log"
