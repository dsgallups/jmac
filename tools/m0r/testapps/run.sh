#!/bin/bash
# WP-0R.2 runner: mfplay and d3d8tri(32) on Sikarugir 11.0_1.
#
#   bash tools/m0r/testapps/run.sh [case...]      # default: every case below, in order
#   bash tools/m0r/testapps/run.sh --list
#
# Each case runs in a throwaway APFS clone (cp -c) of the spike prefix
# $DEV/prefixes/gfx-sik, under $DEV/wine.lock (wtm_lock, MILESTONES "Safety
# rules"), windowed, with a hard deadline (perl alarm) and a cleared env. Then
# `wineserver -k` for that prefix, a leak check (no process of that prefix may be left),
# unlock, and the clone is removed (KEEP_PFX=1 keeps it).
# Results: $DEV/m0r/media-d3d8/<RUN_ID>/<case>.{out,err,env,ps} and summary.tsv.
# The *-gstfw cases add the provider's GStreamer.framework/Libraries to the dylib
# path (the candidate fix for R7); the GStreamer registry lives in the run dir
# (GST_REGISTRY), so mfplay-gstfw measures a cold plugin scan and -warm a warm one.
# Exit status: 0 when every case produced a verdict and left no Wine process.
#
# Lane env (ARCHITECTURE §2, §8.2): SikarugirAppWine11=1, WINEMSYNC=1,
# DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib reaching wine and wineserver,
# VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>, winedbg/mscoree/mshtml/winemenubuilder off.
# DYLD_* never pass through a SIP binary's environment: perl clears %ENV and
# sets them itself right before exec'ing wine (the SIP strip happens at perl's launch).
set -u

REPO=$(cd "$(dirname "$0")/../../.." && pwd)
T="$REPO/tools/m0r/testapps"
DEV="$HOME/Library/Application Support/wintomac-dev"
SIK_ROOT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
GCENX_LIB="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
GST_LIBS="$GCENX_LIB/GStreamer.framework/Libraries"
MVK142_ICD="$DEV/renderers/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
BASE_PFX="$DEV/prefixes/gfx-sik"
WINE="$SIK_ROOT/bin/wine"
WINESERVER="$SIK_ROOT/bin/wineserver"
RUN_ID=${RUN_ID:-$(date +%Y%m%d-%H%M%S)}
OUT="$DEV/m0r/media-d3d8/$RUN_ID"

# Hard deadline + cleared env:  perl -e "$WRAP" <secs> K=V... -- cmd args...
WRAP='my $s = shift; my %e; while (@ARGV && $ARGV[0] ne "--") { my ($k, $v) = split /=/, shift, 2; $e{$k} = $v } shift;
%ENV = %e; alarm $s; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n";'

