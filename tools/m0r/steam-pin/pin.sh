#!/bin/bash
# WP-0R.4: fresh-install Steam pin with the non-live client build 1791918634 (docs/MILESTONES.md).
# Answers whether `-overridepackageurl` pins the client on a FRESH `SteamSetup.exe /S` install
# (ARCHITECTURE §12.2 step 9 "What is proven"), and which host stage 1 uses.
#
#   pin.sh all          prep + install + first-run + check, all under one wine.lock
#   pin.sh prep         new APFS clone of the settled Sikarugir template into $DEV/m0r/steam-pin/pfx
#   pin.sh install      SteamSetup.exe /S (sha256-verified first)                     [wine.lock]
#   pin.sh first-run    package server + first steam.exe -overridepackageurl, stop at login;
#                       one restart (same override) if the wineserver crashes         [wine.lock]
#   pin.sh check        the three acceptance gates + evidence ($DEV/m0r/steam-pin/evidence.txt)
#   pin.sh hold         optional: on a clone of pfx, write steam.cfg, start once WITHOUT the
#                       override, and check the pin holds (no update, still 1791918634) [wine.lock]
#   pin.sh kill         wineserver -k for the prefix + leak check                       [wine.lock]
#
# Rules kept here (MILESTONES "Safety rules", CLAUDE.md hard rules):
#   * every Wine command runs under wine.lock, with a hard deadline, cleared env, empty cwd;
#   * every run ends with wineserver -k, SIGKILL of our leftovers and a leak check while the lock
#     is still held; Wine output is capped (logcap) so orphaned clients cannot fill the disk;
#   * windowed only, never fullscreen (no gui.lock needed); nobody logs in: the run stops as soon
#     as Steam's login window is shown; never -cef-enable-debugging; tokens are never touched;
#   * outputs only under $DEV/m0r/steam-pin; the user's prefixes are only ever read (cloned).
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

FIRST_RUN_SECS="${FIRST_RUN_SECS:-240}"   # bootstrap ~43 s + login 6 s in spike 03; generous bound
LOGIN_GRACE_SECS="${LOGIN_GRACE_SECS:-6}" # after the login window: let steamui_login.txt flush
HOLD_SECS="${HOLD_SECS:-90}"
RESTARTS_AFTER_CRASH="${RESTARTS_AFTER_CRASH:-1}"
LOG_CAP_BYTES="${LOG_CAP_BYTES:-20000000}"  # per Wine log; the rest is counted and dropped
WATCHDOG_PID=""

