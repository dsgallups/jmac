#!/bin/bash
# tools/m0r/r1/check.sh: asserting tests for the WP-0R.1 tooling. No Wine run, no GUI.
#   1. r1 unit tests (cargo test) and clippy -D warnings
#   2. script syntax, and no quoted "~/" anywhere (CLAUDE.md hard rule 5)
#   3. the plan env carries every Sikarugir lane quirk (ARCHITECTURE §2, §11.3)
#   4. the M0-R lock functions: take/release, reclaim a dead owner, reclaim a lock from an earlier boot
#   5. if the shim exists: bundle shape, Info.plist keys, loader clone, ntdll.so link, signature
# Exit 0 only when every assertion holds.
. "$(dirname "$0")/env.sh"
fails=0
ok()   { echo "ok   $*"; }
bad()  { echo "FAIL $*"; fails=$((fails + 1)); }
check() { local name=$1; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }

# 1. Rust unit tests.
if (cd "$R1_TOOLS" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" cargo test --release --quiet > "$R1_TOOLS/target/check-test.log" 2>&1); then
  ok "cargo test ($(grep -Eo '[0-9]+ passed' "$R1_TOOLS/target/check-test.log" | head -1))"
else
  bad "cargo test (see $R1_TOOLS/target/check-test.log)"
fi
check "cargo clippy -D warnings" bash -c "cd '$R1_TOOLS' && cargo clippy --release --quiet --all-targets -- -D warnings >/dev/null 2>&1"
check "cargo fmt --check" bash -c "cd '$R1_TOOLS' && cargo fmt --check >/dev/null 2>&1"

# 2. Scripts.
for s in env.sh mkshim.sh run.sh check.sh; do check "bash -n $s" bash -n "$R1_TOOLS/$s"; done
tilde='"'$(printf '\176')/   # a double quote, a tilde and a slash, spelled so this line does not match itself
check 'no quoted tilde path in tools/m0r/r1 code' bash -c "! grep -rn --include='*.sh' -E '^[^#]*'\"\$1\" '$R1_TOOLS'" _ "$tilde"

# 3. Plan env.
tmpd=$(mktemp -d "${TMPDIR:-/tmp}/r1-check.XXXXXX")
r1_write_env "$tmpd/plan.env" EXTRA_KEY=1
envf="$tmpd/plan.env"
has() { grep -qxF "$1" "$envf"; }
check "env SikarugirAppWine11=1" has "SikarugirAppWine11=1"
check "env WINEMSYNC=1" has "WINEMSYNC=1"
check "env DYLD_FALLBACK_LIBRARY_PATH = Gcenx 11.21 lib:/usr/lib" has "DYLD_FALLBACK_LIBRARY_PATH=$GCENX_LIB:/usr/lib"
check "env VK_DRIVER_FILES = MoltenVK 1.4.2" has "VK_DRIVER_FILES=$MVK_ICD"
check "env WINEDLLPATH_DXMT = stock DXMT 0.80" has "WINEDLLPATH_DXMT=$DXMT"
check "env WINESERVER explicit" has "WINESERVER=$SIK/bin/wineserver"
check "env WINEPREFIX = R1 clone" has "WINEPREFIX=$R1_PFX"
check "env winedbg off, DXMT builtins" bash -c "grep -q '^WINEDLLOVERRIDES=.*winedbg.exe=d' '$envf' && grep -q '^WINEDLLOVERRIDES=.*d3d11,dxgi,d3d10core=b' '$envf'"
check "env extra keys appended" has "EXTRA_KEY=1"
check "env has no duplicate keys" bash -c "test \"\$(cut -d= -f1 '$envf' | sort | uniq -d | wc -l)\" -eq 0"
check "env PATH starts with the runtime bin" bash -c "grep -q '^PATH=$SIK/bin:/usr/bin:/bin:/usr/sbin:/sbin\$' '$envf'"

# 4. Locks, in a scratch DEV so the real $DEV locks are never touched. Each wtm_lock is bounded:
# a reclaim that does not happen would otherwise wait 30 min.
lock_test() {
  DEV="$tmpd/dev"; mkdir -p "$DEV"
  local boot usec p b
  boot=$(r1_boot_sec); usec=$(r1_boot_usec)
  [ "$boot" = "$(sysctl -n kern.boottime | awk -F'[ ,]+' '{print $4}')" ] || return 10
  wtm_lock wine || return 1
  [ -d "$DEV/wine.lock" ] && read -r p b _ < "$DEV/wine.lock.owner" && [ "$p" = "$$" ] && [ "$b" = "$boot" ] || return 2
  wtm_unlock wine
  [ ! -e "$DEV/wine.lock" ] && [ ! -e "$DEV/wine.lock.owner" ] || return 3
  # dead owner from this boot (either boot form) -> reclaimed at once
  for b in "$boot" "$usec"; do
    mkdir "$DEV/wine.lock"; echo "999999 $b /nowhere" > "$DEV/wine.lock.owner"
    wtm_lock wine || return 4
    read -r p _ < "$DEV/wine.lock.owner"; [ "$p" = "$$" ] || return 5
    wtm_unlock wine
  done
  # lock directory older than this boot -> reclaimed at once
  mkdir "$DEV/gui.lock"; touch -t 200001010000 "$DEV/gui.lock"; echo "4242 1 /old" > "$DEV/gui.lock.owner"
  wtm_lock gui || return 6
  wtm_unlock gui
  # a live owner is respected: the lock stays held (bounded probe, not a 30-min wait)
  mkdir "$DEV/wine.lock"; echo "$PPID $boot /live" > "$DEV/wine.lock.owner"
  ( wtm_lock wine ) & local w=$!
  sleep 2; kill -0 "$w" 2>/dev/null || return 7
  kill "$w" 2>/dev/null; wait "$w" 2>/dev/null
  rm -f "$DEV/wine.lock.owner"; rmdir "$DEV/wine.lock"
  return 0
}
( lock_test ) &
lt=$!
( sleep 60; kill "$lt" 2>/dev/null ) & guard=$!
wait "$lt"; rc=$?
kill "$guard" 2>/dev/null; wait "$guard" 2>/dev/null
if [ "$rc" = 0 ]; then ok "wtm_lock/wtm_unlock (take, release, dead owner, earlier boot, live owner)"; else bad "wtm_lock/wtm_unlock (step $rc)"; fi
check "MILESTONES boot expression yields the usec field (documented bug)" test "$(r1_boot_usec)" != "$(r1_boot_sec)"
rm -rf "$tmpd"

# 5. The shim, when built (mkshim.sh).
if [ -d "$R1_APP" ]; then
  pb() { /usr/libexec/PlistBuddy -c "Print :$1" "$R1_APP/Contents/Info.plist" 2>/dev/null; }
  check "plist CFBundleExecutable = $R1_SLUG" test "$(pb CFBundleExecutable)" = "$R1_SLUG"
  check "plist CFBundleIdentifier" test "$(pb CFBundleIdentifier)" = "$R1_BID"
  check "plist CFBundleName" test "$(pb CFBundleName)" = "$R1_NAME"
  check "plist games category" test "$(pb LSApplicationCategoryType)" = "public.app-category.games"
  check "plist LSSupportsGameMode" test "$(pb LSSupportsGameMode)" = "true"
  check "plist GCSupportsGameMode" test "$(pb GCSupportsGameMode)" = "true"
  check "plist NSHighResolutionCapable" test "$(pb NSHighResolutionCapable)" = "true"
  check "plist LSMinimumSystemVersion 15.0" test "$(pb LSMinimumSystemVersion)" = "15.0"
  check "executable is a regular x86_64 Mach-O (not a symlink)" bash -c "[ -f '$R1_EXE' ] && [ ! -L '$R1_EXE' ] && file '$R1_EXE' | grep -q 'Mach-O 64-bit executable x86_64'"
  check "ntdll.so links to the Sikarugir runtime" test "$(readlink "$R1_APP/Contents/MacOS/ntdll.so")" = "$SIK/lib/wine/x86_64-unix/ntdll.so"
  check "ntdll.so link resolves" test -f "$R1_APP/Contents/MacOS/ntdll.so"
  check "codesign -v (ad hoc)" bash -c "codesign -v '$R1_APP' 2>/dev/null && codesign -dv '$R1_APP' 2>&1 | grep -q 'Signature=adhoc'"
  check "signed identifier = bundle ID" bash -c "codesign -dv '$R1_APP' 2>&1 | grep -qx 'Identifier=$R1_BID'"
  check "same loader code as the runtime (only the signature differs)" bash -c "test \"\$(otool -tv '$R1_EXE' | tail -n +2 | shasum | cut -d' ' -f1)\" = \"\$(otool -tv '$SIK/lib/wine/x86_64-unix/wine' | tail -n +2 | shasum | cut -d' ' -f1)\""
else
  echo "skip shim checks: $R1_APP not built (bash tools/m0r/r1/run.sh shim)"
fi

echo "check.sh: $fails failure(s)"
[ "$fails" = 0 ]
