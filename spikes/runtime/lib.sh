# shellcheck shell=bash
# Shared paths and helpers for the runtime spike (docs/spikes/01-runtime.md). Source from /bin/bash.
#
# Lanes:
#   sik       Sikarugir WS12WineSikarugir11.0_1 (CX primary) + Gcenx 11.21 lib/ as dylib provider
#   sik-bare  Sikarugir with NO dylib provider (self-containment test only)
#   sik-cxg   Sikarugir with the dappermint lib/ as dylib provider (self-containment test only)
#   cxg       dappermint winecx-gptk runtime-v4.8.1 (CX fallback)
#   ups       Gcenx wine-devel 11.21 (upstream lane)
#
# Every Wine command runs under `env -i` with an explicit, minimal environment and from an
# empty working directory, so nothing leaks in from the caller's shell (DYLD_*, Homebrew PATH).

DEV="$HOME/Library/Application Support/wintomac-dev"
SPIKE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SPIKE/../.." && pwd)"
BIN="$REPO/spikes/testapps/bin"
RES="$SPIKE/results"
PFX="$DEV/prefixes/rt"                 # all prefixes made by this spike live here
WORK="$DEV/spike-runtime"              # overlays, runtime clones, neutral cwd
CWD0="$WORK/cwd"                       # empty dir used as cwd for every Wine run

SIK="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
CXG="$DEV/runtimes/winecx-gptk-4.8.1/Libraries/Wine"
UPS="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine"
GCENX_LIB="${LIB_OVERRIDE:-$UPS/lib}"   # LIB_OVERRIDE: dylib provider for the sik lane
CXG_LIB="$CXG/lib"

mkdir -p "$RES" "$PFX" "$WORK" "$CWD0"

# Allow a lane's runtime root to be swapped for a clone (Q2 Rosetta-cache test): ROOT_OVERRIDE=/path
lane_root() {
  if [ -n "${ROOT_OVERRIDE:-}" ]; then echo "$ROOT_OVERRIDE"; return; fi
  case "$1" in
    sik|sik-bare|sik-cxg) echo "$SIK" ;;
    cxg) echo "$CXG" ;;
    ups) echo "$UPS" ;;
    *) echo "unknown lane $1" >&2; return 1 ;;
  esac
}

# wrun LANE PREFIX [VAR=VALUE ...] -- COMMAND [ARGS...]
#   Runs COMMAND with the lane's minimal env. Defaults: WINEDEBUG=-all, WINEDLLOVERRIDES=winemenubuilder.exe=d.
#   Extra VAR=VALUE pairs are appended (later ones win). The literal word WINE / WINESERVER as COMMAND
#   is replaced by the lane's binary.
wrun() {
  local lane="$1" pfx="$2"; shift 2
  local root; root="$(lane_root "$lane")" || return 2
  local -a e
  e=(HOME="$HOME" USER="$USER" LOGNAME="$USER" TMPDIR="${TMPDIR:-/tmp}" LANG=en_US.UTF-8
     PATH="$root/bin:/usr/bin:/bin:/usr/sbin:/sbin"
     WINEPREFIX="$pfx" WINEDEBUG=-all WINEDLLOVERRIDES="winemenubuilder.exe=d")
  case "$lane" in
    sik)     e+=(DYLD_FALLBACK_LIBRARY_PATH="$GCENX_LIB:/usr/lib") ;;
    sik-cxg) e+=(DYLD_FALLBACK_LIBRARY_PATH="$CXG_LIB:/usr/lib") ;;
  esac
  # Sikarugir's ntdll.so calls _exit(1) right after loading apisetschema.dll unless this variable is
  # set (any value); the Sikarugir wrapper normally sets it. SIK_GUARD=0 reproduces the failure.
  case "$lane" in sik*) [ "${SIK_GUARD:-1}" = 1 ] && e+=(SikarugirAppWine11=1) ;; esac
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do e+=("$1"); shift; done
  [ "${1:-}" = "--" ] && shift
  local cmd="$1"; shift
  case "$cmd" in
    WINE) cmd="$root/bin/wine" ;;
    WINESERVER) cmd="$root/bin/wineserver" ;;
  esac
  # Hard timeout (SIGALRM survives exec): WTO seconds, default 90. Children left behind by a killed
  # run are cleaned up by kill_server.
  (cd "$CWD0" && exec /usr/bin/perl -e 'alarm shift; exec @ARGV or die "exec: $!"' "${WTO:-90}" \
     /usr/bin/env -i "${e[@]}" "$cmd" "$@")
}

# memcheck: block until the system-wide free-memory percentage is >= 20 (memory_pressure -Q).
memcheck() {
  local pct
  while :; do
    pct=$(memory_pressure -Q 2>/dev/null | awk -F': ' '/free percentage/{gsub("%","",$2); print $2}')
    [ -z "$pct" ] && return 0
    [ "$pct" -ge 20 ] && return 0
    echo "memcheck: free=${pct}% < 20%, waiting" >&2; sleep 15
  done
}

# lsof_sampler OUTFILE PATH... : every 0.4 s, record "<command>\t<file>" for every file mapped/open by
# any of the user's processes whose path starts with one of PATHs. Wine renames its processes
# (argv becomes the Windows exe), so matching by process name misses them; matching by the *file*
# path works when PATHs are unique to this run (fresh APFS clones). Stop with kill.
lsof_sampler() {
  local out="$1"; shift
  local pats; pats=$(printf '%s\034' "$@")
  while :; do
    lsof -n -P -u "$USER" -Fcn 2>/dev/null | awk -v pats="$pats" '
      BEGIN { n = split(pats, P, "\034") }
      /^c/ { c = substr($0, 2); next }
      /^n/ { f = substr($0, 2); for (i = 1; i <= n; i++) if (P[i] != "" && index(f, P[i]) == 1) { print c "\t" f; break } }'
    sleep 0.4
  done >> "$out"
}

# timeit OUTFILE COMMAND...   -> prints "<seconds> <rc>" ; command stdout+stderr go to OUTFILE
timeit() {
  local out="$1"; shift
  # fd 3 carries the result; it is re-opened close-on-exec so a lingering wineserver cannot hold it.
  /usr/bin/perl -MTime::HiRes=time -MPOSIX -e '
    my $out = shift @ARGV;
    open(my $res, ">&3") or die "fd3: $!"; POSIX::close(3);
    open(STDOUT, ">>", $out) or die; open(STDERR, ">&STDOUT") or die;
    my $t0 = time; my $rc = system(@ARGV); my $dt = time - $t0; $rc = $rc == -1 ? 255 : ($rc >> 8);
    printf STDERR "\n#timeit elapsed=%.3f rc=%d\n", $dt, $rc;
    printf $res "%.3f %d\n", $dt, $rc;
  ' "$out" "$@" 3>&1
}

# kill_server LANE PREFIX : stop the prefix's wineserver (and its processes), wait for it to exit
kill_server() { wrun "$1" "$2" -- WINESERVER -k >/dev/null 2>&1; wrun "$1" "$2" -- WINESERVER -w >/dev/null 2>&1; true; }

# median of numbers on stdin
median() { sort -n | awk '{a[NR]=$1} END {if (NR==0) {print "NA"} else if (NR%2) {print a[(NR+1)/2]} else {printf "%.3f\n", (a[NR/2]+a[NR/2+1])/2}}'; }
minmax() { sort -n | awk 'NR==1{mn=$1} {mx=$1} END {printf "%s-%s\n", mn, mx}'; }
