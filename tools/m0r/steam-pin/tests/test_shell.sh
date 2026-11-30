#!/bin/bash
# Tests for lib.sh: the wine.lock protocol, the hard-deadline wrapper and the cleared Wine env.
# Run: bash tests/test_shell.sh. Uses a throwaway DEV, never the real $DEV locks; runs no Wine.
set -u
HERE="$(cd "$(dirname "$0")/.." && pwd)"
T=$(mktemp -d "${TMPDIR:-/tmp}/steampin-test.XXXXXX")
trap 'rm -rf "$T"' EXIT
export DEV="$T/dev with space"
mkdir -p "$DEV"
# shellcheck source=../lib.sh
source "$HERE/lib.sh"

fails=0; n=0
ok() { n=$((n + 1)); if eval "$2"; then echo "ok $n - $1"; else echo "not ok $n - $1"; fails=$((fails + 1)); fi; }

# --- paths: everything resolves under the throwaway DEV, no literal tilde anywhere
ok "OUT under DEV" '[ "$OUT" = "$DEV/m0r/steam-pin" ]'
ok "PFX matches the acceptance path" '[ "$STEAM_LOGS" = "$DEV/m0r/steam-pin/pfx/drive_c/Program Files (x86)/Steam/logs" ]'
ok "no quoted tilde in code lines" '[ "$(cat "$HERE/pin.sh" "$HERE/lib.sh" | grep -v "^[[:space:]]*#" | grep -c "\"~/")" -eq 0 ]'
ok "no code line passes -cef-enable-debugging" '[ "$(cat "$HERE/pin.sh" "$HERE/lib.sh" | grep -v "^[[:space:]]*#" | grep -c -e "-cef-enable-debugging")" -eq 0 ]'

# --- boot time: the real `sec` field (the MILESTONES regex captures `usec`)
truth=$(sysctl -n kern.boottime | awk -F'[=,]' '{gsub(/ /, "", $2); print $2}')
ok "wtm_boot is kern.boottime's sec field" '[ "$(wtm_boot)" = "$truth" ] && [ "$truth" -gt 1000000000 ]'
ok "wtm_boot is in the past and after 2020" '[ "$(wtm_boot)" -lt "$(date +%s)" ] && [ "$(wtm_boot)" -gt 1577836800 ]'

# --- lock: take, owner file, release
wtm_lock wine
ok "lock dir created" '[ -d "$DEV/wine.lock" ]'
ok "owner file has our pid and boot time" 'read -r p b _ < "$DEV/wine.lock.owner" && [ "$p" = "$$" ] && [ "$b" = "$truth" ]'
wtm_unlock wine
ok "unlock removes dir and owner" '[ ! -e "$DEV/wine.lock" ] && [ ! -e "$DEV/wine.lock.owner" ]'

# --- lock: reclaim a lock whose owner pid is dead (same boot)
boot=$(wtm_boot)
/usr/bin/true & dead=$!; wait "$dead"
mkdir "$DEV/wine.lock"; echo "$dead $boot /elsewhere" > "$DEV/wine.lock.owner"
s=$(date +%s); wtm_lock wine; e=$(date +%s)
ok "dead-owner lock reclaimed without waiting" '[ $((e - s)) -le 2 ] && read -r p _ < "$DEV/wine.lock.owner" && [ "$p" = "$$" ]'
wtm_unlock wine

# --- lock: interop with holders still running the verbatim MILESTONES function (legacy boot value)
/usr/bin/true & dead=$!; wait "$dead"
mkdir "$DEV/wine.lock"; echo "$dead $(wtm_boot_legacy) /legacy" > "$DEV/wine.lock.owner"
s=$(date +%s); wtm_lock wine; e=$(date +%s)
ok "dead legacy-format owner reclaimed without waiting" '[ $((e - s)) -le 2 ]'
wtm_unlock wine

