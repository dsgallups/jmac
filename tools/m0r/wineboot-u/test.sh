#!/bin/bash
# test.sh: offline self-test for tools/m0r/wineboot-u. No Wine, no network, and no lock on the real
# $DEV: WTM_M0R_DEV points every path at a throwaway directory. Every check asserts; the script prints
# one "ok"/"FAIL" line per check and exits 1 if any check failed.
#
#   tools/m0r/wineboot-u/test.sh
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REAL_DEV="$HOME/Library/Application Support/wintomac-dev"
T=$(mktemp -d "${TMPDIR:-/tmp}/wtm-wbu-test.XXXXXX") || exit 2
export WTM_M0R_DEV="$T/dev" WTM_LOCK_POLL=1
# shellcheck source=lib.sh
. "$HERE/lib.sh"

npass=0; nfail=0
ok()  { npass=$((npass + 1)); echo "ok   $*"; }
bad() { nfail=$((nfail + 1)); echo "FAIL $*"; }
check() { local d="$1"; shift; if "$@"; then ok "$d"; else bad "$d"; fi; }
eq() { [ "$1" = "$2" ] || { echo "     expected [$2], got [$1]" >&2; return 1; }; }
cleanup() { chmod -R u+w "$T" 2>/dev/null; rm -rf "$T"; }
trap cleanup EXIT

# mkpe FILE E_LFANEW : a 512-byte fake PE image (MZ, e_lfanew, "PE\0\0") with deterministic filler.
mkpe() {
  /usr/bin/perl -e 'my ($f, $lf) = @ARGV; $lf = oct($lf) if $lf =~ /^0/; my $b = join("", map { chr($_ % 251) } 0 .. 511);
    substr($b, 0, 2) = "MZ"; substr($b, 0x3c, 4) = pack("V", $lf);
    substr($b, $lf, 4) = "PE\0\0" if $lf + 4 <= 512;
    open(my $h, ">", $f) or die; binmode $h; print $h $b; close $h;' "$1" "$2"
}
# same_except_stamp A B : A and B differ only in bytes 0x40..0x50, and B holds the stamp there.
same_except_stamp() {
  /usr/bin/perl -e 'local $/; open(my $a, "<", $ARGV[0]) or die; open(my $b, "<", $ARGV[1]) or die;
    binmode $a; binmode $b; my $x = <$a>; my $y = <$b>;
    exit 1 unless length($x) == length($y) && substr($y, 0x40, 17) eq "Wine builtin DLL\0";
    substr($x, 0x40, 17) = ""; substr($y, 0x40, 17) = ""; exit($x eq $y ? 0 : 1);' "$1" "$2"
}

echo "# builtin stamp (pe_mark_builtin, pe_has_builtin_stamp)"
mkpe "$T/a.dll" 0x80; cp "$T/a.dll" "$T/a0.dll"
check "unmarked image has no stamp" eval '! pe_has_builtin_stamp "$T/a.dll"'
check "mark a PE with e_lfanew 0x80" pe_mark_builtin "$T/a.dll"
check "marked image carries the stamp" pe_has_builtin_stamp "$T/a.dll"
check "marking changes only bytes 0x40..0x50" same_except_stamp "$T/a0.dll" "$T/a.dll"
mkpe "$T/b.dll" 0x40; bsha=$(sha256 "$T/b.dll")
check "refuse e_lfanew 0x40 (would hit the PE header)" eval '! pe_mark_builtin "$T/b.dll" 2>/dev/null'
check "refused image is unchanged" eq "$(sha256 "$T/b.dll")" "$bsha"
printf 'not a PE image at all, but long enough to have 0x40 bytes of something in it.....' > "$T/c.dll"
csha=$(sha256 "$T/c.dll")
check "refuse a non-MZ file" eval '! pe_mark_builtin "$T/c.dll" 2>/dev/null'
check "refused non-MZ file is unchanged" eq "$(sha256 "$T/c.dll")" "$csha"
printf 'MZ' > "$T/d.dll"
check "refuse a file shorter than 0x40" eval '! pe_mark_builtin "$T/d.dll" 2>/dev/null'
real_cnc="$REAL_DEV/renderers/cnc-ddraw-7.1.0.0/ddraw.dll"
if [ -f "$real_cnc" ]; then
  rsha=$(sha256 "$real_cnc"); cp -c "$real_cnc" "$T/cnc.dll"
  check "mark a clone of the real cnc-ddraw ddraw.dll (e_lfanew 0x128)" pe_mark_builtin "$T/cnc.dll"
  check "real cnc-ddraw clone: only the stamp bytes differ" same_except_stamp "$real_cnc" "$T/cnc.dll"
  check "the pinned cnc-ddraw file itself is untouched" eq "$(sha256 "$real_cnc")" "$rsha"
