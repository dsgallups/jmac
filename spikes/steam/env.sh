# SUPERSEDED by sik.sh (second attempt). Kept for the crashed first attempt's dappermint runs (prefix steam-cx26).
# Source from bash: `source spikes/steam/env.sh`. CX-lane env for the Steam prefix spike.
# STEAM_RT=sikarugir  -> Sikarugir WS12WineSikarugir11.0_1 (CX-lane primary; needs SikarugirAppWine11=1, which this file lacks: use sik.sh)
# STEAM_RT=winecx     -> dappermint winecx-gptk runtime-v4.8.1 (CX 26.3 on Wine 11.19; CX-lane fallback) [default]
DEV="$HOME/Library/Application Support/wintomac-dev"
case "${STEAM_RT:-winecx}" in
  sikarugir)
    RT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
    # Sikarugir ships no dylibs; borrow the Gcenx 11.21 lib/.
    export DYLD_FALLBACK_LIBRARY_PATH="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
    export WINEPREFIX="${WINEPREFIX:-$DEV/prefixes/steam-spike}"
    ;;
  winecx)
    RT="$DEV/runtimes/winecx-gptk-4.8.1/Libraries/Wine"
    export WINEPREFIX="${WINEPREFIX:-$DEV/prefixes/steam-cx26}"
    ;;
esac
WINE="$RT/bin/wine"
WINESERVER="$RT/bin/wineserver"
export WINEMSYNC="${WINEMSYNC-1}"
export WINEDLLOVERRIDES="${WINEDLLOVERRIDES:-winemenubuilder.exe=d;mshtml=d}"
export WINEDEBUG="${WINEDEBUG:-fixme-all}"
export LC_ALL=en_US.UTF-8
STEAM_DIR="$WINEPREFIX/drive_c/Program Files (x86)/Steam"
LOGS="$DEV/logs/steam-spike"
mkdir -p "$LOGS"

# Run a command with a scrubbed environment: Wine copies the whole host env into the Windows
# env block (visible to steam.exe, its crash dumps and every game), so never inherit it.
run_clean() {
  env -i HOME="$HOME" USER="$USER" LOGNAME="$USER" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
    TMPDIR="${TMPDIR:-/tmp}" LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 \
    WINEPREFIX="$WINEPREFIX" WINEMSYNC="$WINEMSYNC" WINEDLLOVERRIDES="$WINEDLLOVERRIDES" WINEDEBUG="$WINEDEBUG" \
    ${DYLD_FALLBACK_LIBRARY_PATH:+DYLD_FALLBACK_LIBRARY_PATH="$DYLD_FALLBACK_LIBRARY_PATH"} \
    ${WINEESYNC:+WINEESYNC="$WINEESYNC"} "$@"
}
