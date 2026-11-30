#!/bin/bash
# Offline tests for tools/m0r/steam-pin (no Wine, no network, ~15 s): bash tools/m0r/steam-pin/test.sh
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
rc=0
bash -n "$HERE/pin.sh" && bash -n "$HERE/lib.sh" || rc=1
/usr/bin/python3 -I -W error::ResourceWarning "$HERE/tests/test_pkgserver.py" || rc=1
/usr/bin/python3 -I "$HERE/tests/test_bootlog.py" || rc=1
bash "$HERE/tests/test_shell.sh" || rc=1
[ "$rc" -eq 0 ] && echo "steam-pin tests: PASS" || echo "steam-pin tests: FAIL"
exit "$rc"
