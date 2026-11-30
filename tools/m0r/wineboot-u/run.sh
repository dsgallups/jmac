#!/bin/bash
# run.sh: WP-0R.3. Does `wineboot -u` keep, replace or restore PrefixLink symlinks on Sikarugir?
#
#   tools/m0r/wineboot-u/run.sh [case ...]
#   cases (default: all four, in this order):
#     native-ro   cnc-ddraw 7.1.0.0's ddraw.dll as shipped (unmarked), the PrefixLink flavour
#                 (ARCHITECTURE §8.3), in a read-only store: file 0444, directory 0555 (§5)
#     builtin-ro  the same DLL with Wine's builtin stamp written at 0x40 into a clone, read-only store
#     native-rw   unmarked, writable store file (what an unprotected store would see)
#     builtin-rw  builtin-marked, writable store file
#   env: KEEP=1 keeps each case's prefix; TRACE=0 runs `wineboot -u` without +setupapi tracing.
#
# Per case (outputs in $DEV/m0r/wineboot-u/runs/<run-id>/cases/<case>/):
#   1. APFS-clone the settled Sikarugir template (spike S01 Q3's prefixes/rt/t-sik) into pfx/.
#   2. Clone cnc-ddraw's ddraw.dll into store/{system32,syswow64}/ddraw.dll (one target per slot, so the
#      slots cannot disturb each other) and mark or protect it; keep a pristine copy for reconcile.
#   3. Control: delete Wine's ddrawex.dll from both slots. It comes back only if wineboot -u's DLL pass ran.
#   4. PrefixLink both slots: Wine's ddraw.dll -> .wintomac/displaced/<slot>/, symlink -> store, manifest.
#      system32 is the slot the WP names; syswow64 is where a 32-bit DLL such as cnc-ddraw really goes.
#   5. Under the wine lock, after a leak check that must find nothing: 32-bit load probe, `wineboot -u`,
#      server down, classify both slots, probe, reconcile (plink_reapply) when a slot was not kept, probe;
#      then the leak check again, and only then unlock.
#   6. Revert both swaps (no Wine) and check that Wine's originals come back byte-identical.
# Results: results.tsv (one row per case and slot), summary.txt (summarize.sh), run.log.
# Nothing here renders: wineboot and a LoadLibrary probe only, so no GPU load and no fullscreen.
set -u
. "$(dirname "$0")/lib.sh"

CASES="${*:-native-ro builtin-ro native-rw builtin-rw}"
for cs in $CASES; do
  case "$cs" in native-ro|builtin-ro|native-rw|builtin-rw) ;; *) echo "unknown case: $cs" >&2; exit 2 ;; esac
done

RUN_ID="$(date +%Y%m%d-%H%M%S)"
RUN="$OUT/runs/$RUN_ID"
PROBE="$OUT/bin/ddprobe32.exe"
TSV="$RUN/results.tsv"
LOCKED=0
CUR_PFX=""
if [ "${TRACE:-1}" = 1 ]; then WBDEBUG="err+all,fixme-all,+setupapi"; else WBDEBUG="err+all,fixme-all"; fi
mkdir -p "$RUN/cases" "$CWD0"
ln -sfn "runs/$RUN_ID" "$OUT/latest"

log() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" | tee -a "$RUN/run.log" >&2; }

cleanup() {
  local rc=$?
  trap - EXIT
  if [ -n "$CUR_PFX" ]; then log "cleanup: stopping the server of $CUR_PFX"; stop_server "$CUR_PFX"; fi
  if [ "$LOCKED" = 1 ]; then
    if leak_check 2>>"$RUN/run.log"; then wtm_unlock wine
    else log "cleanup: LEAK; wine.lock stays held by pid $$ and becomes stale when this script exits"; rc=1; fi
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Wine's own files per slot: the builtin ddraw.dll (what wineboot -u would write) and the control.
wine_sha()  { case "$1" in system32) echo "$WSHA_system32" ;; syswow64) echo "$WSHA_syswow64" ;; esac; }
ctrl_sha()  { case "$1" in system32) echo "$XSHA_system32" ;; syswow64) echo "$XSHA_syswow64" ;; esac; }