# --- lock: reclaim a lock left over from an earlier boot (mtime before kern.boottime)
mkdir "$DEV/wine.lock"; echo "1 1 /old" > "$DEV/wine.lock.owner"; touch -t 200001010000 "$DEV/wine.lock"
s=$(date +%s); wtm_lock wine; e=$(date +%s)
ok "pre-boot lock reclaimed without waiting" '[ $((e - s)) -le 2 ]'
wtm_unlock wine

# --- lock: a live owner is respected (we wait; checked with a short outer deadline)
mkdir "$DEV/wine.lock"; echo "$$ $boot /live" > "$DEV/wine.lock.owner"
( to 7 /bin/bash -c 'source "$1/lib.sh"; wtm_lock wine; echo TOOK' _ "$HERE" > "$T/live.out" 2>&1 )
ok "live lock is not stolen" '[ "$(grep -c TOOK "$T/live.out")" -eq 0 ] && read -r p _ < "$DEV/wine.lock.owner" && [ "$p" = "$$" ]'
rm -f "$DEV/wine.lock.owner"; rmdir "$DEV/wine.lock"

# --- re-entrancy with `cargo xtask with-lock`: a live parent named in the owner file holds it for us
mkdir "$DEV/wine.lock"; printf '%s %s /parent\ncmd=cargo xtask with-lock wine\nstarted=%s\n' "$$" "$boot" "$(date +%s)" > "$DEV/wine.lock.owner"
ok "with-lock parent: recognised via WINTOMAC_DEV_WINE_LOCK_HELD" 'WINTOMAC_DEV_WINE_LOCK_HELD=$$ wine_lock_held_by_parent'
ok "with-lock parent: not recognised without the variable" '! WINTOMAC_DEV_WINE_LOCK_HELD= wine_lock_held_by_parent'
ok "with-lock parent: not recognised for another pid" '! WINTOMAC_DEV_WINE_LOCK_HELD=1 wine_lock_held_by_parent'
ok "xtask owner layout: line 1 is read like ours (pid boot worktree)" 'read -r p b _ < "$DEV/wine.lock.owner" && [ "$p" = "$$" ] && [ "$b" = "$boot" ]'
rm -f "$DEV/wine.lock.owner"; rmdir "$DEV/wine.lock"

# --- to: deadline kills, single argument with spaces still execs (spike 03 pitfall a)
s=$(date +%s); to 1 /bin/sleep 5; rc=$?; e=$(date +%s)
ok "to: deadline fires (non-zero, ~1 s)" '[ "$rc" -ne 0 ] && [ $((e - s)) -le 3 ]'
mkdir -p "$T/dir with space"; printf '#!/bin/sh\necho ran > "$(dirname "$0")/marker"\n' > "$T/dir with space/prog"
chmod +x "$T/dir with space/prog"
to 5 "$T/dir with space/prog"
ok "to: single spaced argument really runs" '[ -f "$T/dir with space/marker" ]'
to 5 "$T/does not exist" 2>/dev/null; rc=$?
ok "to: exec failure is an error, not a silent 0" '[ "$rc" -ne 0 ]'

# --- w: cleared env, DYLD_* survives to a non-SIP binary, winedbg disabled, no host leakage
PYX=""
for c in /opt/homebrew/bin/python3 /usr/local/bin/python3; do [ -x "$c" ] && PYX="$c" && break; done
if [ -n "$PYX" ]; then
  export STEAMPIN_LEAK_CANARY=should-not-pass
  w 20 -- "$PYX" -I -c 'import os, json; print(json.dumps(dict(os.environ)))' > "$T/env.json" 2>/dev/null
  get() { /usr/bin/python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get(sys.argv[2], "<unset>"))' "$T/env.json" "$1"; }
  ok "w: WINEPREFIX is our prefix" '[ "$(get WINEPREFIX)" = "$PFX" ]'
  ok "w: DYLD_FALLBACK_LIBRARY_PATH reaches the child" '[ "$(get DYLD_FALLBACK_LIBRARY_PATH)" = "$LIBS:/usr/lib" ]'
  ok "w: winedbg.exe=d and winemenubuilder disabled" '[ "$(get WINEDLLOVERRIDES)" = "winemenubuilder.exe=d;winedbg.exe=d" ]'
  ok "w: SikarugirAppWine11=1" '[ "$(get SikarugirAppWine11)" = 1 ]'
  ok "w: host env does not leak" '[ "$(get STEAMPIN_LEAK_CANARY)" = "<unset>" ]'
  ok "w: extra VAR=VAL is passed" '[ "$(w 20 FOO=bar -- "$PYX" -I -c "import os; print(os.environ[\"FOO\"])" 2>/dev/null)" = bar ]'
  ok "w: runs from the empty cwd" '[ "$(w 20 -- "$PYX" -I -c "import os; print(os.getcwd())" 2>/dev/null)" = "$(cd "$CWD0" && pwd -P)" ]'