else
  echo "skip real cnc-ddraw checks ($real_cnc absent)"
fi

echo "# PrefixLink apply, classify, reconcile, revert"
# fresh_case : a fake case dir with Wine-like originals in both slots and one store file per slot.
fresh_case() {
  C="$T/case"; chmod -R u+w "$C" 2>/dev/null; rm -rf "$C"
  local s
  for s in system32 syswow64; do
    mkdir -p "$C/pfx/drive_c/windows/$s" "$C/store/$s" "$C/pristine/$s"
    printf 'wine builtin ddraw for %s' "$s" > "$C/pfx/drive_c/windows/$s/ddraw.dll"
    printf 'cnc-ddraw for %s' "$s" > "$C/store/$s/ddraw.dll"
    cp "$C/store/$s/ddraw.dll" "$C/pristine/$s/ddraw.dll"
  done
  W32=$(sha256 "$C/pfx/drive_c/windows/system32/ddraw.dll")
  CNC32=$(sha256 "$C/store/system32/ddraw.dll")
  L="$C/pfx/drive_c/windows/system32/ddraw.dll"; TG="$C/store/system32/ddraw.dll"
  plink_apply "$C" system32 "$TG" && plink_apply "$C" syswow64 "$C/store/syswow64/ddraw.dll"
}
outcome() { classify_slot "$L" "$TG" "$CNC32" "$W32"; }

check "apply both slots" fresh_case
check "slot is a symlink to the store target" eq "$(readlink "$L")" "$TG"
check "Wine's original is displaced byte-identical" eq "$(sha256 "$C/.wintomac/displaced/system32/ddraw.dll")" "$W32"
check "manifest has one row per slot" eq "$(wc -l < "$C/.wintomac/links.tsv" | tr -d ' ')" 2
check "manifest records the original sha" eq "$(plink_field "$C" system32 orig_sha)" "$W32"
check "manifest records the target sha" eq "$(plink_field "$C" system32 target_sha)" "$CNC32"
check "manifest records the target" eq "$(plink_field "$C" system32 target)" "$TG"
check "a second apply on a linked slot is refused" eval '! plink_apply "$C" system32 "$TG" 2>/dev/null'
check "untouched link classifies as kept" eq "$(outcome)" kept

fresh_case; cat "$C/.wintomac/displaced/system32/ddraw.dll" > "$L"     # Wine writes through the link
check "write-through classifies as restored" eq "$(outcome)" restored
check "reconcile re-clones the overwritten target" eq "$(plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll")" target-recloned
check "after reconcile: kept" eq "$(outcome)" kept

fresh_case; rm "$L"; cp "$C/.wintomac/displaced/system32/ddraw.dll" "$L"   # link replaced by Wine's file
check "regular Wine file classifies as replaced" eq "$(outcome)" replaced
check "reconcile relinks a replaced slot" eq "$(plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll")" relinked
check "after reconcile: kept" eq "$(outcome)" kept
check "reconcile keeps what wineboot left as evidence" eq "$(sha256 "$C/.wintomac/displaced/system32/ddraw.dll.after-wineboot-u")" "$W32"

