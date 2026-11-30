# shellcheck shell=bash
# WP-0R.4 shared helpers. Source from bash (never sh). Paths use $HOME/$DEV, never a quoted "~/".
#
# Overridable for tests only: DEV, STEAM_PIN_OUT, STEAM_PIN_TEMPLATE.

DEV="${DEV:-$HOME/Library/Application Support/wintomac-dev}"
OUT="${STEAM_PIN_OUT:-$DEV/m0r/steam-pin}"
PFX="$OUT/pfx"
CWD0="$OUT/cwd"                   # empty working directory for every Wine command
STEAM_DIR="$PFX/drive_c/Program Files (x86)/Steam"
STEAM_LOGS="$STEAM_DIR/logs"

# Runtime: Sikarugir WS12WineSikarugir11.0_1 (INVENTORY #2, archive sha256 67e29fb3…200a0e). It ships
# no dylibs; the Gcenx wine-devel 11.21 lib/ (INVENTORY #1) provides them (spike 03 Q1, sik.sh).
RT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
LIBS="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
# Fresh Sikarugir prefix = an APFS clone of spike 01's settled Sikarugir template (rt/t-sik:
# `wineboot -i`, settled, no Steam). If it is missing, `prep` boots a new one instead.
TEMPLATE="${STEAM_PIN_TEMPLATE:-$DEV/prefixes/rt/t-sik}"

# Pins (hard rule 3: verify before use). SteamSetup.exe: spike 03, TOFU against three Valve CDNs.
SETUP="$DEV/downloads/steamsetup/SteamSetup.exe"
SETUP_SHA256=7d3654531c32d941b8cae81c4137fc542172bfa9635f169cb392f245a0a12bcb
# The non-live client build. Its manifest is Valve's signed text VDF from SteamTracking's history
# of client-update.steamstatic.com/steam_client_win64; packages were fetched from that CDN by
# spikes/steam/fetch_pinned_client.py and are re-verified against the manifest's sha2/sha2vz by
# pkgserver.py before anything is served.
PIN_BUILD=1791918634
PIN_MANIFEST_SHA256=af872daa428cdabfdd4e4299466908f9df64dca02d272013ceda9007c82a7fe3
PKGDIR="$DEV/downloads/steam-client-pinned/$PIN_BUILD"

# Catalog CEF flags (ARCHITECTURE §12.2 step 9). Never -cef-enable-debugging (hard rule 1).
CEF_FLAGS=(-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox)

PY=/usr/bin/python3
HERE="${HERE:-$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)}"

# Machine-wide Wine pattern of the M0-R leak checks (MILESTONES WP-0R.1 accept).
WINE_PAT='wineserver|wine-preloader|x86_64-unix/wine'
# That pattern misses Wine *clients*: Wine rewrites argv to the Windows command line, so Steam's
# processes show up as `C:\Program Files (x86)\Steam\steam.exe …`. A process whose command line
# starts with a drive letter is a Wine client. (WP-0R.4 attempt 1 left seven such processes alive
# after its wineserver crashed; only the narrow pattern was checked.)

log() { printf '[%s] %s\n' "$(date +%T)" "$*" >&2; }
die() { log "error: $*"; exit 1; }

