#!/bin/bash
# Spike 03 Q1 (docs/spikes/03-steam.md): Windows Steam client on the CX-lane primary runtime
# (Sikarugir WS12WineSikarugir11.0_1 + Gcenx 11.21 lib/ as dylib provider).
#
#   sik.sh boot                       fresh prefix + wineboot (hard timeout)
#   sik.sh install                    SteamSetup.exe /S (hard timeout)
#   sik.sh run NAME SECS [steam args] start steam.exe, observe for SECS, then wineserver -k
#   sik.sh kill                       wineserver -k for this prefix
#
# Every Wine command runs under `env -i` with a minimal env, a hard timeout, from an empty cwd.
# Env knobs: STEAM_ENV="K=V ..." adds variables to steam.exe's env only.
set -u
DEV="$HOME/Library/Application Support/wintomac-dev"
HERE="$(cd "$(dirname "$0")" && pwd)"
RT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
LIBS="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
PFX="${PFX:-$DEV/prefixes/steam-sik}"   # override to work on an APFS clone
LOGS="$DEV/logs/steam-sik"
CWD0="$DEV/spike-steam/cwd"
SETUP="$DEV/downloads/steamsetup/SteamSetup.exe"
STEAM_DIR="$PFX/drive_c/Program Files (x86)/Steam"
mkdir -p "$LOGS" "$CWD0"

# hard timeout: exec form that also works for a single argument containing spaces
to() { local s="$1"; shift; /usr/bin/perl -e 'alarm shift; exec {$ARGV[0]} @ARGV or die "exec: $!"' "$s" "$@"; }

w() { # w SECS [VAR=VAL ...] -- cmd args...   (minimal env, hard timeout, empty cwd)
  local secs="$1"; shift
  # SikarugirAppWine11: Sikarugir's ntdll.so _exit(1)s without it (found by the runtime spike).
  local -a e=(HOME="$HOME" USER="$USER" LOGNAME="$USER" TMPDIR="${TMPDIR:-/tmp}"
    LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 PATH="$RT/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    WINEPREFIX="$PFX" WINEDEBUG="${WINEDEBUG:-fixme-all}" WINEMSYNC=1
    WINEDLLOVERRIDES="winemenubuilder.exe=d" SikarugirAppWine11=1
    DYLD_FALLBACK_LIBRARY_PATH="$LIBS:/usr/lib")
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do e+=("$1"); shift; done
  shift
  # perl (the timeout) must come BEFORE env -i: SIP strips DYLD_* when exec'ing a protected binary
  # like /usr/bin/perl, so env -i must be the last hop before wine.
  (cd "$CWD0" && exec /usr/bin/perl -e 'alarm shift; exec {$ARGV[0]} @ARGV or die "exec: $!"' "$secs" /usr/bin/env -i "${e[@]}" "$@")
}
wserver_kill() {
  (cd "$CWD0" && /usr/bin/perl -e 'alarm 20; exec {$ARGV[0]} @ARGV' /usr/bin/env -i HOME="$HOME" WINEPREFIX="$PFX" \
     PATH="$RT/bin:/usr/bin:/bin" DYLD_FALLBACK_LIBRARY_PATH="$LIBS:/usr/lib" SikarugirAppWine11=1 \
     "$RT/bin/wineserver" -k) >/dev/null 2>&1
  sleep 2
  pgrep -f "$PFX" >/dev/null && pkill -9 -f "$PFX"
  true
}
procs() { ps -axo pid=,rss=,pcpu=,command= | grep -E 'steam|C:\\|wineserver' | grep -v -E 'grep|sik\.sh' | awk '{printf "  %s rss_mb=%d cpu=%s %s\n",$1,$2/1024,$3,substr($0,index($0,$4),110)}'; }