fresh_case; rm "$L"
check "empty slot classifies as removed" eq "$(outcome)" removed
check "reconcile relinks a removed slot" eq "$(plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll")" relinked
check "reconcile of a kept slot does nothing" eq "$(plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll")" unchanged

fresh_case; rm "$L"; printf 'something else' > "$L"
check "unknown regular file classifies as other:regular-file" eq "$(outcome)" other:regular-file
fresh_case; rm "$L"; cp "$TG" "$L"
check "a copy of our DLL classifies as other:copied" eq "$(outcome)" other:copied
fresh_case; ln -sfn "$C/pristine/system32/ddraw.dll" "$L"
check "a link to another target classifies as other:relinked" eq "$(outcome)" other:relinked
fresh_case; chmod u+w "$TG"; printf 'mangled' > "$TG"
check "a target with unknown bytes classifies as other:target-changed" eq "$(outcome)" other:target-changed

fresh_case; chmod 0444 "$TG"; chmod 0555 "$(dirname "$TG")"
check "read-only store: writing through the link fails" eval '! ( printf x > "$L" ) 2>/dev/null'
check "read-only store: still kept" eq "$(outcome)" kept
chmod 0755 "$(dirname "$TG")"; chmod 0644 "$TG"; cat "$C/.wintomac/displaced/system32/ddraw.dll" > "$TG"
chmod 0444 "$TG"; chmod 0555 "$(dirname "$TG")"
check "read-only store, overwritten target: restored" eq "$(outcome)" restored
check "reconcile re-clones into a read-only store" eq "$(plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll")" target-recloned
check "reconcile keeps the file read-only" eq "$(stat -f %Lp "$TG")" 444
check "reconcile keeps the directory read-only" eq "$(stat -f %Lp "$(dirname "$TG")")" 555
check "reconcile with a pristine copy that does not match the manifest is refused" \
  eval 'chmod 0755 "$(dirname "$TG")"; chmod 0644 "$TG"; printf zz > "$TG"; printf yy > "$C/pristine/system32/ddraw.dll"; ! plink_reapply "$C" system32 "$C/pristine/system32/ddraw.dll" 2>/dev/null'

fresh_case
check "revert a kept slot: Wine's original back byte-identical" eq "$(plink_revert "$C" system32)" byte-identical
check "after revert the slot is a regular file again" eval '[ -f "$L" ] && [ ! -L "$L" ]'
check "after revert nothing is left displaced" eval '[ ! -e "$C/.wintomac/displaced/system32/ddraw.dll" ]'
fresh_case; rm "$L"; printf 'what wineboot wrote' > "$L"
check "revert a replaced slot: original back byte-identical" eq "$(plink_revert "$C" system32)" byte-identical
fresh_case; printf 'tampered' > "$C/.wintomac/displaced/syswow64/ddraw.dll"
check "revert notices a tampered original" eval '[ "$(plink_revert "$C" syswow64)" = differs ]'

echo "# wine lock (wtm_lock / wtm_unlock, MILESTONES protocol)"
now=$(date +%s)
kb_sec=$(sysctl -n kern.boottime | /usr/bin/perl -ne 'print $1 if /\{ sec = (\d+),/')
check "boot_time is kern.boottime's sec field" eq "$(boot_time)" "$kb_sec"
check "boot_time is a plausible epoch (2020 .. now)" eval '[ "$(boot_time)" -gt 1577836800 ] && [ "$(boot_time)" -le "$now" ]'
check "legacy_boot_token reproduces the snippet's usec capture" eq "$(legacy_boot_token)" \
  "$(sysctl -n kern.boottime | /usr/bin/perl -ne 'print $1 if /usec = (\d+)/')"