# ---- cases: id | exe | args (@CLIP@ = clip path in C:) | extra env (space-separated K=V) ----
D3D8_ENV="WINE_D3D_CONFIG=renderer=vulkan"
TRI_ARGS="--frames 60 --width 640 --height 360 --timeout 30"
VKD3D_LOG="WINEDEBUG=fixme-all,warn+vkd3d"   # vkd3d-shader's compile errors, on the shader cases
CASES=(
  "mfplay|mfplay.exe|--clip C:\\m0r\\clip.mp4 --timeout 50|"
  "mfplay-wmv|mfplay.exe|--clip C:\\m0r\\clip.wmv --timeout 50|"
  "mfplay-gstfw|mfplay.exe|--clip C:\\m0r\\clip.mp4 --timeout 50|GSTFW=1"
  "mfplay-gstfw-warm|mfplay.exe|--clip C:\\m0r\\clip.mp4 --timeout 50|GSTFW=1"
  "mfplay-wmv-gstfw|mfplay.exe|--clip C:\\m0r\\clip.wmv --timeout 50|GSTFW=1"
  "d3d8tri|d3d8tri.exe|$TRI_ARGS|$D3D8_ENV"
  "d3d8tri32|d3d8tri32.exe|$TRI_ARGS|$D3D8_ENV"
  "d3d8tri32-rhw|d3d8tri32.exe|$TRI_ARGS --rhw|$D3D8_ENV"
  "d3d8tri-vs|d3d8tri.exe|$TRI_ARGS --vs|$D3D8_ENV $VKD3D_LOG"
  "d3d8tri-ps|d3d8tri.exe|$TRI_ARGS --ps|$D3D8_ENV"
  "d3d8tri-vsps|d3d8tri.exe|$TRI_ARGS --vs --ps|$D3D8_ENV $VKD3D_LOG"
  "d3d8tri32-vsps|d3d8tri32.exe|$TRI_ARGS --vs --ps|$D3D8_ENV $VKD3D_LOG"
  "d3d8tri-gl|d3d8tri.exe|$TRI_ARGS|WINE_D3D_CONFIG=renderer=gl"
  "d3d8tri32-gl|d3d8tri32.exe|$TRI_ARGS|WINE_D3D_CONFIG=renderer=gl"
  "d3d8tri-vsps-gl|d3d8tri.exe|$TRI_ARGS --vs --ps|WINE_D3D_CONFIG=renderer=gl"
  "d3d8tri32-vsps-gl|d3d8tri32.exe|$TRI_ARGS --vs --ps|WINE_D3D_CONFIG=renderer=gl"
  "d3d8tri-gstfw|d3d8tri.exe|$TRI_ARGS|$D3D8_ENV GSTFW=1"
  # cross-check: the spike's d3d9tri plus readback, on the same wined3d paths
  "d3d9rb|d3d9rb.exe|$TRI_ARGS|$D3D8_ENV $VKD3D_LOG"
  "d3d9rb-ff|d3d9rb.exe|$TRI_ARGS --ff|$D3D8_ENV"
  "d3d9rb32|d3d9rb32.exe|$TRI_ARGS|$D3D8_ENV $VKD3D_LOG"
  "d3d9rb-gl|d3d9rb.exe|$TRI_ARGS|WINE_D3D_CONFIG=renderer=gl"
)

# ---- locks: the MILESTONES "Safety rules" snippet verbatim (as fixed by CCR-0R.3-1), the
#      transitional form until `cargo xtask with-lock` ----
wtm_lock() {   # $1 = gui | wine. Waits at most 30 min; reclaims a lock left by an earlier boot or a dead pid.
  local d="$DEV/$1.lock" boot legacy waited=0 opid oboot
  boot=$(sysctl -n kern.boottime | sed -E 's/^[{] sec = ([0-9]+),.*/\1/')   # tv_sec of "{ sec = N, usec = M } <date>"
  legacy=$(sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/')     # usec: what copies of the pre-CCR-0R.3-1 snippet wrote as "boot"
  until mkdir "$d" 2>/dev/null; do
    if [ "$(stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
    fi
    if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" && { [ "$oboot" = "$boot" ] || [ "$oboot" = "$legacy" ]; } && ! kill -0 "$opid" 2>/dev/null; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
    fi
    sleep 5; waited=$((waited + 5))
    if [ "$waited" -ge 1800 ]; then echo "lock $1 held for 30 min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
  done
  echo "$$ $boot $PWD" > "$d.owner"
}
wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }

# Wine clients overwrite their argv/env area with the Windows command line, so `ps -E` shows
# WINEPREFIX only for wineserver. Ownership therefore also looks at what a process has open:
# its cwd and files under the prefix, or under that prefix's wineserver directory
# (/tmp/.wine-<uid>/server-<st_dev hex>-<st_ino hex> of the prefix, as Wine names it).
server_dir() {
  printf '/.wine-%s/server-%x-%x' "$(id -u)" $(stat -f '%d %i' "$1" 2>/dev/null || echo "0 0")
}
opens_any() {   # $1 = pid, rest = path fragments; true if a cwd/open file name contains one
  local pid=$1; shift
  lsof -p "$pid" -Fn 2>/dev/null | sed -n 's/^n//p' | grep -q -F "$(printf '%s\n' "$@")"
}
# Candidates: Wine's own executables by accounting name, or a Windows-path argv[0] (a renamed
# loader clone, as in WP-0R.1's bundles, keeps the Windows command line but not the name).
wine_candidates() {
  ps -axo pid=,ucomm=,command= | awk '$2 ~ /^(wine|wine64|wineserver|wine-preloader|wine64-preloader)$/ ||
    $3 ~ /^[A-Za-z]:\\/ { print $1 }'
}
# Our own Wine processes (the only ones ever killed): WINEPREFIX=<clone> in the environment
# (wineserver), or a cwd/open file under the clone or its wineserver directory (clients).
# The env pattern travels in awk's environment, not its argv, and needs a leading space, so
# neither awk nor ps can match itself; the trailing check keeps pfx-x apart from pfx-x32.
own_pids() {
  [ -n "${1:-}" ] || return 0
  local sd p
  sd=$(server_dir "$1")
  {
    ps -E -ww -axo pid=,command= | M=" WINEPREFIX=$1" awk '{ i = index($0, ENVIRON["M"]); if (!i) next;
      c = substr($0, i + length(ENVIRON["M"]), 1); if (c == " " || c == "") print $1 }'
    for p in $(wine_candidates); do opens_any "$p" "$1/" "$sd" && echo "$p"; done
  } | sort -un
}
# Any Wine process on the machine (informational, and the quiet-machine wait): Wine executables
# by name, or a Windows-path argv[0] whose cwd/open files show a Wine prefix or server dir
# (so a test fixture that only fakes a Windows argv[0] is not counted).
wine_pids() {
  local p
  {
    ps -axo pid=,ucomm= | awk '$2 ~ /^(wine|wine64|wineserver|wine-preloader|wine64-preloader)$/ { print $1 }'
    for p in $(ps -axo pid=,command= | awk '$2 ~ /^[A-Za-z]:\\/ { print $1 }'); do
      opens_any "$p" "/.wine-$(id -u)/server-" "/drive_c/" && echo "$p"
    done
  } | sort -un
}

