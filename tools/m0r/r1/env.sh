# shellcheck shell=bash
# tools/m0r/r1/env.sh: paths, locks, plan env and sweep for WP-0R.1 (R1: DirectShim on Sikarugir's
# loader). Source from bash. Adapted from spikes/native-feel/env.sh, which is hard-wired to dappermint;
# this copy uses Sikarugir 11.0_1 with SikarugirAppWine11=1, the Gcenx 11.21 DYLD_FALLBACK_LIBRARY_PATH
# (it reaches wine and wineserver because every Wine process is spawned by `r1` with the plan env, never
# through a SIP-protected shell/perl/env), VK_DRIVER_FILES = MoltenVK 1.4.2 and DXMT via WINEDLLPATH_DXMT.
#
# Outputs go under $DEV/m0r/r1/. Nothing here ever writes a quoted "~/": every path is $HOME/$DEV.

DEV="$HOME/Library/Application Support/wintomac-dev"
R1_TOOLS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
R1="$DEV/m0r/r1"

# Pinned inputs (spikes/INVENTORY.md #2, #1, #4, #6). Extracted trees from sha-verified archives.
SIK="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
SIK_SHA8=67e29fb3                              # first 8 hex of the Sikarugir archive sha256 (<rt8>)
GCENX_LIB="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
DXMT="$DEV/renderers/dxmt-0.80/v0.80"
MVK_ICD="$DEV/renderers/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
SRC_PFX="$DEV/prefixes/gfx-sik"                # settled Sikarugir prefix of the graphics spike (read only)

# What this WP builds.
R1_PFX="$R1/pfx"                               # APFS clone of $SRC_PFX; the only prefix R1 runs in
R1_SLUG=d3d11tri
R1_APP="$R1/shims/$R1_SLUG-$SIK_SHA8.app"      # ARCHITECTURE §11.2: shims/<slug>-<rt8>.app
R1_EXE="$R1_APP/Contents/MacOS/$R1_SLUG"       # = clonefile of $SIK/lib/wine/x86_64-unix/wine
R1_BID="io.github.dsgallups.wintomac.m0r.r1.$R1_SLUG"
R1_NAME="R1 $R1_SLUG"
R1_APPS="$R1/apps"                             # test exes (clones of the mingw testapps build)
R1_RUNS="$R1/runs"
R1_BIN="$R1_TOOLS/target/release/r1"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
GP_PREDICATE='process == "gamepolicyd" OR process == "GamePolicyAgent" OR subsystem BEGINSWITH[c] "com.apple.gamepolicy"'

# The main checkout (holds the untracked spikes/testapps/bin build) is the parent of the common git dir.
R1_REPO="$(cd "$R1_TOOLS/../../.." && pwd)"
R1_MAIN_REPO="$(dirname "$(git -C "$R1_TOOLS" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || echo "$R1_REPO/.git")")"

