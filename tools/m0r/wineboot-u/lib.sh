# shellcheck shell=bash
# Shared helpers for WP-0R.3: does `wineboot -u` keep, replace or restore PrefixLink symlinks?
# Source from /bin/bash (3.2 on macOS). Adapted from spikes/runtime/lib.sh, which stays untouched.
#
# Safety (MILESTONES "Safety rules", CLAUDE.md hard rules 5 and 6):
#   - every Wine run sits between `wtm_lock wine` and `wtm_unlock wine`, and the lock is released only
#     after `leak_check` passes;
#   - every child is bounded by `deadline <secs> <cmd...>` (perl alarm + `exec { $ARGV[0] } @ARGV or die`);
#   - every Wine command runs under `env -i` with an explicit minimal env, from an empty cwd, so no
#     DYLD_* or Homebrew PATH leaks in; DYLD_FALLBACK_LIBRARY_PATH is an argument of `env -i`, never
#     inherited through a SIP-protected binary;
#   - paths are built from $HOME/$DEV, never from a quoted tilde.
#
# Test hooks (tools/m0r/wineboot-u/test.sh): WTM_M0R_DEV replaces $DEV, WTM_LOCK_MAX_WAIT and
# WTM_LOCK_POLL shorten the lock wait (defaults 1800 s and 5 s, as in MILESTONES).

DEV="${WTM_M0R_DEV:-$HOME/Library/Application Support/wintomac-dev}"
TOOL="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$TOOL/../../.." && pwd)"
OUT="$DEV/m0r/wineboot-u"              # every output of this WP lands here
CWD0="$OUT/cwd"                        # empty working directory for every Wine run

# Pinned inputs (spikes/INVENTORY.md rows 1, 2, 6 and 10; the settled template from spike S01 Q3).
SIK="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"
GCENX_LIB="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib"
MVK_ICD="$DEV/renderers/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
TEMPLATE="${WTM_TEMPLATE:-$DEV/prefixes/rt/t-sik}"
CNC_ZIP="$DEV/downloads/cnc-ddraw-7.1.0.0/cnc-ddraw.zip"
CNC_ZIP_SHA=0b13ab89a64c9918189b1dadd449ef6ed3cb3b7b19cabd96d8adbd95505bb908
CNC_DLL="$DEV/renderers/cnc-ddraw-7.1.0.0/ddraw.dll"

BUILTIN_STAMP='Wine builtin DLL'       # 16 bytes + NUL at offset 0x40 (ARCHITECTURE §8.3, S01 Q4)