LK="$DEV/wine.lock"
check "take a free lock" wtm_lock wine
check "lock directory exists" test -d "$LK"
check "owner file names this pid and this boot" eval 'read -r p b _ < "$LK.owner" && [ "$p" = "$$" ] && [ "$b" = "$(boot_time)" ]'
wtm_unlock wine
check "unlock removes directory and owner file" eval '[ ! -d "$LK" ] && [ ! -f "$LK.owner" ]'
mkdir "$LK"; sleep 0 & dead=$!; wait "$dead"; echo "$dead $(boot_time) elsewhere" > "$LK.owner"
check "reclaim a lock whose owner pid is dead" eval 'WTM_LOCK_MAX_WAIT=5 wtm_lock wine'
check "reclaimed lock is ours" eval 'read -r p _ < "$LK.owner" && [ "$p" = "$$" ]'
wtm_unlock wine
mkdir "$LK"; sleep 0 & dead=$!; wait "$dead"; echo "$dead $(legacy_boot_token) snippet-owner" > "$LK.owner"
check "reclaim a dead-pid lock written by the MILESTONES snippet (legacy boot token)" eval 'WTM_LOCK_MAX_WAIT=5 wtm_lock wine'
wtm_unlock wine
mkdir "$LK"; echo "$$ 946684800 old-boot" > "$LK.owner"; touch -t 200001010000 "$LK"
check "reclaim a lock that predates this boot" eval 'WTM_LOCK_MAX_WAIT=5 wtm_lock wine'
wtm_unlock wine
mkdir "$LK"; echo "$$ $(boot_time) live-owner" > "$LK.owner"
check "a lock with a live owner times out (rc 1)" eval '! WTM_LOCK_MAX_WAIT=2 wtm_lock wine 2>"$T/lockerr"'
check "the timeout names the owner" grep -q 'live-owner' "$T/lockerr"
check "a held lock is left alone" eval 'read -r _ _ w < "$LK.owner" && [ "$w" = live-owner ]'
rm -f "$LK.owner"; rmdir "$LK"
check "no quoted tilde paths in the tool" eval '! grep -n "\"~/" "$HERE"/lib.sh "$HERE"/run.sh "$HERE"/wrun.sh "$HERE"/summarize.sh'

echo "# deadline and timeit"
check "deadline passes a 0 exit through" deadline 5 true
check "deadline passes a non-zero exit through" eval 'deadline 5 /bin/sh -c "exit 3"; [ $? -eq 3 ]'
t0=$(date +%s)
check "deadline kills a child that overruns" eval '! ( deadline 1 /bin/sleep 5 ) 2>/dev/null'
check "deadline fires within 3 s" eval '[ $(( $(date +%s) - t0 )) -le 3 ]'
check "deadline fails when exec fails (no silent 0)" eval '! deadline 5 /nonexistent/wtm-cmd 2>/dev/null'
r=$(timeit "$T/timeit.log" /bin/sh -c 'echo hello; exit 4')
check "timeit reports the exit code" eq "${r#* }" 4
check "timeit writes the command's output" grep -q '^hello' "$T/timeit.log"
r=$(timeit "$T/timeit2.log" "${DL[@]}" 1 /bin/sleep 5)
check "timeit reports a signal death as 128+SIGALRM" eq "${r#* }" 142

echo "# leak detection"
( exec -a "/wtm-test/lib/wine/x86_64-unix/wine-fake" /bin/sleep 30 ) & fake=$!
sleep 0.5
check "leak_list sees a process that looks like Wine" eval 'leak_list | awk "{print \$1}" | grep -qx "$fake"'
check "leak_check fails while it lives" eval '! leak_check 2>/dev/null'
check "wait_quiet times out while it lives" eval '! WTM_LOCK_POLL=1 wait_quiet 1 2>/dev/null'
kill "$fake" 2>/dev/null; wait "$fake" 2>/dev/null
check "leak_list forgets it once it is gone" eval '! leak_list | awk "{print \$1}" | grep -qx "$fake"'
if [ -z "$(leak_list)" ]; then
  check "wait_quiet returns at once on a quiet machine" eval 'WTM_LOCK_POLL=1 wait_quiet 1'
else
  echo "skip wait_quiet on a quiet machine (other Wine processes are alive right now)"