else
  echo "skip - w env checks (no non-SIP python3 to print the env)"
fi

# --- logcap: caps the file, drains the writer (no SIGPIPE), notes what it dropped
( for i in $(seq 1 2000); do printf '%099d\n' "$i"; done; echo WRITER_DONE >&2 ) 2>"$T/writer.err" | logcap "$T/cap.log" 10000
ok "logcap: file capped near the limit" '[ "$(/usr/bin/stat -f %z "$T/cap.log")" -le 10200 ]'
ok "logcap: drop count recorded" '[ "$(tail -1 "$T/cap.log")" = "[logcap] dropped 1900 lines after 10000 bytes" ]'
ok "logcap: writer ran to completion" '[ "$(grep -c WRITER_DONE "$T/writer.err")" -eq 1 ]'

# --- wine_procs / ours / wine_stop with fake Wine clients (argv[0] rewritten like Wine does)
mkdir -p "$CWD0" "$T/elsewhere"
( cd "$CWD0" && exec /usr/bin/perl -e 'exec { "/bin/sleep" } "C:\\Program Files (x86)\\Steam\\steam.exe", "60"' ) &
fake_ours=$!
( cd "$T/elsewhere" && exec /usr/bin/perl -e 'exec { "/bin/sleep" } "D:\\other\\game.exe", "60"' ) &
fake_foreign=$!
/bin/bash -c 'sleep 60 # mentions wineserver and wine-preloader in its arguments only' &
decoy=$!
sleep 0.5
ok "wine_procs lists a drive-letter argv0" '[ "$(wine_procs | awk -v p=$fake_ours "\$1 == p" | wc -l)" -eq 1 ]'
ok "wine_procs ignores a shell that only mentions wine in its arguments" '[ "$(wine_procs | awk -v p=$decoy "\$1 == p" | wc -l)" -eq 0 ]'
ok "ours attributes the client started from our cwd" '[ "$(ours | grep -cx "$fake_ours")" -eq 1 ]'
ok "ours leaves a foreign Wine client alone" '[ "$(ours | grep -cx "$fake_foreign")" -eq 0 ]'
wine_stop 2>/dev/null
ok "wine_stop SIGKILLs our orphaned client" '! kill -0 "$fake_ours" 2>/dev/null'
ok "wine_stop never kills a foreign client" 'kill -0 "$fake_foreign" 2>/dev/null'
ok "leak_check reports no leak of ours" '[ "$(leak_check 2>/dev/null | grep -cx "leaks_ours=0")" -eq 1 ]'
kill "$fake_foreign" "$decoy" 2>/dev/null; wait "$fake_ours" "$fake_foreign" "$decoy" 2>/dev/null

