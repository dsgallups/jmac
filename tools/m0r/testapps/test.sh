#!/bin/bash
# Offline self-test for tools/m0r/testapps (no Wine, no GPU, no lock needed).
#   bash tools/m0r/testapps/test.sh
# Asserts: the exes build and import only system DLLs; the CC0 clips decode (with
# ffmpeg) to the stream layout and colour/tone contract mfplay checks; the runner
# parses, lists the gated cases, its own-process matcher never matches a
# neighbouring prefix or itself, and its lock snippet reclaims only dead or
# pre-boot locks (in a throwaway $DEV).
set -u
T=$(cd "$(dirname "$0")" && pwd)
fails=0
ok() { printf 'ok   %s\n' "$1"; }
no() { printf 'FAIL %s\n' "$1"; fails=$((fails + 1)); }
check() { local name=$1; shift; if "$@"; then ok "$name"; else no "$name"; fi; }
bounded() { perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' "$@"; }

# 1. build + imports
check "make builds every exe" bounded 300 make -s -C "$T"
for e in mfplay d3d8tri d3d8tri32 d3d9rb d3d9rb32; do check "bin/$e.exe exists" test -s "$T/bin/$e.exe"; done
imports=$(make -s -C "$T" imports | awk '{ n = $1; $1 = ""; print n ":" $0 }')   # name: DLLs
check "no mingw runtime DLL imported" test "$(printf '%s\n' "$imports" | grep -c -i -E 'libgcc|libwinpthread|libstdc')" -eq 0
check "d3d8tri loads d3d8.dll at run time (not imported)" test "$(printf '%s\n' "$imports" | cut -d: -f2- | grep -c -i 'd3d8')" -eq 0
check "mfplay imports MF, MFPlat and MFReadWrite" test "$(printf '%s\n' "$imports" | grep '^mfplay' | grep -i ' mf\.dll' | grep -i ' mfplat\.dll' | grep -c -i ' mfreadwrite\.dll')" -eq 1

# 2. clip contract (what mfplay asserts: 320x240@30, 2 s, R/G/B/W 0.5 s each, mono 48 kHz 440 Hz)
if command -v ffprobe >/dev/null && command -v ffmpeg >/dev/null; then
  for c in clip.mp4 clip.wmv; do
    f="$T/media/$c"
    v=$(bounded 30 ffprobe -v error -select_streams v:0 -show_entries stream=width,height,r_frame_rate -of csv=p=0 "$f")
    a=$(bounded 30 ffprobe -v error -select_streams a:0 -show_entries stream=sample_rate,channels -of csv=p=0 "$f")
    check "$c video 320x240 30/1" test "$v" = "320,240,30/1"
    check "$c audio 48000 Hz mono" test "$a" = "48000,1"
    px=$(bounded 30 ffmpeg -nostdin -v error -i "$f" -vf "select='eq(n\,7)+eq(n\,22)+eq(n\,37)+eq(n\,52)',format=rgb24,crop=1:1:160:120" \
         -fps_mode passthrough -f rawvideo -pix_fmt rgb24 - | xxd -p -c 3 | tr '\n' ' ')
    check "$c colours R,G,B,W at frames 7/22/37/52 ($px)" perl -e '
      my @want = ([200,40,40],[40,200,40],[40,40,200],[220,220,220]); my @got = split " ", $ARGV[0];
      exit 1 unless @got == 4;
      for my $i (0..3) { my @c = map { hex } unpack("(A2)3", $got[$i]);
        for my $k (0..2) { exit 1 if abs($c[$k] - $want[$i][$k]) > 12 } } exit 0' "$px"
    hz=$(bounded 30 ffmpeg -nostdin -v error -i "$f" -map a:0 -ac 1 -f s16le -acodec pcm_s16le - | perl -e '
      local $/; my @s = unpack("s<*", <STDIN>); my ($x, $st, $n) = (0, 0, scalar @s);
      for (@s) { if ($_ > 327) { $x++ if $st < 0; $st = 1 } elsif ($_ < -327) { $st = -1 } }
      printf "%.0f", $n ? $x / ($n / 48000) : 0')
    check "$c tone 440 Hz +-10% (got $hz)" test "$hz" -ge 396 -a "$hz" -le 484
  done
else
  no "ffmpeg/ffprobe missing: clip contract not checked (brew install ffmpeg)"
fi
check "media/COPYING states CC0" grep -q 'CC0 1.0' "$T/media/COPYING"

# 3. runner
check "run.sh parses" bash -n "$T/run.sh"
cases=$(bash "$T/run.sh" --list)
for c in mfplay d3d8tri d3d8tri32; do
  check "run.sh lists gated case $c" test "$(printf '%s\n' "$cases" | grep -c -x "$c")" -eq 1
done
eval "$(sed -n '/^server_dir()/,/^}/p;/^opens_any()/,/^}/p;/^wine_candidates()/,/^}/p;/^own_pids()/,/^}/p;/^wine_pids()/,/^}/p' "$T/run.sh")"
check "runner helpers load" test "$(type -t own_pids)$(type -t wine_pids)$(type -t opens_any)" = functionfunctionfunction
PY=/opt/homebrew/bin/python3; [ -x "$PY" ] || PY=$(command -v python3)
# A non-platform binary is needed: ps -E shows no environment for SIP platform binaries.
case $PY in /usr/bin/*) no "own_pids test needs a non-system python3"; PY="" ;; esac
if [ -n "$PY" ]; then
  env WINEPREFIX="/tmp/wtm test/pfx-x" "$PY" -I -c 'import time; time.sleep(2)' & p1=$!
  env WINEPREFIX="/tmp/wtm test/pfx-x32" "$PY" -I -c 'import time; time.sleep(2)' & p2=$!
  i=0; while [ $i -lt 30 ] && [ -z "$(own_pids "/tmp/wtm test/pfx-x")" ]; do sleep 0.1; i=$((i + 1)); done
  check "own_pids finds its prefix's process only" test "$(own_pids "/tmp/wtm test/pfx-x" | tr '\n' ' ')" = "$p1 "
  check "own_pids keeps pfx-x32 apart" test "$(own_pids "/tmp/wtm test/pfx-x32" | tr '\n' ' ')" = "$p2 "
  check "own_pids ignores a prefix of the path" test -z "$(own_pids "/tmp/wtm test/pfx")"
  wait "$p1" "$p2"
fi
# A process that only fakes a Windows argv[0] (another team's fixture) is neither Wine nor ours.
( exec -a 'C:\fake\game.exe' sleep 3 ) & fake=$!
i=0; while [ $i -lt 30 ] && ! ps -o command= -p "$fake" | grep -q '^C:'; do sleep 0.1; i=$((i + 1)); done
check "a faked Windows argv[0] is not a Wine process" test "$(wine_pids | grep -c -x "$fake")" -eq 0
check "a faked Windows argv[0] is not ours" test "$(own_pids "/tmp/wtm test/pfx-x" | grep -c -x "$fake")" -eq 0
wait "$fake"

# 4. the lock snippet (run against a throwaway $DEV, never the real one)
eval "$(sed -n '/^wtm_lock()/,/^}/p;/^wtm_unlock()/p' "$T/run.sh")"
REAL_DEV="$HOME/Library/Application Support/wintomac-dev"
DEV=$(mktemp -d "${TMPDIR:-/tmp}/wtm-locktest.XXXXXX")
case $DEV in "$REAL_DEV"*) no "lock test refuses the real DEV"; DEV="" ;; esac
if [ -n "$DEV" ]; then
  boot=$(sysctl -n kern.boottime | sed -E 's/^[{] sec = ([0-9]+),.*/\1/')
  legacy=$(sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/')
  check "boot token is tv_sec (not usec)" test "$boot" -gt 1000000000
  ( wtm_lock wine && test "$(cut -d' ' -f2 "$DEV/wine.lock.owner")" = "$boot" && wtm_unlock wine ); check "free lock is taken, owner records tv_sec" test $? -eq 0
  ( exit 0 ) & dead=$!; wait $dead
  mkdir "$DEV/wine.lock"; echo "$dead $boot /x" > "$DEV/wine.lock.owner"
  ( bounded 10 bash -c "$(declare -f wtm_lock); DEV='$DEV'; wtm_lock wine" ); check "dead owner (tv_sec token) is reclaimed" test $? -eq 0; wtm_unlock wine
  mkdir "$DEV/wine.lock"; echo "$dead $legacy /x" > "$DEV/wine.lock.owner"
  ( bounded 10 bash -c "$(declare -f wtm_lock); DEV='$DEV'; wtm_lock wine" ); check "dead owner (legacy usec token) is reclaimed" test $? -eq 0; wtm_unlock wine
  mkdir "$DEV/wine.lock"; echo "$$ 1 /x" > "$DEV/wine.lock.owner"; touch -t 200001010000 "$DEV/wine.lock"
  ( bounded 10 bash -c "$(declare -f wtm_lock); DEV='$DEV'; wtm_lock wine" ); check "lock older than this boot is reclaimed" test $? -eq 0; wtm_unlock wine
  mkdir "$DEV/wine.lock"; echo "$$ $boot /x" > "$DEV/wine.lock.owner"
  ( bounded 7 bash -c "$(declare -f wtm_lock); DEV='$DEV'; wtm_lock wine" ) 2>/dev/null; rc=$?
  check "live owner keeps the lock (waiter still waiting at 7 s, rc=$rc)" test $rc -ge 128
  rm -f "$DEV/wine.lock.owner"; rmdir "$DEV/wine.lock" "$DEV" 2>/dev/null
fi

echo "failures=$fails"
[ "$fails" -eq 0 ]