# ---------------------------------------------------------------- lock + cleanup
locked=0        # 1 = we took wine.lock ourselves (we release it); 2 = a parent with-lock holds it
cleanup() {
  local rc=$?
  [ -n "$WATCHDOG_PID" ] && kill "$WATCHDOG_PID" 2>/dev/null
  stop_server
  if [ "$locked" != 0 ]; then
    wine_stop
    leak_check > "$OUT/leaks.txt" 2>&1 || { log "leak check FAILED (see $OUT/leaks.txt)"; rc=1; }
    [ "$locked" = 1 ] && wtm_unlock wine
    locked=0
  fi
  exit "$rc"
}
take_wine_lock() {
  [ "$locked" != 0 ] && return 0
  if wine_lock_held_by_parent; then
    note_lock_taken; locked=2
    log "wine.lock is held by our parent (cargo xtask with-lock, pid $WINTOMAC_DEV_WINE_LOCK_HELD)"
    return 0
  fi
  log "waiting for $DEV/wine.lock"
  wtm_lock wine || die "could not take wine.lock"
  note_lock_taken
  locked=1
  log "holding wine.lock"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

preflight() {
  [ -x "$RT/bin/wine" ] && [ -x "$RT/bin/wineserver" ] || die "Sikarugir runtime missing: $RT"
  [ -d "$LIBS" ] || die "dylib provider missing: $LIBS"
  local f; f=$(free_pct)
  [ "${f:-0}" -ge 20 ] || die "free memory ${f}% < 20% (ARCHITECTURE §19 harness rule)"
  mkdir -p "$OUT" "$CWD0"
}

# ---------------------------------------------------------------- prep
cmd_prep() {
  preflight
  take_wine_lock   # nobody may run Wine in the template (or our old prefix) while it is cloned
  if [ -e "$PFX" ]; then
    wine_stop
    log "removing previous $PFX"
    rm -rf "$PFX"
  fi
  rm -f "$OUT"/server.* "$OUT"/first-run.* "$OUT"/restart* "$OUT"/install.* "$OUT"/evidence.txt "$OUT"/timings.txt \
        "$OUT"/hold.* "$OUT"/leaks.txt
  local t0 t1
  if [ -f "$TEMPLATE/system.reg" ] && grep -q '^#arch=win64' "$TEMPLATE/system.reg" \
     && [ ! -e "$TEMPLATE/drive_c/Program Files (x86)/Steam" ]; then
    t0=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
    cp -c -R "$TEMPLATE" "$PFX" || die "APFS clone of $TEMPLATE failed"
    t1=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
    echo "prefix_source=clone:$TEMPLATE" > "$OUT/timings.txt"
    echo "clone_ms=$((t1 - t0))" >> "$OUT/timings.txt"
    log "cloned $TEMPLATE -> $PFX in $((t1 - t0)) ms"
  else
    log "template $TEMPLATE unusable; booting a fresh Sikarugir prefix instead"
    t0=$(date +%s)
    w 150 -- "$RT/bin/wine" wineboot -i > "$OUT/boot.log" 2>&1 || die "wineboot -i failed (see $OUT/boot.log)"
    w 60 -- "$RT/bin/wineserver" -w >> "$OUT/boot.log" 2>&1 || wine_stop
    echo "prefix_source=wineboot" > "$OUT/timings.txt"
    echo "boot_secs=$(( $(date +%s) - t0 ))" >> "$OUT/timings.txt"
  fi
  [ ! -e "$STEAM_DIR" ] || die "fresh prefix already contains Steam"
}

# ---------------------------------------------------------------- install
cmd_install() {
  preflight
  [ -d "$PFX/drive_c" ] || die "no prefix at $PFX (run: pin.sh prep)"
  [ ! -e "$STEAM_DIR/package" ] || die "Steam already bootstrapped in $PFX; run prep for a fresh clone"
  local got; got=$(shasum -a 256 "$SETUP" | cut -d' ' -f1)
  [ "$got" = "$SETUP_SHA256" ] || die "SteamSetup.exe sha256 $got != pinned $SETUP_SHA256"
  take_wine_lock
  local t0 rc; t0=$(date +%s)
  log "SteamSetup.exe /S"
  w 150 -- "$RT/bin/wine" "$SETUP" /S > "$OUT/install.log" 2>&1; rc=$?
  w 60 -- "$RT/bin/wineserver" -w >> "$OUT/install.log" 2>&1 || wine_stop
  echo "install_rc=$rc" >> "$OUT/timings.txt"
  echo "install_secs=$(( $(date +%s) - t0 ))" >> "$OUT/timings.txt"
  [ "$rc" -eq 0 ] || die "SteamSetup.exe /S exited $rc (see $OUT/install.log)"
  [ -f "$STEAM_DIR/steam.exe" ] || [ -f "$STEAM_DIR/Steam.exe" ] || die "no Steam.exe after install"
  ls "$STEAM_DIR" > "$OUT/install.files"
  echo "install_files=$(tr '\n' ' ' < "$OUT/install.files")" >> "$OUT/timings.txt"
  [ ! -e "$STEAM_LOGS/bootstrap_log.txt" ] || die "installer already started Steam (bootstrap_log exists)"
}

# package server: start_server / stop_server live in lib.sh

# ---------------------------------------------------------------- one bounded Steam run
# steam_run NAME SECS [steam.exe args…]: start steam.exe, poll the client's own log files, stop as
# soon as the login window is shown (+ grace), the wineserver crashes, or SECS pass. Never types
# anything anywhere. Returns 0 = login window shown, 2 = wineserver crashed, 1 = neither.
CRASH_PAT='Assertion failed:|err:sync:server_register_wait Failed|err:sync:server_remove_wait Failed'
steam_run() {
  local name="$1" secs="$2"; shift 2
  local log="$OUT/$name.wine.log" obs="$OUT/$name.obs"
  : > "$obs"; : > "$log"
  # Failsafe: even if this script is killed, the prefix is stopped secs+45 s from now.
  ( sleep $((secs + 45)); w 20 -- "$RT/bin/wineserver" -k >/dev/null 2>&1 ) &
  WATCHDOG_PID=$!
  local t0; t0=$(date +%s)
  echo "start_epoch=$t0" >> "$obs"
  log "steam.exe $* (bounded ${secs}s)"
  ( w $((secs + 5)) -- "$RT/bin/wine" 'C:\Program Files (x86)\Steam\steam.exe' "$@" 2>&1 \
      | logcap "$log" "$LOG_CAP_BYTES" ) &
  local spid=$! seen="" crash="" el rc=1 wh="$STEAM_LOGS/webhelper.txt" wh0 whn
  # Only lines written by this run count (a re-run's webhelper.txt already shows an old window).
  wh0=$( [ -f "$wh" ] && wc -l < "$wh" | tr -d ' ' || echo 0)
  while :; do
    sleep 2
    el=$(( $(date +%s) - t0 ))
    if grep -Eq -m1 "$CRASH_PAT" "$log"; then
      crash=$el
      echo "wineserver_crash_s=$el" >> "$obs"
      grep -E -m3 -n "$CRASH_PAT" "$log" | sed 's/^/wineserver_crash_line=/' >> "$obs"
      log "wineserver crashed after ${el}s: $(grep -E -m1 "$CRASH_PAT" "$log")"
      break
    fi
    whn=$( [ -f "$wh" ] && wc -l < "$wh" | tr -d ' ' || echo 0)
    [ "$whn" -lt "$wh0" ] && wh0=0                       # rotated or truncated by Steam
    if [ -z "$seen" ] && [ "$whn" -gt "$wh0" ] \
       && tail -n +"$((wh0 + 1))" "$wh" | grep -q "'Sign in to': WasHidden 0"; then
      seen=$el
      echo "login_window_seen_s=$el" >> "$obs"
      log "login window shown after ${el}s; stopping in ${LOGIN_GRACE_SECS}s (nobody logs in)"
    fi
    if [ -n "$seen" ] && [ $((el - seen)) -ge "$LOGIN_GRACE_SECS" ]; then break; fi
    if [ "$el" -ge "$secs" ]; then echo "deadline_hit=1" >> "$obs"; log "deadline ${secs}s reached"; break; fi
    if [ $((el % 10)) -lt 2 ]; then
      echo "t=${el}s webhelpers=$(pgrep -f steamwebhelper.exe | wc -l | tr -d ' ') free=$(free_pct)%" >> "$obs"
    fi
  done
  echo "stop_epoch=$(date +%s)" >> "$obs"
  echo "--- processes at stop (ours: pid rss_kb argv0)" >> "$obs"
  local mine; mine=$(ours)
  for p in $mine; do ps -o pid=,rss=,comm= -p "$p" 2>/dev/null | cut -c1-140; done >> "$obs"
  echo "processes_ours_at_stop=$(echo $mine | wc -w | tr -d ' ') wine_processes_at_stop=$(wine_procs | wc -l | tr -d ' ')" >> "$obs"
  why_attributed >> "$obs"
  wine_stop
  # Every writer is dead now, so the launcher subshell and logcap end; bound the wait anyway.
  local i; for i in $(seq 1 15); do kill -0 "$spid" 2>/dev/null || break; sleep 1; done
  if kill -0 "$spid" 2>/dev/null; then
    log "launcher pipeline still alive after wine_stop; killing it"
    pkill -f -- "$log $LOG_CAP_BYTES" 2>/dev/null; kill "$spid" 2>/dev/null
  fi
  wait "$spid" 2>/dev/null
  kill "$WATCHDOG_PID" 2>/dev/null; WATCHDOG_PID=""
  echo "log_bytes=$(/usr/bin/stat -f %z "$log")" >> "$obs"
  if [ -n "$crash" ]; then rc=2; elif [ -n "$seen" ]; then rc=0; fi
  echo "rc=$rc" >> "$obs"
  return "$rc"
}

# ---------------------------------------------------------------- first run
# The first steam.exe on the fresh install, with the override. If Sikarugir's wineserver crashes
# on the way (attempt 1: `Assertion failed: (info->count), function enum_tcp_connections, file
# sock.c` as the freshly installed client started), the bootstrap has already run, so steam.exe
# is started once more with the same override, as the product's SteamClientHost would restart a
# crashed client. Both runs are recorded; the report says which one reached the login window.
cmd_first_run() {
  preflight
  [ -f "$STEAM_DIR/steam.exe" ] || [ -f "$STEAM_DIR/Steam.exe" ] || die "Steam not installed (run: pin.sh install)"
  [ ! -e "$STEAM_DIR/package/steam_client_win64.installed" ] || die "not a fresh install; run prep + install"
  take_wine_lock
  start_server $(( (RESTARTS_AFTER_CRASH + 1) * (FIRST_RUN_SECS + 30) + 60 ))
  local rc=0 n=0
  steam_run first-run "$FIRST_RUN_SECS" -overridepackageurl "http://127.0.0.1:$PORT/" "${CEF_FLAGS[@]}" || rc=$?
  echo "first_run_rc=$rc" >> "$OUT/timings.txt"
  while [ "$rc" -eq 2 ] && [ "$n" -lt "$RESTARTS_AFTER_CRASH" ]; do
    n=$((n + 1))
    log "restart $n after the wineserver crash (same override, same server)"
    rc=0
    steam_run "restart$n" "$FIRST_RUN_SECS" -overridepackageurl "http://127.0.0.1:$PORT/" "${CEF_FLAGS[@]}" || rc=$?
    echo "restart${n}_rc=$rc" >> "$OUT/timings.txt"
  done
  stop_server
  "$PY" -I "$HERE/pkgserver.py" stats --log "$OUT/server.log" > "$OUT/server.stats"
  [ "$rc" -eq 0 ] || log "login window was not reached (rc=$rc)"
  return 0   # the verdict comes from `check`, not from here
}

# ---------------------------------------------------------------- check (no Wine)
cmd_check() {
  local L="$STEAM_LOGS" a1=fail a2=fail a3=fail n
  [ -f "$L/bootstrap_log.txt" ] || die "no bootstrap_log.txt in $L"
  grep -q "Client version: $PIN_BUILD" "$L/steamui_login.txt" 2>/dev/null && a1=pass
  grep -q "source = '-overridepackageurl'" "$L/bootstrap_log.txt" && a2=pass
  n=$(grep -c 'client-update.steamstatic.com/steam_client_win64' "$L/bootstrap_log.txt")
  test "$n" -eq 0 && a3=pass
  local verdict=FAIL
  [ "$a1$a2$a3" = passpasspass ] && verdict=PASS
  {
    echo "# WP-0R.4 evidence, generated $(date '+%Y-%m-%d %H:%M:%S') by tools/m0r/steam-pin/pin.sh check"
    echo "verdict=$verdict"
    echo "accept.client_version_$PIN_BUILD=$a1"
    echo "accept.source_overridepackageurl=$a2"
    echo "accept.no_cdn_win64_manifest_fetch=$a3 (count=$n)"
    echo "## timings"; cat "$OUT/timings.txt" 2>/dev/null
    echo "## first-run observations"; cat "$OUT/first-run.obs" 2>/dev/null
    for f in "$OUT"/restart*.obs; do [ -f "$f" ] && { echo "## $(basename "$f" .obs) observations"; cat "$f"; }; done
    echo "## bootstrap/steamui/webhelper summary (bootlog.py)"
    "$PY" -I "$HERE/bootlog.py" summary "$L"
    echo "## package server (pkgserver.py stats)"; cat "$OUT/server.stats" 2>/dev/null
    echo "## package server startup"; grep -v '^port=' "$OUT/server.out" 2>/dev/null
    echo "## evidence lines"
    grep -n "Client version" "$L/steamui_login.txt" 2>/dev/null | head -5
    grep -n "Startup - updater built\|source = \|Downloading manifest: \|Downloaded new manifest\|Download failed\|Download skipped\|Update complete\|Suppressing" "$L/bootstrap_log.txt"
    grep -n "'Sign in to': WasHidden 0" "$L/webhelper.txt" 2>/dev/null | head -3
    echo "## leak check"; cat "$OUT/leaks.txt" 2>/dev/null
  } > "$OUT/evidence.txt"
  sed -n '2,5p' "$OUT/evidence.txt"
  [ "$verdict" = PASS ]
}

# ---------------------------------------------------------------- hold (optional)
cmd_hold() {
  preflight
  [ -f "$STEAM_DIR/package/steam_client_win64.installed" ] || die "first-run has not completed"
  take_wine_lock
  local base="$PFX" hold="$OUT/pfx-hold"
  rm -rf "$hold"
  cp -c -R "$base" "$hold" || die "clone for hold failed"
  # The rest runs against the clone.
  PFX="$hold"; STEAM_DIR="$PFX/drive_c/Program Files (x86)/Steam"; STEAM_LOGS="$STEAM_DIR/logs"
  printf 'BootStrapperInhibitAll=enable\r\nBootStrapperForceSelfUpdate=disable\r\n' > "$STEAM_DIR/steam.cfg"
  local before login0
  before=$(wc -l < "$STEAM_LOGS/bootstrap_log.txt" | tr -d ' ')
  login0=$(wc -l < "$STEAM_LOGS/steamui_login.txt" | tr -d ' ')
  local seen=yes
  steam_run hold "$HOLD_SECS" "${CEF_FLAGS[@]}" || seen=no
  local new; new=$(tail -n +"$((before + 1))" "$STEAM_LOGS/bootstrap_log.txt")
  local supp=no upd=0 cv
  echo "$new" | grep -q 'Suppressing Steam update' && supp=yes
  upd=$(echo "$new" | grep -c 'Downloading manifest' || true)
  cv=$(tail -n +"$((login0 + 1))" "$STEAM_LOGS/steamui_login.txt" | grep -o "Client version: [0-9]*" | tail -1 | sed 's/.*: //')
  {
    echo "hold.login_window=$seen"
    echo "hold.suppressed=$supp"
    echo "hold.manifest_fetches=$upd"
    echo "hold.client_version=$cv"
    echo "## hold: new bootstrap_log lines"; echo "$new" | grep -v 'Package file\|Add pending' | head -20
  } > "$OUT/hold.txt"
  cat "$OUT/hold.txt" | head -4
  wine_stop
  PFX="$base"; STEAM_DIR="$PFX/drive_c/Program Files (x86)/Steam"; STEAM_LOGS="$STEAM_DIR/logs"
  rm -rf "$hold"
  [ "$supp" = yes ] && [ "$upd" -eq 0 ] && [ "$cv" = "$PIN_BUILD" ]
}

cmd_kill() { take_wine_lock; wine_stop; }

case "${1:-}" in
  prep) cmd_prep ;;
  install) cmd_install ;;
  first-run) cmd_first_run ;;
  check) cmd_check ;;
  hold) cmd_hold ;;
  kill) cmd_kill ;;
  all)
    preflight
    take_wine_lock
    cmd_prep
    cmd_install
    cmd_first_run
    wine_stop
    leak_check > "$OUT/leaks.txt" 2>&1 || log "leak check failed"
    cmd_check
    ;;
  *) sed -n '2,15p' "$0" >&2; exit 2 ;;
esac
