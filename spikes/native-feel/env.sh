# Source from bash: CX-lane env used by every native-feel spike run.
#
# CX lane for this spike = dappermint winecx-gptk runtime-v4.8.1 (CrossOver 26.3 on Wine 11.19),
# APFS-cloned to $SPK/cx-gptk with stock DXMT v0.80 overlaid as builtins (x86_64-windows,
# i386-windows, x86_64-unix/winemetal.so). The primary CX engine (Sikarugir 11.0_1) needs Gcenx dylibs
# plus SikarugirAppWine11=1 (docs/spikes/01-runtime.md Q1); cxg was kept so both attempts compare.
DEV="$HOME/Library/Application Support/wintomac-dev"
SPK="$DEV/spike-native-feel"
REPO="$HOME/repo/wintomac"
NF="$REPO/spikes/native-feel"
RES="$NF/results"
export WINE_ROOT="$SPK/cx-gptk"
export WINE="$WINE_ROOT/bin/wine"
export WINESERVER_BIN="$WINE_ROOT/bin/wineserver"
export WINEPREFIX="$DEV/prefixes/native-feel"
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="mscoree,mshtml=d;winemenubuilder.exe=d"
export WINEMSYNC=1
TESTAPPS="$REPO/spikes/testapps/bin"
APPS="$SPK/apps"
mkdir -p "$RES" "$APPS"
gui_lock()   { until mkdir "$DEV/gui.lock" 2>/dev/null; do sleep 5; done; }
gui_unlock() { rmdir "$DEV/gui.lock" 2>/dev/null || true; }
wine_kill()  { "$WINESERVER_BIN" -k 2>/dev/null || true; }