r1_log() { printf '[r1 %s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }

# ---- Locks: the transitional wtm_lock/wtm_unlock of docs/MILESTONES.md "Safety rules", with one fix.
# MILESTONES parses kern.boottime with `sed -E 's/.*sec = ([0-9]+).*/\1/'`; the greedy `.*` matches the
# last "sec = ", i.e. the *usec* field ("{ sec = 1793578287, usec = 78857 }" -> 78857). With that value the
# "lock predates this boot" test never fires (every mtime is larger) and a dead owner from an earlier
# boot is never reclaimed, so a forced reboot leaves the lock held (R27). This copy uses the real boot
# second, writes it to the owner file (as the other M0-R users observed on this Mac do), and still
# accepts an owner line written with the buggy value. Filed in docs/design/contract-changes.md.
r1_boot_sec()  { sysctl -n kern.boottime | sed -E 's/^\{ sec = ([0-9]+),.*/\1/'; }
r1_boot_usec() { sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/'; }   # the MILESTONES expression
wtm_lock() {   # $1 = gui | wine. Waits at most 30 min; reclaims a lock left by an earlier boot or a dead pid.
  local d="$DEV/$1.lock" boot boot_alt waited=0 opid oboot
  boot=$(r1_boot_sec); boot_alt=$(r1_boot_usec)
  until mkdir "$d" 2>/dev/null; do
    if [ "$(stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
    fi
    if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" && { [ "$oboot" = "$boot" ] || [ "$oboot" = "$boot_alt" ]; } \
       && ! kill -0 "$opid" 2>/dev/null; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
    fi
    sleep 5; waited=$((waited + 5))
    if [ "$waited" -ge 1800 ]; then echo "lock $1 held for 30 min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
  done
  echo "$$ $boot $PWD" > "$d.owner"
}
wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }

# ---- Machine state guards (ARCHITECTURE §19 "Before each case").
r1_mem_free_pct() { /usr/bin/memory_pressure -Q 2>/dev/null | sed -n 's/.*free percentage: \([0-9]*\)%.*/\1/p'; }
r1_memcheck() {   # waits (≤ 10 min) for ≥ 20 % free memory
  local i=0 f
  while :; do
    f=$(r1_mem_free_pct); [ -z "$f" ] && return 0
    [ "$f" -ge 20 ] && return 0
    [ "$i" -ge 120 ] && { r1_log "memory still ${f}% free after 10 min; refusing"; return 1; }
    r1_log "waiting for memory (${f}% free)"; sleep 5; i=$((i + 1))
  done
}
r1_screen_locked() {   # prints 1 when the console is locked, else 0
  local raw; raw=$(/usr/sbin/ioreg -n Root -d1 2>/dev/null)
  if grep -q -e '"IOConsoleLocked" = Yes' -e '"CGSSessionScreenIsLocked"=Yes' <<< "$raw"; then
    echo 1
  else
    echo 0
  fi
}

# ---- The plan env (ARCHITECTURE §11.3, built from nothing). r1_write_env <file> [KEY=VALUE ...]
r1_write_env() {
  local f=$1; shift
  {
    echo "HOME=$HOME"
    echo "USER=$USER"
    echo "LOGNAME=$USER"
    echo "TMPDIR=$(getconf DARWIN_USER_TEMP_DIR 2>/dev/null || echo /tmp/)"
    echo "LANG=en_US.UTF-8"
    echo "PATH=$SIK/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    echo "WINEPREFIX=$R1_PFX"
    echo "WINESERVER=$SIK/bin/wineserver"
    echo "WINEDEBUG=-all"
    echo "WINEDLLOVERRIDES=mscoree,mshtml=d;winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi,d3d10core=b"
    echo "WINEMSYNC=1"
    echo "SikarugirAppWine11=1"
    echo "DYLD_FALLBACK_LIBRARY_PATH=$GCENX_LIB:/usr/lib"
    echo "VK_DRIVER_FILES=$MVK_ICD"
    echo "WINEDLLPATH_DXMT=$DXMT"
    local kv; for kv in "$@"; do echo "$kv"; done
  } > "$f"
}

# ---- Leak detection. Two facts measured in this WP (docs/design/m0r/r1-directshim.md, CC-0R1-2/3):
#  - Wine rewrites each process's argv to its Windows command line, so the acceptance pattern
#    misses games and helpers (services.exe, explorer.exe, ...);
#  - the rewrite also hides the environment in KERN_PROCARGS2: `ps -E` shows WINEPREFIX only for the
#    wineserver, never for a rewritten Wine process.
# So a process is R1's when its env names R1's prefix (wineserver), its executable/mappings come from
# R1's shim bundle (the game), its cwd lies inside R1's prefix (Wine helpers run in
# drive_c/windows[/system32]) or its cwd is R1's wineserver directory. Other teams' processes that
# share the Sikarugir tree are "foreign" and never touched.
r1_server_dir() { printf '/private/tmp/.wine-%d/server-%x-%x' "$(id -u)" $(stat -f '%d %i' "$R1_PFX" 2>/dev/null || echo "0 0"); }
# The acceptance pattern, minus shells whose own command line merely contains the pattern text
# (an agent's `zsh -c '… pgrep -f …'` matches itself; no Wine process is ever a shell).
r1_pids_acceptance() {
  local p c
  for p in $(pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine' 2>/dev/null); do
    [ "$p" = "$$" ] && continue
    c=$(ps -o comm= -p "$p" 2>/dev/null); c=${c##*/}
    case "$c" in zsh|-zsh|bash|-bash|sh|fish|dash) continue ;; esac
    echo "$p"
  done
}
r1_pids_ours() {
  local sdir; sdir=$(r1_server_dir)
  {
    ps -axwwE -o pid=,command= 2>/dev/null | grep -F "WINEPREFIX=$R1_PFX" | grep -v -e ' grep ' -e 'grep -F' | awk '{print $1}'
    lsof -w -n -P -d txt -Fpn 2>/dev/null | awk -v a="$R1/shims/" '
      /^p/ { p = substr($0, 2) } /^n/ { f = substr($0, 2); if (index(f, a) == 1) print p }'
    lsof -w -n -P -d cwd -Fpn 2>/dev/null | awk -v a="$R1_PFX/" -v s="$sdir" '
      /^p/ { p = substr($0, 2) } /^n/ { f = substr($0, 2); if (index(f, a) == 1 || f == s) print p }'
  } | sort -un | grep -vx -e "$$" -e "${BASHPID:-$$}" || true
}
r1_pids_wine_all() {   # every Wine process on the machine (any runtime): it maps ntdll.so or is a wineserver
  {
    lsof -w -n -P -d txt -Fpn 2>/dev/null | awk '
      /^p/ { p = substr($0, 2) } /^n/ { f = substr($0, 2); if (f ~ /\/ntdll\.so$/ || f ~ /\/wineserver$/) print p }'
    r1_pids_acceptance
  } | sort -un
}
r1_pids_foreign() {   # Wine processes that are not R1's (another team's, or a leak from earlier work)
  local ours p
  ours=" $(r1_pids_ours | tr '\n' ' ') "
  for p in $(r1_pids_wine_all); do case "$ours" in *" $p "*) ;; *) echo "$p" ;; esac; done
}
r1_leak_report() {   # "leaks=<ours> acceptance=<pattern> foreign=<other Wine> …"; 0 when ours and pattern are empty
  local ours acc foreign
  ours=$(r1_pids_ours | tr '\n' ' ')
  acc=$(r1_pids_acceptance | tr '\n' ' ')
  foreign=$(r1_pids_foreign | tr '\n' ' ')
  echo "leaks=$(echo "$ours" | wc -w | tr -d ' ') acceptance=$(echo "$acc" | wc -w | tr -d ' ') foreign=$(echo "$foreign" | wc -w | tr -d ' ') pids=${ours% } acc_pids=${acc% } foreign_pids=${foreign% }"
  [ -z "${ours// /}" ] && [ -z "${acc// /}" ]
}

# r1_lock_wine_quiet: takes $DEV/wine.lock and returns only when no other Wine process tree is alive
# (one Wine process tree per machine, ARCHITECTURE §19). While a foreign tree lives (a peer's leak),
# the lock is released again and the check repeats every 30 s, for at most 30 min.
r1_lock_wine_quiet() {
  local waited=0 f
  while :; do
    wtm_lock wine || return 1
    f=$(r1_pids_foreign | tr '\n' ' ')
    [ -z "${f// /}" ] && return 0
    wtm_unlock wine
    [ "$waited" -ge 1800 ] && { r1_log "foreign Wine processes alive for 30 min: $f"; return 1; }
    r1_log "foreign Wine processes alive ($f); waiting"
    sleep 30; waited=$((waited + 30))
  done
}

# r1_sweep <env-file>: wineserver -k for R1's prefix, then end anything of ours that is left
# (SIGTERM, 2 s, SIGKILL). Never touches processes of other prefixes.
r1_sweep() {
  local envf=$1 p
  "$R1_BIN" exec --env-file "$envf" --cwd "$R1_APPS" --deadline-s 20 -- "$SIK/bin/wineserver" -k 2>/dev/null || true
  sleep 1
  for p in $(r1_pids_ours); do
    r1_log "sweep: SIGTERM leftover pid $p: $(ps -o command= -p "$p" 2>/dev/null | cut -c1-120)"
    kill -TERM "$p" 2>/dev/null
  done
  sleep 2
  for p in $(r1_pids_ours); do
    r1_log "sweep: SIGKILL leftover pid $p"
    kill -KILL "$p" 2>/dev/null
  done
  true
}

r1_build() {   # builds the r1 helper (std-only Rust) if needed
  if [ ! -x "$R1_BIN" ] || [ -n "$(find "$R1_TOOLS/src" "$R1_TOOLS/Cargo.toml" -newer "$R1_BIN" 2>/dev/null | head -1)" ]; then
    (cd "$R1_TOOLS" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" cargo build --release --quiet) || return 1
  fi
}

# Finds d3d11tri.exe: the M0 testapps build, this worktree's spike build, or the main checkout's
# (spikes/testapps/bin is git-ignored, so worktrees usually have none).
r1_testapp_src() {
  local d
  for d in "$R1_REPO/testapps/bin" "$R1_REPO/spikes/testapps/bin" "$R1_MAIN_REPO/testapps/bin" "$R1_MAIN_REPO/spikes/testapps/bin"; do
    [ -f "$d/d3d11tri.exe" ] && { echo "$d"; return 0; }
  done
  return 1
}