case "${1:-}" in
  boot)
    wserver_kill; rm -rf "$PFX"
    t0=$(date +%s)
    w 150 -- "$RT/bin/wine" wineboot -i > "$LOGS/boot.log" 2>&1; rc=$?
    w 60 -- "$RT/bin/wineserver" -w >> "$LOGS/boot.log" 2>&1
    echo "boot rc=$rc secs=$(( $(date +%s) - t0 )) prefix_mb=$(du -sm "$PFX" | cut -f1)"
    ;;
  install)
    t0=$(date +%s)
    w 150 -- "$RT/bin/wine" "$SETUP" /S > "$LOGS/install.log" 2>&1; rc=$?
    echo "installer rc=$rc secs=$(( $(date +%s) - t0 ))"
    procs
    w 60 -- "$RT/bin/wineserver" -w >> "$LOGS/install.log" 2>&1 || wserver_kill
    ls "$STEAM_DIR" | head -40; du -sm "$STEAM_DIR" | cut -f1
    ;;
  run)
    name="$2"; secs="$3"; shift 3
    log="$LOGS/$name.log"
    # failsafe: even if this script dies, the prefix is stopped secs+30 s from now
    nohup bash -c "sleep $((secs + 30)); '$0' kill" >/dev/null 2>&1 &
    failsafe=$!
    echo "[$(date +%T)] steam.exe $* (observe ${secs}s) STEAM_ENV=${STEAM_ENV:-}" | tee "$log"
    # shellcheck disable=SC2086
    ( w "$((secs + 5))" ${STEAM_ENV:-} -- "$RT/bin/wine" "C:\\Program Files (x86)\\Steam\\steam.exe" "$@" >> "$log" 2>&1 ) &
    spid=$!
    t0=$(date +%s)
    while [ $(( $(date +%s) - t0 )) -lt "$secs" ]; do
      sleep 10
      n=$(pgrep -f 'steamwebhelper.exe' | wc -l | tr -d ' ')
      echo "[+$(( $(date +%s) - t0 ))s] steamwebhelper=$n steam.exe=$(pgrep -f 'Steam\\steam.exe' | wc -l | tr -d ' ') free%=$(memory_pressure -Q | awk -F': ' '/percentage/{print $2}')" | tee -a "$log.obs"
      if [ -n "${SAMPLE_AT:-}" ] && [ $(( $(date +%s) - t0 )) -ge "$SAMPLE_AT" ] && [ ! -f "$log.sample" ]; then
        bash "$HERE/sample.sh" "${SAMPLE_SECS:-30}" "$(basename "$PFX")" > "$log.sample" 2>&1 &
      fi
      if [ -n "${CDP_AT:-}" ] && [ $(( $(date +%s) - t0 )) -ge "$CDP_AT" ] && [ ! -f "$log.cdp" ]; then
        to 20 /usr/bin/python3 -I "$HERE/cdp_shot.py" list > "$log.cdp" 2>&1
        to 30 /usr/bin/python3 -I "$HERE/cdp_shot.py" shot "${CDP_TITLE:-Sign in}" "$LOGS/$name-cdp.png" >> "$log.cdp" 2>&1
      fi
      if [ -n "${SHOT_AT:-}" ] && [ $(( $(date +%s) - t0 )) -ge "$SHOT_AT" ] && [ ! -f "$log.windows" ]; then
        osascript -l JavaScript "$HERE/windows.js" wine > "$log.windows" 2>&1
        osascript -l JavaScript "$HERE/windows.js" steam >> "$log.windows" 2>&1
        # capture only the Wine windows themselves (never the whole screen): screencapture -l <windowid>
        awk -F'\t' '$3 == "wine" && $6 == "onscreen=true" && $5 == "layer=0" {print $1}' "$log.windows" | sort -u | while read -r wid; do
          screencapture -x -o -l "$wid" "$LOGS/$name-win$wid.png" 2>>"$log.windows"
        done
      fi
    done
    echo "--- processes at end"; procs | tee "$log.procs"
    wserver_kill
    wait "$spid" 2>/dev/null
    kill "$failsafe" 2>/dev/null
    echo "[$(date +%T)] stopped"
    ;;
  kill) wserver_kill ;;
  *) echo "usage: $0 boot|install|run NAME SECS [args]|kill" >&2; exit 2 ;;
esac