# deadline SECS CMD... : run CMD with a hard deadline. SIGALRM survives exec, so CMD dies after SECS.
# This is the form CLAUDE.md rule 6 asks for: the shorter `exec @ARGV or die` silently exits 0.
# DL is the same wrapper as an argv prefix, for places that need a plain command (timeit, xargs):
# "${DL[@]}" SECS CMD...
DL=(/usr/bin/perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"')
deadline() { "${DL[@]}" "$@"; }

# sha256 FILE : the file's sha256 in hex, or "-" when it is missing or unreadable.
sha256() {
  local h
  h=$(shasum -a 256 "$1" 2>/dev/null | awk '{print $1}')
  echo "${h:--}"
}

# boot_time : kern.boottime in seconds. `sysctl -n kern.boottime` prints
# "{ sec = 1793578287, usec = 78857 } Sun Nov  1 …", so the pattern is anchored on "{ sec = ".
# The MILESTONES snippet's greedy 's/.*sec = ([0-9]+).*/\1/' captures the *usec* field instead
# (filed in docs/design/contract-changes.md).
boot_time() { sysctl -n kern.boottime | sed -E 's/^[{] sec = ([0-9]+),.*/\1/'; }
# legacy_boot_token : what the MILESTONES snippet writes as "boot" (this boot's usec field). Only used to
# recognise owner files written by sibling M0-R tools that copied the snippet verbatim.
legacy_boot_token() { sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/'; }

# wtm_lock gui|wine / wtm_unlock gui|wine : the MILESTONES "Safety rules" transitional lock, with three
# changes: boot_time is parsed correctly, an owner file carrying the snippet's legacy boot token counts as
# "this boot" for the dead-pid check, and the two test hooks. Waits at most 30 min; reclaims a lock left by
# an earlier boot or a dead owner pid. Shape: a mkdir directory plus <lock>.owner ("pid boot worktree …").
wtm_lock() {
  local d="$DEV/$1.lock" boot legacy waited=0 opid oboot
  local max="${WTM_LOCK_MAX_WAIT:-1800}" poll="${WTM_LOCK_POLL:-5}"
  boot=$(boot_time); legacy=$(legacy_boot_token)
  mkdir -p "$DEV"
  until mkdir "$d" 2>/dev/null; do
    if [ "$(stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
    fi
    if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" &&
       { [ "$oboot" = "$boot" ] || [ "$oboot" = "$legacy" ]; } && ! kill -0 "$opid" 2>/dev/null; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
    fi
    sleep "$poll"; waited=$((waited + poll))
    if [ "$waited" -ge "$max" ]; then echo "lock $1 held for $((max / 60)) min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
  done
  echo "$$ $boot $REPO tools/m0r/wineboot-u" > "$d.owner"
}
wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }

# wrun PREFIX [VAR=VALUE ...] -- COMMAND [ARGS...]
#   Runs COMMAND in the Sikarugir lane's minimal env (ARCHITECTURE §8.2): SikarugirAppWine11=1, the Gcenx
#   11.21 lib/ as dylib provider (reaching wine and wineserver), MoltenVK 1.4.2's ICD, msync, WineDbg and
#   winemenubuilder disabled. Extra VAR=VALUE pairs are appended (later ones win). The words WINE and
#   WINESERVER are replaced by the runtime's binaries. Deadline: $WTO seconds (default 90).
wrun() {
  local pfx="$1"; shift
  local -a e
  e=(HOME="$HOME" USER="$USER" LOGNAME="$USER" TMPDIR="${TMPDIR:-/tmp}" LANG=en_US.UTF-8
     PATH="$SIK/bin:/usr/bin:/bin:/usr/sbin:/sbin"
     WINEPREFIX="$pfx" WINEDEBUG=-all WINEDLLOVERRIDES="winemenubuilder.exe=d;winedbg.exe=d"
     SikarugirAppWine11=1 WINEMSYNC=1
     DYLD_FALLBACK_LIBRARY_PATH="$GCENX_LIB:/usr/lib" VK_DRIVER_FILES="$MVK_ICD")
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do e+=("$1"); shift; done
  [ "${1:-}" = "--" ] && shift
  local cmd="$1"; shift
  case "$cmd" in
    WINE) cmd="$SIK/bin/wine" ;;
    WINESERVER) cmd="$SIK/bin/wineserver" ;;
  esac
  mkdir -p "$CWD0"
  (cd "$CWD0" && deadline "${WTO:-90}" /usr/bin/env -i "${e[@]}" "$cmd" "$@")
}

# stop_server PREFIX : wait (bounded) for the prefix's wineserver to exit on its own, which flushes the
# registry, then `wineserver -k` and wait again. Always returns 0; leak_check is the real gate.
stop_server() {
  WTO=60 wrun "$1" -- WINESERVER -w >/dev/null 2>&1
  WTO=30 wrun "$1" -- WINESERVER -k >/dev/null 2>&1
  WTO=30 wrun "$1" -- WINESERVER -w >/dev/null 2>&1
  return 0
}

# timeit OUTFILE COMMAND... : prints "<seconds> <rc>"; COMMAND's stdout and stderr go to OUTFILE.
# fd 3 carries the result and is closed before COMMAND runs, so a lingering wineserver cannot hold it.
timeit() {
  local out="$1"; shift
  /usr/bin/perl -MTime::HiRes=time -MPOSIX -e '
    my $out = shift @ARGV;
    open(my $res, ">&3") or die "fd3: $!"; POSIX::close(3);
    open(STDOUT, ">>", $out) or die; open(STDERR, ">&STDOUT") or die;
    my $t0 = time; my $rc = system { $ARGV[0] } @ARGV; my $dt = time - $t0;
    $rc = $rc == -1 ? 255 : ($rc & 127) ? 128 + ($rc & 127) : ($rc >> 8);
    printf STDERR "\n#timeit elapsed=%.3f rc=%d\n", $dt, $rc;
    printf $res "%.3f %d\n", $dt, $rc;
  ' "$out" "$@" 3>&1
}