# --- ours by environment: WINEPREFIX=<our prefix>, cwd elsewhere. `ps -E` shows the env only for
# non-platform binaries, like Wine's; a freshly compiled one stands in (Homebrew's python re-execs
# its framework binary and loses the rewritten argv[0]).
if printf '#include <unistd.h>\nint main(void){sleep(60);return 0;}\n' | cc -x c -o "$T/fakewine" - 2>/dev/null; then
  ( cd "$T/elsewhere" && exec /usr/bin/env -i WINEPREFIX="$PFX" /usr/bin/perl -e 'exec { $ARGV[0] } "C:\\fake\\env.exe"' "$T/fakewine" ) &
  env_ours=$!
  ( cd "$T/elsewhere" && exec /usr/bin/env -i WINEPREFIX="$PFX-other" /usr/bin/perl -e 'exec { $ARGV[0] } "C:\\fake\\other.exe"' "$T/fakewine" ) &
  env_foreign=$!
  sleep 1
  ok "ours attributes a client by WINEPREFIX alone" '[ "$(ours | grep -cx "$env_ours")" -eq 1 ]'
  ok "ours ignores WINEPREFIX=<our prefix>-other" '[ "$(ours | grep -cx "$env_foreign")" -eq 0 ]'
  kill "$env_ours" "$env_foreign" 2>/dev/null; wait "$env_ours" "$env_foreign" 2>/dev/null
else
  echo "skip - env attribution (no C compiler for a non-platform stand-in)"
fi

# --- ours by lock time: started after we took wine.lock (and not there before) = ours
( cd "$T/elsewhere" && exec /usr/bin/perl -e 'exec { "/bin/sleep" } "E:\\before\\lock.exe", "60"' ) &
before_lock=$!
sleep 1.2
note_lock_taken 2>/dev/null
( cd "$T/elsewhere" && exec /usr/bin/perl -e 'exec { "/bin/sleep" } "E:\\after\\lock.exe", "60"' ) &
after_lock=$!
sleep 0.5
ok "ours attributes a client started under our lock" '[ "$(ours | grep -cx "$after_lock")" -eq 1 ]'
ok "ours never takes a client that predates our lock" '[ "$(ours | grep -cx "$before_lock")" -eq 0 ]'
ok "why_attributed explains the rule without printing env" '[ "$(why_attributed | grep -c "pid=$after_lock env=n files=n lock=y")" -eq 1 ] && [ "$(why_attributed | grep -c "HOME=")" -eq 0 ]'
kill "$before_lock" "$after_lock" 2>/dev/null; wait "$before_lock" "$after_lock" 2>/dev/null
unset LOCK_T0

# --- package server lifecycle: $! is the server itself, SIGTERM stops it, the preflight passes
mkdir -p "$T/pkgs"
printf 'xxxxxxxxxx' > "$T/pkgs/a.zip"
printf '"win64"\n{\n "version" "42"\n "a"\n {\n  "file" "a.zip"\n  "sha2" "%s"\n }\n}\n' \
  "$(shasum -a 256 "$T/pkgs/a.zip" | cut -d' ' -f1)" > "$T/pkgs/steam_client_win64"
PKGDIR="$T/pkgs"; PIN_BUILD=42; PIN_MANIFEST_SHA256=$(shasum -a 256 "$T/pkgs/steam_client_win64" | cut -d' ' -f1)
mkdir -p "$OUT"
start_server 30 2>/dev/null
spid=$SERVER_PID
ok "start_server: SERVER_PID is the Python server, not a subshell" '[ "$(ps -o comm= -p "$spid" | grep -c Python)" -eq 1 ]'
ok "start_server: package served over HTTP/1.1" '[ "$(curl -s --http1.1 -o /dev/null -w "%{http_code} %{http_version}" "http://127.0.0.1:$PORT/a.zip")" = "200 1.1" ]'
ok "start_server: unlisted path is 404" '[ "$(curl -s -o /dev/null -w "%{http_code}" "http://127.0.0.1:$PORT/steam_client_win32")" = 404 ]'
stop_server 2>/dev/null
ok "stop_server: the server is gone" '! kill -0 "$spid" 2>/dev/null'
ok "stop_server: it stopped on SIGTERM (not deadline, not SIGKILL)" '[ "$(tail -1 "$OUT/server.log" | grep -c "\"reason\": \"sigterm\"")" -eq 1 ]'

# --- syntax of the driver
ok "pin.sh parses" 'bash -n "$HERE/pin.sh"'
ok "pin.sh without args prints usage and exits 2" '( bash "$HERE/pin.sh" >/dev/null 2>&1; [ $? -eq 2 ] )'

echo "1..$n"
[ "$fails" -eq 0 ]