mem_free_pct() { /usr/bin/memory_pressure -Q 2>/dev/null | sed -n 's/.*free percentage: \([0-9]*\)%.*/\1/p'; }
wait_for_memory() {   # at most 10 min while free memory < 20 %
  local i=0 f
  while :; do
    f=$(mem_free_pct); [ -z "$f" ] && return 0
    [ "$f" -ge 20 ] && return 0
    [ $i -ge 120 ] && { echo "WARN: memory still at ${f}% free after 10 min" >&2; return 0; }
    echo "waiting for memory (${f}% free)" >&2; sleep 5; i=$((i + 1))
  done
}

HELD=0 PFX=""
lane_env() {   # $1 = prefix, $2 = 1 to add GStreamer.framework/Libraries to the dylib path
  local dyld="$GCENX_LIB:/usr/lib"
  [ "${2:-0}" = 1 ] && dyld="$GCENX_LIB:$GST_LIBS:/usr/lib"
  ENVKV=(
    "HOME=$HOME" "USER=${USER:-$(id -un)}" "LOGNAME=${LOGNAME:-$(id -un)}" "TMPDIR=${TMPDIR:-/tmp}"
    "PATH=/usr/bin:/bin:/usr/sbin:/sbin" "LANG=en_US.UTF-8"
    "WINEPREFIX=$1" "WINEDEBUG=${WINEDEBUG:-fixme-all}"
    "WINEDLLOVERRIDES=mscoree,mshtml=d;winemenubuilder.exe=d;winedbg.exe=d"
    "SikarugirAppWine11=1" "WINEMSYNC=1"
    "DYLD_FALLBACK_LIBRARY_PATH=$dyld"
    "VK_DRIVER_FILES=$MVK142_ICD" "MVK_CONFIG_LOG_LEVEL=3"
    "GST_REGISTRY=$OUT/gst-registry.x86_64.bin"   # never $HOME/.cache; fresh per run, so the first GStreamer case is cold
  )
}

kill_prefix() {   # wineserver -k, then -w, both bounded
  [ -n "$PFX" ] || return 0
  lane_env "$PFX" "${GSTFW:-0}"
  perl -e "$WRAP" 20 "${ENVKV[@]}" -- "$WINESERVER" -k > /dev/null 2>&1
  perl -e "$WRAP" 30 "${ENVKV[@]}" -- "$WINESERVER" -w > /dev/null 2>&1
}