# memcheck : wait until system-wide free memory is >= 20% (ARCHITECTURE §19), at most 10 min.
memcheck() {
  local pct waited=0
  while :; do
    pct=$(memory_pressure -Q 2>/dev/null | awk -F': ' '/free percentage/{gsub("%","",$2); print $2}')
    [ -z "$pct" ] && return 0
    [ "$pct" -ge 20 ] && return 0
    [ "$waited" -ge 600 ] && { echo "memcheck: free=${pct}% < 20% for 10 min" >&2; return 1; }
    echo "memcheck: free=${pct}% < 20%, waiting" >&2; sleep 15; waited=$((waited + 15))
  done
}

# leak_list : one "<pid> <command>" line per process that looks like Wine:
#   - the shared M0-R pattern (wineserver, wine-preloader, the x86_64-unix loader), as in WP-0R.1's gate;
#   - any process that maps this runtime's ntdll.so or runs its wineserver. Wine renames its processes
#     to their Windows image path, so matching the mapped file catches them where names do not.
# Empty output means no leak. Under the wine lock, any line is a leak of ours.
leak_list() {
  local pids
  pids=$( { pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine' 2>/dev/null
            lsof -n -t -- "$SIK/lib/wine/x86_64-unix/ntdll.so" "$SIK/bin/wineserver" 2>/dev/null; } |
          sort -un | grep -vx "$$" )
  [ -z "$pids" ] && return 0
  # shellcheck disable=SC2086
  ps -o pid=,command= -p $(echo $pids | tr ' ' ',') 2>/dev/null
}

# leak_check : 0 when no Wine process is alive; otherwise prints them and returns 1.
leak_check() {
  local l
  l=$(leak_list)
  [ -z "$l" ] && return 0
  echo "leak_check: Wine processes alive:" >&2
  echo "$l" >&2
  return 1
}

# wait_quiet [MAX_SECS] : wait (default at most 30 min, polling every $WTM_LOCK_POLL or 10 s) until no
# Wine process is alive, without holding any lock. Someone else's leak is theirs to clean up; we only
# refuse to add a second Wine tree next to it. Returns 1 (printing what is alive) on timeout.
wait_quiet() {
  local max="${1:-1800}" poll="${WTM_LOCK_POLL:-10}" waited=0
  until [ -z "$(leak_list)" ]; do
    if [ "$waited" -ge "$max" ]; then leak_check; return 1; fi
    sleep "$poll"; waited=$((waited + poll))
  done
}

# pe_mark_builtin FILE : write Wine's 17-byte builtin stamp ("Wine builtin DLL\0") at offset 0x40 of
# FILE, in place (the derived-artifact transform of ARCHITECTURE §8.3). Refuses a file that is not an
# MZ image, or whose PE header starts before 0x51, where the stamp would overwrite the header instead
# of the DOS stub. Never point it at a pinned artifact: mark a clone.
pe_mark_builtin() {
  /usr/bin/perl -e '
    my $f = shift;
    open(my $h, "+<", $f) or die "pe_mark_builtin: open $f: $!\n"; binmode $h;
    (read($h, my $b, 0x40) // 0) == 0x40 or die "pe_mark_builtin: $f: shorter than 0x40 bytes\n";
    substr($b, 0, 2) eq "MZ" or die "pe_mark_builtin: $f: not an MZ image\n";
    my $lf = unpack("V", substr($b, 0x3c, 4));
    $lf >= 0x51 or die sprintf("pe_mark_builtin: %s: e_lfanew 0x%x < 0x51, the stamp would overwrite the PE header\n", $f, $lf);
    seek($h, 0x40, 0) or die "seek: $!\n";
    print $h "Wine builtin DLL\0" or die "write: $!\n";
    close($h) or die "close: $!\n";' "$1"
}

# pe_has_builtin_stamp FILE : 0 when FILE carries the builtin stamp at 0x40 (follows symlinks).
pe_has_builtin_stamp() {
  /usr/bin/perl -e '
    open(my $h, "<", shift) or exit 2; binmode $h;
    seek($h, 0x40, 0) or exit 2; (read($h, my $b, 16) // 0) == 16 or exit 1;
    exit($b eq "Wine builtin DLL" ? 0 : 1);' "$1"
}

# --- PrefixLink, the shape ARCHITECTURE §9.2 describes -------------------------------------------
# A case directory C mirrors $DATA/prefixes/<id>/: C/pfx is the Wine prefix and C/.wintomac holds the
# displaced originals and the link manifest (links.tsv: slot, dll, target, original sha, target sha).

# plink_apply C SLOT TARGET [DLL] : SLOT is system32 or syswow64. Moves Wine's original DLL (default
# ddraw.dll) to C/.wintomac/displaced/SLOT/, symlinks pfx/drive_c/windows/SLOT/DLL -> TARGET and
# appends the swap to the manifest.
plink_apply() {
  local c="$1" slot="$2" tgt="$3" dll="${4:-ddraw.dll}"
  local link="$c/pfx/drive_c/windows/$slot/$dll" disp="$c/.wintomac/displaced/$slot"
  if [ -L "$link" ] || [ ! -f "$link" ]; then echo "plink_apply: $link is not a regular file" >&2; return 1; fi
  [ -f "$tgt" ] || { echo "plink_apply: target $tgt missing" >&2; return 1; }
  [ -e "$disp/$dll" ] && { echo "plink_apply: $disp/$dll already displaced" >&2; return 1; }
  mkdir -p "$disp" || return 1
  local osha tsha
  osha=$(sha256 "$link"); tsha=$(sha256 "$tgt")
  mv "$link" "$disp/$dll" || return 1
  ln -s "$tgt" "$link" || { mv "$disp/$dll" "$link"; return 1; }
  printf '%s\t%s\t%s\t%s\t%s\n' "$slot" "$dll" "$tgt" "$osha" "$tsha" >> "$c/.wintomac/links.tsv"
}

# plink_field C SLOT FIELD [DLL] : read one manifest field (target | orig_sha | target_sha).
plink_field() {
  local c="$1" slot="$2" field="$3" dll="${4:-ddraw.dll}" col
  case "$field" in target) col=3 ;; orig_sha) col=4 ;; target_sha) col=5 ;; *) return 2 ;; esac
  awk -F'\t' -v s="$slot" -v d="$dll" -v c="$col" '$1 == s && $2 == d { v = $c } END { if (v == "") exit 1; print v }' \
    "$c/.wintomac/links.tsv"
}