# --- preflight: pinned inputs, a pristine template, space -------------------------------------
preflight() {
  local f s ok=1 zsha avail
  for f in "$SIK/bin/wine" "$SIK/bin/wineserver" "$SIK/lib/wine/x86_64-unix/ntdll.so" \
           "$GCENX_LIB/libMoltenVK.dylib" "$MVK_ICD" "$CNC_ZIP" "$CNC_DLL" \
           "$TEMPLATE/system.reg" "$TEMPLATE/.update-timestamp"; do
    [ -e "$f" ] || { log "preflight: missing $f"; ok=0; }
  done
  [ "$ok" = 1 ] || return 1
  [ "$(sha256 "$CNC_ZIP")" = "$CNC_ZIP_SHA" ] || { log "preflight: cnc-ddraw.zip does not match its pin"; return 1; }
  CNC_SHA=$(sha256 "$CNC_DLL")
  zsha=$(unzip -p "$CNC_ZIP" ddraw.dll | shasum -a 256 | awk '{print $1}')
  [ "$zsha" = "$CNC_SHA" ] || { log "preflight: extracted ddraw.dll differs from the pinned archive"; return 1; }
  WSHA_system32=$(sha256 "$SIK/lib/wine/x86_64-windows/ddraw.dll")
  WSHA_syswow64=$(sha256 "$SIK/lib/wine/i386-windows/ddraw.dll")
  XSHA_system32=$(sha256 "$SIK/lib/wine/x86_64-windows/ddrawex.dll")
  XSHA_syswow64=$(sha256 "$SIK/lib/wine/i386-windows/ddrawex.dll")
  for s in system32 syswow64; do
    [ "$(sha256 "$TEMPLATE/drive_c/windows/$s/ddraw.dll")" = "$(wine_sha $s)" ] ||
      { log "preflight: template $s/ddraw.dll is not the runtime's builtin"; return 1; }
    [ "$(sha256 "$TEMPLATE/drive_c/windows/$s/ddrawex.dll")" = "$(ctrl_sha $s)" ] ||
      { log "preflight: template $s/ddrawex.dll is not the runtime's builtin"; return 1; }
  done
  avail=$(df -k "$DEV" | awk 'NR == 2 { print $4 }')
  [ "$avail" -ge $((5 * 1024 * 1024)) ] || { log "preflight: less than 5 GB free under \$DEV"; return 1; }
  log "preflight ok: cnc-ddraw ddraw.dll $CNC_SHA = archive member; Wine ddraw x64 $WSHA_system32, i386 $WSHA_syswow64; $((avail / 1024 / 1024)) GB free"
}

build_probe() {
  mkdir -p "$OUT/bin"
  if [ ! -f "$PROBE" ] || [ "$TOOL/ddprobe.c" -nt "$PROBE" ]; then
    if ! command -v i686-w64-mingw32-gcc >/dev/null; then
      log "probe: i686-w64-mingw32-gcc missing; probe runs are skipped"; PROBE=""; return 0
    fi
    deadline 120 i686-w64-mingw32-gcc -O2 -std=gnu11 -Wall -Wextra -static -static-libgcc -s \
      -o "$PROBE" "$TOOL/ddprobe.c" || { log "probe: build failed"; return 1; }
  fi
  log "probe: $PROBE sha256 $(sha256 "$PROBE")"
}

# state C : the two slots, their targets and the control files, one line each.
state() {
  local c="$1" s f
  for s in system32 syswow64; do
    for f in ddraw.dll ddrawex.dll; do
      f="$c/pfx/drive_c/windows/$s/$f"
      printf '%s\t%s\t%s\n' "${f#"$c"/}" "$(stat -f '%Sp %z%SY' "$f" 2>/dev/null || echo missing)" "$(sha256 "$f")"
    done
    f="$c/store/$s/ddraw.dll"
    printf '%s\t%s\t%s\n' "${f#"$c"/}" "$(stat -f '%Sp %z' "$f" 2>/dev/null || echo missing)" "$(sha256 "$f")"
  done
  printf 'pfx/.update-timestamp\t%s\n' "$(cat "$c/pfx/.update-timestamp" 2>/dev/null || echo missing)"
}

# run_probe C TAG : run ddprobe32.exe with ddraw=n,b; prints the probe kind (or "skipped").
run_probe() {
  local c="$1" tag="$2" out="$1/logs/probe-$2.log" r
  [ -n "$PROBE" ] || { echo skipped; return 0; }
  [ -f "$c/probe/ddprobe32.exe" ] || cp -c "$PROBE" "$c/probe/ddprobe32.exe"
  : > "$out"
  export WTO=30
  r=$(timeit "$out" "$TOOL/wrun.sh" "$c/pfx" WINEDEBUG=err+all,fixme-all,+loaddll \
        WINEDLLOVERRIDES="ddraw=n,b;winemenubuilder.exe=d;winedbg.exe=d" -- WINE "$c/probe/ddprobe32.exe")
  unset WTO
  stop_server "$c/pfx"
  log "[$(basename "$c")] probe $tag: $(probe_kind "$out") (${r% *} s, rc ${r#* })"
  probe_kind "$out"
}

