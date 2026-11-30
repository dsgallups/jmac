#!/bin/bash
# Run a bash snippet with a lane's env loaded: WINE, WINESERVER, WINEPREFIX (gfx-<lane>) exported.
#   wenv.sh <lane> '<bash snippet using "$WINE" etc.>'
set -u
. "$(dirname "$0")/lib.sh"
lane_env "$1" || exit 2
export WINE WINESERVER LANE DEV REPO BIN SPIKE RES R UP_ROOT SIK_ROOT GPTK_ROOT DXMT DXVKM DXVKM_BUILTIN \
  DXVK31 DXVK311 MVK142_ICD KK_ICD VKD3DP VKD3DP_MVK WMGL BASE_OVERRIDES
export WINEPREFIX; WINEPREFIX=$(prefix_path "${PREFIX_LANE:-$1}")
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="$BASE_OVERRIDES${WINEDLLOVERRIDES:+;$WINEDLLOVERRIDES}"
shift
eval "$1"