# classify_slot LINK TARGET TARGET_SHA_BEFORE WINE_SHA : what happened to one PrefixLink slot.
#   kept      LINK is still a symlink to TARGET and TARGET's bytes are unchanged
#   restored  LINK is still a symlink to TARGET, but TARGET now holds Wine's builtin: Wine wrote its DLL
#             back through the link (the link survives, the pinned file behind it does not)
#   replaced  LINK is now a regular file holding Wine's builtin: the symlink is gone
#   removed   nothing is left at LINK
#   other:<why>  anything else (relinked, copied, regular-file, target-changed, not-a-file)
classify_slot() {
  local link="$1" tgt="$2" tsha0="$3" wsha="$4" now
  if [ -L "$link" ]; then
    [ "$(readlink "$link")" = "$tgt" ] || { echo "other:relinked"; return 0; }
    now=$(sha256 "$tgt")
    if [ "$now" = "$tsha0" ]; then echo kept
    elif [ "$now" = "$wsha" ]; then echo restored
    else echo "other:target-changed"; fi
  elif [ -f "$link" ]; then
    now=$(sha256 "$link")
    if [ "$now" = "$wsha" ]; then echo replaced
    elif [ "$now" = "$tsha0" ]; then echo "other:copied"
    else echo "other:regular-file"; fi
  elif [ -e "$link" ]; then echo "other:not-a-file"
  else echo removed; fi
}

# plink_reapply C SLOT PRISTINE [DLL] : the reconcile step WP-1.2 needs after `wineboot -u`. Puts the
# slot back to "symlink -> manifest target, target bytes = manifest sha". Whatever wineboot left at the
# slot is kept as evidence in displaced/SLOT/DLL.after-wineboot-u; a target that Wine overwrote is
# re-cloned from PRISTINE (in the product: re-verify or reinstall the artifact). Prints what it did:
# unchanged | relinked | target-recloned | relinked+target-recloned.
plink_reapply() {
  local c="$1" slot="$2" pristine="$3" dll="${4:-ddraw.dll}"
  local link="$c/pfx/drive_c/windows/$slot/$dll" disp="$c/.wintomac/displaced/$slot"
  local tgt tsha did=""
  tgt=$(plink_field "$c" "$slot" target "$dll") || return 1
  tsha=$(plink_field "$c" "$slot" target_sha "$dll") || return 1
  if [ "$(sha256 "$tgt")" != "$tsha" ]; then
    [ "$(sha256 "$pristine")" = "$tsha" ] || { echo "plink_reapply: pristine $pristine does not match the manifest" >&2; return 1; }
    local tdir dmode fmode
    tdir=$(dirname "$tgt"); dmode=$(stat -f %Lp "$tdir"); fmode=$(stat -f %Lp "$tgt")
    chmod u+w "$tdir" || return 1
    rm -f "$tgt" && cp -c "$pristine" "$tgt" || { chmod "$dmode" "$tdir"; return 1; }
    chmod "$fmode" "$tgt"; chmod "$dmode" "$tdir"       # keep the store's read-only or writable shape
    did="target-recloned"
  fi
  if [ ! -L "$link" ] || [ "$(readlink "$link")" != "$tgt" ]; then
    mkdir -p "$disp"
    if [ -e "$link" ] || [ -L "$link" ]; then mv "$link" "$disp/$dll.after-wineboot-u" || return 1; fi
    ln -s "$tgt" "$link" || return 1
    did="relinked${did:++$did}"
  fi
  echo "${did:-unchanged}"
}