# slot_outcome C S : classify_slot for one slot of a case.
slot_outcome() {
  classify_slot "$1/pfx/drive_c/windows/$2/ddraw.dll" "$1/store/$2/ddraw.dll" \
    "$(plink_field "$1" "$2" target_sha)" "$(wine_sha "$2")"
}

# slot_control C S : did wineboot -u put Wine's ddrawex.dll back? restored | missing | other
slot_control() {
  local f="$1/pfx/drive_c/windows/$2/ddrawex.dll"
  if [ "$(sha256 "$f")" = "$(ctrl_sha "$2")" ]; then echo restored
  elif [ -e "$f" ]; then echo other
  else echo missing; fi
}

# slot_setupapi C S : what the setupapi pass that fills slot S did with ddraw.dll (setupapi_action).
slot_setupapi() {
  case "$WBDEBUG" in *+setupapi*) ;; *) echo untraced; return 0 ;; esac   # TRACE=0: no lines to read
  case "$2" in
    system32) setupapi_action "$1/logs/wineboot-u.ddraw.txt" x86_64-windows ;;
    syswow64) setupapi_action "$1/logs/wineboot-u.ddraw.txt" i386-windows ;;
  esac
}

run_case() {
  local cs="$1" flavour="${1%-*}" mode="${1#*-}"
  local c="$RUN/cases/$1" s r clone_s wb_s wb_rc pb pa pr="n/a" ts0 ts1 rewritten
  local o32 o64 x32 x64 re32="n/a" re64="n/a" rv32 rv64
  mkdir -p "$c/logs" "$c/probe" "$c/.wintomac"

  # 1. prefix
  r=$(timeit "$c/logs/clone.log" "${DL[@]}" 300 /bin/cp -c -R "$TEMPLATE" "$c/pfx")
  clone_s=${r% *}
  [ "${r#* }" = 0 ] || { log "[$cs] clone failed (rc ${r#* })"; return 1; }
  # 2. store, plus pristine copies for reconcile
  for s in system32 syswow64; do
    mkdir -p "$c/store/$s" "$c/pristine/$s"
    cp -c "$CNC_DLL" "$c/store/$s/ddraw.dll" || return 1
    if [ "$flavour" = builtin ]; then pe_mark_builtin "$c/store/$s/ddraw.dll" || return 1; fi
    cp -c "$c/store/$s/ddraw.dll" "$c/pristine/$s/ddraw.dll" || return 1
    if [ "$mode" = ro ]; then chmod 0444 "$c/store/$s/ddraw.dll"; chmod 0555 "$c/store/$s"; fi
  done
  # 3. control, 4. PrefixLink
  for s in system32 syswow64; do
    rm -f "$c/pfx/drive_c/windows/$s/ddrawex.dll"
    plink_apply "$c" "$s" "$c/store/$s/ddraw.dll" || { log "[$cs] plink_apply $s failed"; return 1; }
  done
  state "$c" > "$c/state-before.txt"
  ts0=$(cat "$c/pfx/.update-timestamp")
  log "[$cs] prepared (clone $clone_s s): system32 and syswow64 ddraw.dll -> store ($flavour, $mode); ddrawex.dll deleted"

  # 5. Wine, under the lock
  # Take the lock only on a quiet machine, and re-check under the lock (a leak from a run that already
  # released the lock does not count as free). Three attempts, each waiting at most 30 min.
  local attempt
  for attempt in 1 2 3; do
    log "[$cs] waiting for a quiet machine and wine.lock (attempt $attempt)"
    wait_quiet 1800 2>>"$RUN/run.log" || { log "[$cs] Wine processes stayed alive for 30 min (see run.log)"; return 1; }
    wtm_lock wine || { log "[$cs] could not take wine.lock"; return 1; }
    LOCKED=1
    leak_check 2>>"$RUN/run.log" && break
    log "[$cs] Wine processes alive under our lock; released it and waiting again (see run.log)"
    wtm_unlock wine; LOCKED=0
  done
  [ "$LOCKED" = 1 ] || { log "[$cs] no quiet machine after 3 attempts"; return 1; }
  memcheck || { wtm_unlock wine; LOCKED=0; return 1; }
  CUR_PFX="$c/pfx"
  pb=$(run_probe "$c" before)
  touch "$c/.stamp"; sleep 1
  log "[$cs] wineboot -u (WINEDEBUG=$WBDEBUG, deadline 240 s)"
  export WTO=240
  r=$(timeit "$c/logs/wineboot-u.log" "$TOOL/wrun.sh" "$c/pfx" WINEDEBUG="$WBDEBUG" -- WINE wineboot -u)
  unset WTO
  wb_s=${r% *}; wb_rc=${r#* }
  stop_server "$c/pfx"
  o32=$(slot_outcome "$c" system32); o64=$(slot_outcome "$c" syswow64)
  x32=$(slot_control "$c" system32); x64=$(slot_control "$c" syswow64)
  rewritten=$(find "$c/pfx/drive_c/windows/system32" "$c/pfx/drive_c/windows/syswow64" -type f -newer "$c/.stamp" | wc -l | tr -d ' ')
  ts1=$(cat "$c/pfx/.update-timestamp" 2>/dev/null || echo missing)
  state "$c" > "$c/state-after-wineboot-u.txt"
  log "[$cs] wineboot -u: $wb_s s, rc $wb_rc; system32=$o32 syswow64=$o64; control ddrawex system32=$x32 syswow64=$x64; $rewritten files rewritten"
  pa=$(run_probe "$c" after)
  if [ "$o32" != kept ] || [ "$o64" != kept ]; then
    re32=$(plink_reapply "$c" system32 "$c/pristine/system32/ddraw.dll") || re32=failed
    re64=$(plink_reapply "$c" syswow64 "$c/pristine/syswow64/ddraw.dll") || re64=failed
    state "$c" > "$c/state-after-reapply.txt"
    log "[$cs] reconcile: system32=$re32 syswow64=$re64 -> $(slot_outcome "$c" system32)/$(slot_outcome "$c" syswow64)"
    pr=$(run_probe "$c" reapplied)
  fi
  CUR_PFX=""
  if ! leak_check 2>>"$RUN/run.log"; then
    stop_server "$c/pfx"
    leak_check 2>>"$RUN/run.log" || { log "[$cs] LEAK after wineserver -k (see run.log)"; return 1; }
  fi
  wtm_unlock wine; LOCKED=0
  log "[$cs] leak check passed, wine.lock released"

  # 6. revert (no Wine)
  rv32=$(plink_revert "$c" system32) || rv32="${rv32:-failed}"
  rv64=$(plink_revert "$c" syswow64) || rv64="${rv64:-failed}"
  state "$c" > "$c/state-after-revert.txt"
  log "[$cs] revert: system32=$rv32 syswow64=$rv64"

  # evidence: the setupapi lines about our two DLLs, then compress the full trace
  grep -a -E 'ddraw(ex)?\.dll' "$c/logs/wineboot-u.log" | grep -a -E 'not a fake dll|failed to (create|write)| -> ' \
    | tr -d '\r' > "$c/logs/wineboot-u.ddraw.txt"
  gzip -f "$c/logs/wineboot-u.log"
  row() {  # row SLOT OUTCOME CONTROL REAPPLY REVERT
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
      "$RUN_ID" "$cs" "$1" "$2" "$3" "$rewritten" "$wb_s" "$wb_rc" "$clone_s" "$pb" "$pa" "$4" "$pr" "$5" \
      "$ts0" "$ts1" "$(slot_setupapi "$c" "$1")" >> "$TSV"
  }
  row system32 "$o32" "$x32" "$re32" "$rv32"
  row syswow64 "$o64" "$x64" "$re64" "$rv64"
  return 0
}

# --- main ---------------------------------------------------------------------------------------
log "run $RUN_ID: cases $CASES; template $TEMPLATE; runtime $SIK"
preflight || exit 2
build_probe || exit 2
printf 'run\tcase\tslot\toutcome\tcontrol_ddrawex\tfiles_rewritten\twineboot_s\twineboot_rc\tclone_s\tprobe_before\tprobe_after\treapply\tprobe_reapplied\trevert\tts_before\tts_after\tsetupapi\n' > "$TSV"
touch "$RUN/.runtime-stamp"; n0=$(find "$SIK" | wc -l | tr -d ' ')
fail=0
for cs in $CASES; do
  run_case "$cs" || { fail=1; log "[$cs] FAILED"; }
  [ "$LOCKED" = 1 ] && break                 # a leak we could not clear: stop, keep everything for the post-mortem
  chmod -R u+w "$RUN/cases/$cs/store" 2>/dev/null
  if [ "${KEEP:-0}" != 1 ]; then rm -rf "$RUN/cases/$cs/pfx"; fi
done
n1=$(find "$SIK" | wc -l | tr -d ' '); nn=$(find "$SIK" -newer "$RUN/.runtime-stamp" | wc -l | tr -d ' ')
echo "runtime_integrity entries_before=$n0 entries_after=$n1 newer_than_start=$nn" > "$RUN/runtime-integrity.txt"
log "runtime integrity: entries before=$n0 after=$n1, newer than start=$nn"
"$TOOL/summarize.sh" "$RUN" | tee "$RUN/summary.txt"
exit "$fail"