fi

echo "# probe output, case outcome, summary verdicts"
printf 'module=C:\\windows\\syswow64\\ddraw.dll\r\ncnc_export=yes\r\nbuiltin_stamp=no\r\nkind=cnc-ddraw\r\nPASS probe\r\n' > "$T/probe.log"
check "probe_kind parses CRLF output" eq "$(probe_kind "$T/probe.log")" cnc-ddraw
: > "$T/empty.log"
check "probe_kind of an empty log" eq "$(probe_kind "$T/empty.log")" no-output
# setupapi trace shapes as Sikarugir 11.0_1 prints them (run 20261101-220036; paths shortened).
# 0144 is the x86_64 pass, 0158 the WoW64 pass; both name the destination C:\windows\system32.
src='L"\\\\\\\\?\\\\Z:\\\\rt\\\\lib\\\\wine'
mktrace() {  # mktrace FILE KIND64 KIND32 ; KIND = ro | rw | rw-stamped | silent
  local f="$1"; : > "$f"; local pid arch kind
  for pid in 0144:x86_64-windows:"$2" 0158:i386-windows:"$3"; do
    arch=${pid#*:}; kind=${arch#*:}; arch=${arch%%:*}; pid=${pid%%:*}
    case "$kind" in
      ro) printf '%s:err:setupapi:create_dest_file failed to create L"C:\\\\windows\\\\system32\\\\ddraw.dll" (error=80)\n' "$pid" >> "$f" ;;
      rw) printf '%s:trace:setupapi:create_dest_file L"C:\\\\windows\\\\system32\\\\ddraw.dll" is not a fake dll, not overwriting it\n' "$pid" >> "$f" ;;
      rw-stamped) printf '%s:trace:setupapi:install_fake_dll %s\\\\%s\\\\ddraw.dll" -> L"C:\\\\windows\\\\system32\\\\ddraw.dll"\n' "$pid" "$src" "$arch" >> "$f" ;;
    esac
    printf '%s:trace:setupapi:install_fake_dll %s\\\\%s\\\\ddrawex.dll" -> L"C:\\\\windows\\\\system32\\\\ddrawex.dll"\n' "$pid" "$src" "$arch" >> "$f"
  done
}
mktrace "$T/tr-ro" ro ro
check "setupapi_action: read-only target, x86_64 pass" eq "$(setupapi_action "$T/tr-ro" x86_64-windows)" "failed-to-create(80)"
check "setupapi_action: read-only target, WoW64 pass" eq "$(setupapi_action "$T/tr-ro" i386-windows)" "failed-to-create(80)"
mktrace "$T/tr-mix" rw rw-stamped
check "setupapi_action: passes are told apart by pid (x86_64)" eq "$(setupapi_action "$T/tr-mix" x86_64-windows)" not-a-fake-dll
check "setupapi_action: passes are told apart by pid (WoW64)" eq "$(setupapi_action "$T/tr-mix" i386-windows)" rewritten
mktrace "$T/tr-silent" silent silent
check "setupapi_action: no ddraw line gives none" eq "$(setupapi_action "$T/tr-silent" x86_64-windows)" none
: > "$T/tr-empty"
check "setupapi_action: no control line gives unknown-pass" eq "$(setupapi_action "$T/tr-empty" i386-windows)" unknown-pass
check "case_outcome of agreeing slots" eq "$(case_outcome kept kept)" kept
check "case_outcome of disagreeing slots" eq "$(case_outcome kept replaced)" "mixed(system32=kept,syswow64=replaced)"
hdr='run\tcase\tslot\toutcome\tcontrol_ddrawex\tfiles_rewritten\twineboot_s\twineboot_rc\tclone_s\tprobe_before\tprobe_after\treapply\tprobe_reapplied\trevert\tts_before\tts_after\tsetupapi\n'
mkrun() {  # mkrun DIR then rows "case slot outcome control rc probe_after" ...
  local d="$1"; shift; mkdir -p "$d"; printf "$hdr" > "$d/results.tsv"
  while [ $# -gt 0 ]; do
    set -- $1 "${@:2}"
    printf 'r1\t%s\t%s\t%s\t%s\t9\t12.0\t%s\t0.3\tcnc-ddraw\t%s\tn/a\tn/a\tbyte-identical\t1\t1\tfailed-to-create(80)\n' "$1" "$2" "$3" "$4" "$5" "$6" >> "$d/results.tsv"
    shift 6
  done
}
mkrun "$T/r-pass" "native-ro system32 kept restored 0 cnc-ddraw" "native-ro syswow64 kept restored 0 cnc-ddraw" \
                  "builtin-ro system32 replaced restored 0 wine-builtin" "builtin-ro syswow64 replaced restored 0 wine-builtin"
s=$("$HERE/summarize.sh" "$T/r-pass")
check "summary: verdict line matches the acceptance regex" eval 'echo "$s" | grep -Eq "^verdict: (kept|replaced|restored)"'
check "summary: verdict is native-ro's outcome" eval 'echo "$s" | grep -qx "verdict: kept"'
check "summary: verdict_builtin is builtin-ro's outcome" eval 'echo "$s" | grep -qx "verdict_builtin: replaced"'
check "summary: PASS when kept, control restored, probe cnc-ddraw" eval 'echo "$s" | grep -qx "result: PASS"'
mkrun "$T/r-fail" "native-ro system32 replaced restored 0 wine-builtin" "native-ro syswow64 replaced restored 0 wine-builtin"
s=$("$HERE/summarize.sh" "$T/r-fail")
check "summary: replaced gives FAIL" eval 'echo "$s" | grep -qx "result: FAIL" && echo "$s" | grep -qx "verdict: replaced"'
mkrun "$T/r-noctl" "native-ro system32 kept missing 0 cnc-ddraw" "native-ro syswow64 kept missing 0 cnc-ddraw"
s=$("$HERE/summarize.sh" "$T/r-noctl")
check "summary: kept without proof that the DLL pass ran is FAIL" eval 'echo "$s" | grep -qx "result: FAIL"'
mkrun "$T/r-mixed" "native-ro system32 kept restored 0 cnc-ddraw" "native-ro syswow64 restored restored 0 cnc-ddraw"
s=$("$HERE/summarize.sh" "$T/r-mixed")
check "summary: disagreeing slots give mixed(...)" eval 'echo "$s" | grep -qx "verdict: mixed(system32=kept,syswow64=restored)"'
mkrun "$T/r-none" "builtin-ro system32 kept restored 0 cnc-ddraw" "builtin-ro syswow64 kept restored 0 cnc-ddraw"
s=$("$HERE/summarize.sh" "$T/r-none")
check "summary: no native-ro case gives verdict n/a and FAIL" eval 'echo "$s" | grep -qx "verdict: n/a" && echo "$s" | grep -qx "result: FAIL"'

echo "# scripts and probe build"
for f in "$HERE"/*.sh; do check "bash -n $(basename "$f")" /bin/bash -n "$f"; done
for f in run.sh wrun.sh summarize.sh test.sh; do check "$f is executable" test -x "$HERE/$f"; done
if command -v i686-w64-mingw32-gcc >/dev/null; then
  check "ddprobe.c builds warning-free as PE32" eval 'deadline 120 i686-w64-mingw32-gcc -O2 -std=gnu11 -Wall -Wextra -Werror -static -static-libgcc -s -o "$T/ddprobe32.exe" "$HERE/ddprobe.c" && file "$T/ddprobe32.exe" | grep -q "PE32 executable.*Intel 80386"'
else
  echo "skip probe build (i686-w64-mingw32-gcc absent)"
fi
doc="$REPO/docs/design/m0r/wineboot-u.md"
if [ -f "$doc" ]; then
  check "the design note carries an accepted verdict line" grep -Eq '^verdict: (kept|replaced|restored)' "$doc"
fi

echo "# $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