# --- locks: MILESTONES "Safety rules" transitional form (until `cargo xtask with-lock`), with one fix.
# `kern.boottime` prints `{ sec = 1793578287, usec = 78857 } …`; the MILESTONES regex
# `s/.*sec = ([0-9]+).*/\1/` is greedy and captures the usec field, so its "older than this boot"
# test never fires (a lock dir's mtime is always > usec). wtm_boot anchors on `{ sec = `.
# For interop with holders that still run the verbatim function, an owner line carrying the
# legacy (usec) value also counts as "this boot" in the dead-owner test. Filed in
# docs/design/contract-changes.md.
wtm_boot() { sysctl -n kern.boottime | sed -E 's/^\{ sec = ([0-9]+),.*/\1/'; }
wtm_boot_legacy() { sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/'; }
wtm_lock() {   # $1 = gui | wine. Waits at most 30 min; reclaims a lock left by an earlier boot or a dead pid.
  local d="$DEV/$1.lock" boot legacy waited=0 opid oboot
  boot=$(wtm_boot); legacy=$(wtm_boot_legacy)
  until mkdir "$d" 2>/dev/null; do
    if [ "$(/usr/bin/stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
    fi
    if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" \
       && { [ "$oboot" = "$boot" ] || [ "$oboot" = "$legacy" ]; } && ! kill -0 "$opid" 2>/dev/null; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
    fi
    sleep 5; waited=$((waited + 5))
    if [ "$waited" -ge 1800 ]; then echo "lock $1 held for 30 min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
  done
  echo "$$ $boot $PWD" > "$d.owner"
}
wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }
# Re-entrancy with `cargo xtask with-lock wine -- …` (docs/design/interfaces/xtask.md "The dev
# locks"): the holder exports WINTOMAC_DEV_WINE_LOCK_HELD=<pid>; if the owner file names that live
# pid, the lock is already ours through the parent, so neither wait nor release it.
wine_lock_held_by_parent() {
  local held="${WINTOMAC_DEV_WINE_LOCK_HELD:-}" opid
  [ -n "$held" ] && [ -f "$DEV/wine.lock.owner" ] && read -r opid _ < "$DEV/wine.lock.owner" \
    && [ "$opid" = "$held" ] && kill -0 "$opid" 2>/dev/null
}

# --- bounded children
# to SECS cmd args…: hard deadline. `exec {$ARGV[0]} @ARGV or die` (the short form silently exits 0
# on a single argument containing spaces, spike 03 Q1 pitfall a).
to() { local s="$1"; shift; /usr/bin/perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' "$s" "$@"; }

# w SECS [VAR=VAL …] -- cmd args…: run a Wine command with a cleared, minimal env, a hard deadline,
# from an empty cwd. perl must come BEFORE `env -i`: SIP strips DYLD_* when exec'ing a protected
# binary such as /usr/bin/perl (spike 03 Q1 pitfall b), so `env -i` is the last hop before wine.
w() {
  local secs="$1"; shift
  local -a e=(HOME="$HOME" USER="$USER" LOGNAME="$USER" TMPDIR="${TMPDIR:-/tmp}"
    LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 PATH="$RT/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    WINEPREFIX="$PFX" WINEDEBUG="${WINEDEBUG:-fixme-all}" WINEMSYNC=1
    WINEDLLOVERRIDES="winemenubuilder.exe=d;winedbg.exe=d"
    SikarugirAppWine11=1                       # Sikarugir's ntdll.so _exit(1)s without it
    DYLD_FALLBACK_LIBRARY_PATH="$LIBS:/usr/lib")
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do e+=("$1"); shift; done
  shift
  mkdir -p "$CWD0"
  (cd "$CWD0" && exec /usr/bin/perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' \
     "$secs" /usr/bin/env -i "${e[@]}" "$@")
}

# --- cleanup and leak check
# Every Wine process on the machine, judged by argv[0] (`ps -o comm`) or by a command line that
# STARTS with a drive letter, never by what the arguments merely mention, so a shell whose
# command line contains "wineserver" is not counted. Wine clients rewrite argv to the Windows
# command line (`C:\…\steam.exe -silent`); the server/loader binaries end in wineserver,
# wine-preloader or wine. Prints "pid argv0" lines.
wine_procs() {
  local comms cmds
  comms=$(ps -axo pid=,comm=)
  cmds=$(ps -axo pid=,command=)
  { echo "$comms"; echo "$cmds"; } | awk -v me="$$" '
    { pid = $1; c = $0; sub(/^ *[0-9]+ +/, "", c) }
    pid == me || seen[pid] { next }
    c ~ /^[A-Za-z]:\\/ || c ~ /\/(wineserver|wine-preloader|wine|wine64|wineloader)$/ { seen[pid] = 1; print pid, c }'
}
# Which of them are ours. Primary: the process environment (`ps -E` shows it for non-platform
# binaries of our uid, Wine's included) carries WINEPREFIX=<our prefix>. Fallback: lsof shows a
# file under $OUT (prefix, logs, the cwd every Wine command starts from) or Wine's server
# directory for our prefix (/tmp/.wine-<uid>/server-<st_dev hex>-<st_ino hex>; wineserver's cwd).
server_dir_tag() { [ -d "$PFX" ] && /usr/bin/stat -f '%d %i' "$PFX" | awk '{printf "server-%x-%x", $1, $2}'; }
has_our_prefix_env() {
  ps -wwE -o command= -p "$1" 2>/dev/null | awk -v want="WINEPREFIX=$PFX" '
    { i = index($0, want); if (i) { rest = substr($0, i + length(want), 1); if (rest == "" || rest == " ") f = 1 } }
    END { exit f ? 0 : 1 }'
}
proc_start_epoch() {
  local l; l=$(ps -o lstart= -p "$1" 2>/dev/null | sed 's/ *$//')
  [ -n "$l" ] && date -j -f "%a %b %d %T %Y" "$l" +%s 2>/dev/null
}
# Third rule, used while we hold wine.lock: the lock means one Wine process tree per machine, so a
# Wine process that started after we took the lock and was not already there is ours. (Steam's own
# processes carry neither WINEPREFIX in a readable env nor a file under $OUT that lsof shows;
# `why_unattributed` records the details.) LOCK_T0 and $OUT/foreign-at-lock.pids are set by
# note_lock_taken.
note_lock_taken() {
  LOCK_T0=$(date +%s)
  mkdir -p "$OUT"
  wine_procs | awk '{print $1}' > "$OUT/foreign-at-lock.pids"
  if [ -s "$OUT/foreign-at-lock.pids" ]; then
    log "warning: Wine processes alive while we hold wine.lock (never touched): $(tr '\n' ' ' < "$OUT/foreign-at-lock.pids")"
  fi
}
started_under_our_lock() {
  [ -n "${LOCK_T0:-}" ] || return 1
  grep -qx "$1" "$OUT/foreign-at-lock.pids" 2>/dev/null && return 1
  local t; t=$(proc_start_epoch "$1")
  [ -n "$t" ] && [ "$t" -ge $((LOCK_T0 - 1)) ]
}
# cwd first: `lsof -a -d cwd` answers for every Wine process, while a full `lsof -p` listing came
# back without a match for Steam's processes (hold run 2: cwd under $OUT, full listing no match).
by_files() {
  local tag real cwd
  tag=$(server_dir_tag)
  real=$(cd "$OUT" 2>/dev/null && pwd -P)   # lsof prints resolved paths (/var -> /private/var)
  cwd=$(lsof -a -p "$1" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -1)
  if [ -n "$cwd" ]; then
    case "$cwd/" in
      "$OUT"/*|"$PFX"/*) return 0 ;;
    esac
    [ -n "$real" ] && case "$cwd/" in "$real"/*) return 0 ;; esac
    [ -n "$tag" ] && case "$cwd" in */"$tag") return 0 ;; esac
  fi
  lsof -p "$1" -Fn 2>/dev/null | grep -qF -e "$OUT/" -e "$PFX/" ${real:+-e "$real/"} ${tag:+-e "/$tag"}
}
ours() {
  local pid
  for pid in $(wine_procs | awk '{print $1}'); do
    if has_our_prefix_env "$pid" || by_files "$pid" || started_under_our_lock "$pid"; then echo "$pid"; fi
  done
}
# Diagnostics for the report: which rule attributes each Wine process (never prints the env).
why_attributed() {
  local pid env files lock
  for pid in $(wine_procs | awk '{print $1}'); do
    env=n; files=n; lock=n
    has_our_prefix_env "$pid" && env=y
    by_files "$pid" && files=y
    started_under_our_lock "$pid" && lock=y
    echo "attr pid=$pid env=$env files=$files lock=$lock cwd=$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -1) argv0=$(ps -o comm= -p "$pid" | cut -c1-60)"
  done
}

# wineserver -k for our prefix, wait for the tree to exit, SIGKILL whatever of ours is left. The
# SIGKILL step matters: after a wineserver crash its clients are orphaned and -k cannot reach them.
wine_stop() {
  w 20 -- "$RT/bin/wineserver" -k >/dev/null 2>&1
  local i left
  for i in 1 2 3 4 5 6 7 8 9 10; do
    [ -z "$(ours)" ] && return 0
    sleep 1
  done
  left=$(ours)
  if [ -n "$left" ]; then
    log "SIGKILL leftover Wine processes of $OUT: $(echo $left)"
    # shellcheck disable=SC2086
    kill -9 $left 2>/dev/null
    sleep 2
  fi
  return 0
}

# Leak check, run while we still hold wine.lock: none of ours may be left, and no Wine process may
# exist machine-wide (anyone else's would be a lock violation; we report it, never kill it).
leak_check() {
  local mine all narrow
  mine=$(ours | wc -l | tr -d ' ')
  all=$(wine_procs | wc -l | tr -d ' ')
  narrow=$(pgrep -f "$WINE_PAT" | wc -l | tr -d ' ')
  echo "leaks_ours=$mine"
  echo "wine_processes=$all"
  echo "wine_processes_narrow=$narrow"
  if [ "$all" -ne 0 ]; then
    log "Wine processes still alive:"; wine_procs | cut -c1-160 >&2
  fi
  # The narrow pgrep (WP-0R.1's gate) also matches any process whose *arguments* mention Wine,
  # e.g. another agent's shell, so it is reported for the record but does not decide.
  [ "$narrow" -ne 0 ] && { log "pgrep -f '$WINE_PAT' matches:"; pgrep -fl "$WINE_PAT" | cut -c1-160 >&2; }
  [ "$mine" -eq 0 ] && [ "$all" -eq 0 ]
}

# logcap FILE MAXBYTES: copy stdin to FILE until MAXBYTES, then keep reading and drop the rest, so
# a flooding writer never fills the disk and never gets SIGPIPE. (Attempt 1: orphaned Wine clients
# wrote `err:sync:server_register_wait … 0x10000003` at ~40 MB/s once their wineserver had died.)
logcap() {
  /usr/bin/perl -e 'my ($f, $max) = @ARGV; open(my $o, ">>", $f) or die "logcap: $f: $!\n";
    $o->autoflush(1); my ($n, $d) = (0, 0);
    while (my $l = <STDIN>) { if ($n < $max) { print $o $l; $n += length $l } else { $d++ } }
    print $o "[logcap] dropped $d lines after $max bytes\n" if $d;' "$1" "$2"
}

free_pct() { memory_pressure -Q | awk -F': ' '/percentage/{gsub("%","",$2); print $2}'; }

# --- package server lifecycle (pkgserver.py). The child is exec'd from a subshell so $! is the
# Python process itself: SIGTERM reaches its handler (backgrounding the `to` function would give
# the pid of a bash subshell that never forwards the signal). A perl alarm in the same exec chain
# is the outer bound in case the server's own deadline timer never fires.
SERVER_PID=""
start_server() {
  local deadline="$1"
  rm -f "$OUT/server.port" "$OUT/server.log" "$OUT/server.out" "$OUT/server.preflight"
  ( exec /usr/bin/perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' $((deadline + 30)) \
      "$PY" -I "$HERE/pkgserver.py" serve --dir "$PKGDIR" \
      --expect-version "$PIN_BUILD" --expect-sha256 "$PIN_MANIFEST_SHA256" \
      --port 0 --port-file "$OUT/server.port" --log "$OUT/server.log" --deadline "$deadline" ) \
      > "$OUT/server.out" 2>&1 &
  SERVER_PID=$!
  local i
  for i in $(seq 1 60); do
    [ -s "$OUT/server.port" ] && break
    kill -0 "$SERVER_PID" 2>/dev/null || { cat "$OUT/server.out" >&2; die "package server did not start"; }
    sleep 0.5
  done
  [ -s "$OUT/server.port" ] || die "package server did not report a port"
  PORT=$(tr -d '[:space:]' < "$OUT/server.port")
  # Preflight from outside: HTTP/1.1, 200, exact manifest bytes. Tagged so stats ignore it.
  local code
  code=$(to 10 /usr/bin/curl -s --http1.1 -A wintomac-preflight -o "$OUT/server.preflight" \
         -w '%{http_code} %{http_version}' "http://127.0.0.1:$PORT/steam_client_win64")
  [ "$code" = "200 1.1" ] || die "package server preflight got '$code'"
  [ "$(shasum -a 256 "$OUT/server.preflight" | cut -d' ' -f1)" = "$PIN_MANIFEST_SHA256" ] \
    || die "package server served a different manifest"
  log "package server on 127.0.0.1:$PORT (pid $SERVER_PID), deadline ${deadline}s"
}
stop_server() {
  [ -n "$SERVER_PID" ] || return 0
  kill -TERM "$SERVER_PID" 2>/dev/null
  local i; for i in $(seq 1 20); do kill -0 "$SERVER_PID" 2>/dev/null || break; sleep 0.25; done
  if kill -0 "$SERVER_PID" 2>/dev/null; then log "package server ignored SIGTERM; SIGKILL"; kill -9 "$SERVER_PID" 2>/dev/null; fi
  wait "$SERVER_PID" 2>/dev/null
  SERVER_PID=""
}