# plink_revert C SLOT [DLL] : undo one swap. Whatever sits at the slot (our symlink, or a file wineboot
# wrote) is removed, the displaced original moves back, and its sha256 is checked against the manifest.
# Prints "byte-identical" or "differs"; returns 1 when the original is missing or differs.
plink_revert() {
  local c="$1" slot="$2" dll="${3:-ddraw.dll}"
  local link="$c/pfx/drive_c/windows/$slot/$dll" disp="$c/.wintomac/displaced/$slot"
  local osha
  osha=$(plink_field "$c" "$slot" orig_sha "$dll") || return 1
  [ -f "$disp/$dll" ] || { echo "plink_revert: $disp/$dll missing" >&2; return 1; }
  if [ -L "$link" ] || [ -e "$link" ]; then rm -f "$link" || return 1; fi
  mv "$disp/$dll" "$link" || return 1
  if [ "$(sha256 "$link")" = "$osha" ]; then echo byte-identical; else echo differs; return 1; fi
}

# probe_kind LOG : the kind= line that ddprobe32.exe printed (cnc-ddraw | cnc-ddraw-marked |
# wine-builtin | other | not-loaded), or "no-output" when the probe printed nothing usable.
probe_kind() {
  local k
  k=$(tr -d '\r' < "$1" 2>/dev/null | sed -n 's/^kind=//p' | tail -1)
  echo "${k:-no-output}"
}

# setupapi_action TRACE_LINES ARCH : what one setupapi pass of `wineboot -u` did with ddraw.dll, read from
# the +setupapi lines run.sh extracts (logs/wineboot-u.ddraw.txt). ARCH is x86_64-windows (the pass that
# fills system32) or i386-windows (the WoW64 pass that fills syswow64). A WoW64 process sees syswow64 as
# C:\windows\system32, so the destination path cannot tell the passes apart; the process id can: the pid
# that installed ARCH\ddrawex.dll (the control run.sh deletes) is that pass.
#   not-a-fake-dll        "… is not a fake dll, not overwriting it" (writable, unstamped target)
#   failed-to-create(NN)  "failed to create … (error=NN)": the read+write open through the link failed
#                         and CREATE_NEW then found the name taken (80 = ERROR_FILE_EXISTS)
#   rewritten             "install_fake_dll …ARCH\ddraw.dll -> …": Wine wrote its builtin to the slot
#   none                  that pass printed nothing about ddraw.dll (for example without +setupapi)
#   unknown-pass          no control line identifies the pass
setupapi_action() {
  awk -v arch="$2" '
    { p = substr($0, 1, index($0, ":") - 1); pid[NR] = p; line[NR] = $0 }
    index($0, arch "\\\\ddrawex.dll") && !(p in mine) { mine[p] = 1; nm++ }
    END {
      if (!nm) { print "unknown-pass"; exit }
      for (i = 1; i <= NR; i++) {
        if (!(pid[i] in mine) || !index(line[i], "\\\\ddraw.dll\"")) continue
        if (index(line[i], "is not a fake dll")) { print "not-a-fake-dll"; exit }
        if (index(line[i], "failed to create")) {
          e = line[i]; sub(/.*error=/, "", e); sub(/\).*/, "", e); print "failed-to-create(" e ")"; exit
        }
        if (index(line[i], " -> ")) { print "rewritten"; exit }
      }
      print "none"
    }' "$1"
}

# case_outcome SYS32_OUTCOME WOW64_OUTCOME : one word for a case; "mixed(...)" when the slots disagree.
case_outcome() {
  if [ "$1" = "$2" ]; then echo "$1"; else echo "mixed(system32=$1,syswow64=$2)"; fi
}