cleanup() {
  kill_prefix
  if [ "$HELD" = 1 ]; then wtm_unlock wine; HELD=0; fi
}
trap 'cleanup; exit 130' INT TERM
trap cleanup EXIT

run_case() {   # $1 = case spec
  local id exe args extra o rc t0 t1 secs leaks verdict ev k GSTFW=0
  IFS='|' read -r id exe args extra <<< "$1"
  o="$OUT/$id"
  local -a argv envx=()
  read -r -a argv <<< "$args"
  for k in $extra; do
    if [ "$k" = GSTFW=1 ]; then GSTFW=1; else envx+=("$k"); fi
  done

  wait_for_memory
  # A released lock does not prove a quiet machine (R27): wait (<= 30 min) for no Wine process,
  # take the lock, and re-check under it. Foreign Wine processes are never killed.
  local attempt waited quiet=0
  for attempt in 1 2 3; do
    waited=0
    while [ -n "$(wine_pids)" ] && [ $waited -lt 1800 ]; do sleep 5; waited=$((waited + 5)); done
    wtm_lock wine || { echo "$id: could not take the wine lock" >&2; return 1; }
    HELD=1
    waited=0
    while [ -n "$(wine_pids)" ] && [ $waited -lt 30 ]; do sleep 2; waited=$((waited + 2)); done   # a holder's tree still exiting
    if [ -z "$(wine_pids)" ]; then quiet=1; break; fi
    echo "$id: attempt $attempt: Wine processes alive under our lock: $(wine_pids | tr '\n' ' ')" >&2
    wtm_unlock wine; HELD=0
  done
  [ $quiet = 1 ] || { echo "$id: skipped, the machine never went quiet" >&2; return 1; }
  PFX="$OUT/pfx-$id"
  cp -c -R "$BASE_PFX" "$PFX" || { echo "$id: clone failed" >&2; wtm_unlock wine; HELD=0; return 1; }
  mkdir -p "$PFX/drive_c/m0r"
  cp -c "$T/bin/$exe" "$T/media/clip.mp4" "$T/media/clip.wmv" "$PFX/drive_c/m0r/"
  lane_env "$PFX" "$GSTFW"
  ENVKV+=(${envx[@]+"${envx[@]}"})
  { printf '%s\n' "${ENVKV[@]}"; echo "CMD=$WINE C:\\m0r\\$exe ${argv[*]}"; echo "BASE_PFX=$BASE_PFX"; } > "$o.env"

  (cd "$PFX/drive_c/m0r" && exec perl -e "$WRAP" "$HARD" "${ENVKV[@]}" -- "$WINE" "C:\\m0r\\$exe" "${argv[@]}") \
    > "$o.out" 2> "$o.err" &
  local wpid=$!
  t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  ( sleep 4; { echo "own (WINEPREFIX=$PFX): $(own_pids "$PFX" | tr '\n' ' ')"; ps -axo pid,ppid,etime,ucomm,command | awk 'NR == 1 || /wine|\.exe/' | grep -v -E 'awk|run\.sh'; } > "$o.ps" ) &
  local spid=$!
  wait "$wpid"; rc=$?
  t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  wait "$spid" 2>/dev/null
  kill_prefix
  sleep 1
  leaks=$(own_pids "$PFX" | wc -l | tr -d ' ')
  if [ "$leaks" -ne 0 ]; then
    { echo "LEAK after wineserver -k:"; ps -o pid,ppid,ucomm,command -p "$(own_pids "$PFX" | paste -sd, -)"; } >> "$o.ps"
    own_pids "$PFX" | xargs kill -9 2>/dev/null
    sleep 1
  fi
  local foreign
  foreign=$(wine_pids | wc -l | tr -d ' ')
  PFX_DONE="$PFX"; PFX=""
  wtm_unlock wine; HELD=0
  case $PFX_DONE in "$OUT"/pfx-*) [ "${KEEP_PFX:-0}" = 1 ] || rm -rf "$PFX_DONE" ;; esac   # rm never follows the prefix's symlinks

  secs=$(perl -e 'printf "%.1f", $ARGV[1] - $ARGV[0]' "$t0" "$t1")
  verdict=$(grep -a -E '^(PASS|FAIL) ' "$o.out" | tail -1 | tr -d '\r')
  [ -z "$verdict" ] && verdict="NOVERDICT rc=$rc"
  [ "$rc" -ge 128 ] && verdict="$verdict (killed by signal $((rc - 128)))"
  case $exe in
    mfplay*) ev="reader=$(sed -n 's/^reader_verdict=//p' "$o.out" | tr -d '\r' | cut -c1-120) session=$(sed -n 's/^session_verdict=//p' "$o.out" | tr -d '\r' | cut -c1-120) create_ms=$(sed -n 's/^reader_create_ms=//p' "$o.out" | tr -d '\r')" ;;
    *) ev="adapter=$(sed -n 's/^adapter=//p' "$o.out" | tr -d '\r') fps=$(sed -n 's/^fps=//p' "$o.out" | tr -d '\r') mvk=$(grep -a -o -m1 'MoltenVK version [0-9.]*' "$o.err" | cut -d' ' -f3) renderer=$(grep -a -o -m1 'Using the [A-Za-z]* renderer' "$o.err" | cut -d' ' -f3) readback=$(tr -d '\r' < "$o.out" | grep -a -c ' ok$')/$(sed -n 's/^readback_checks=//p' "$o.out" | tr -d '\r')" ;;
  esac
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$id" "$exe ${argv[*]}" "$verdict" "$rc" "$secs" "$leaks" "$foreign" "$ev" >> "$OUT/summary.tsv"
  printf '%-18s | %s | rc=%s | %ss | leaks=%s | %s\n' "$id" "$verdict" "$rc" "$secs" "$leaks" "$ev"
  [ "$leaks" -eq 0 ] && [ "${verdict#NOVERDICT}" = "$verdict" ]
}

if [ "${1:-}" = --list ]; then for c in "${CASES[@]}"; do echo "${c%%|*}"; done; exit 0; fi
[ -d "$BASE_PFX" ] && [ -x "$WINE" ] && [ -f "$MVK142_ICD" ] || { echo "missing spike prefix, runtime or MoltenVK 1.4.2 under $DEV" >&2; exit 2; }
for e in mfplay.exe d3d8tri.exe d3d8tri32.exe d3d9rb.exe d3d9rb32.exe; do
  [ -f "$T/bin/$e" ] || { echo "missing $T/bin/$e: run make -C tools/m0r/testapps" >&2; exit 2; }
done
mkdir -p "$OUT"
{
  echo "run_id=$RUN_ID"
  echo "date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "macos=$(sw_vers -productVersion) ($(sw_vers -buildVersion))"
  echo "hw=$(sysctl -n hw.model) $(sysctl -n machdep.cpu.brand_string)"
  echo "runtime=$(cat "$SIK_ROOT/version" 2>/dev/null | head -1)"
  echo "moltenvk_icd=$MVK142_ICD"
  echo "base_prefix=$BASE_PFX"
  echo "git=$(git -C "$REPO" rev-parse --short HEAD 2>/dev/null)"
  for f in "$T"/bin/*.exe "$T"/media/clip.*; do echo "sha256 $(basename "$f") $(shasum -a 256 "$f" | cut -d' ' -f1)"; done
} > "$OUT/meta.txt"
printf 'id\tcmd\tverdict\trc\tsecs\tleaks\tother_wine_procs\tevidence\n' > "$OUT/summary.tsv"

want=("$@")
fail=0
for c in "${CASES[@]}"; do
  id=${c%%|*}
  if [ ${#want[@]} -gt 0 ]; then
    hit=0; for w in "${want[@]}"; do [ "$w" = "$id" ] && hit=1; done
    [ $hit = 1 ] || continue
  fi
  case $id in mfplay*) HARD=60 ;; *) HARD=45 ;; esac
  run_case "$c" || fail=1
done
echo "wine_procs_after=$(wine_pids | wc -l | tr -d ' ')"
echo "results: $OUT"
exit $fail
