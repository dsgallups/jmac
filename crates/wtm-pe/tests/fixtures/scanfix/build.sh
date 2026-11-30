#!/bin/bash
# Rebuilds the wtm-pe scan fixtures (checked in, so the tests never need mingw):
#   scanfix.exe (x86_64) and scanfix32.exe (i686). The icons (app.ico, small.ico) are generated
#   into a temporary directory by make_ico.py, whose pixel formulas tests/icons.rs mirrors.
# Toolchain of the checked-in build: Homebrew mingw-w64 14.0.0 (GCC 16.2.0), python3 (stdlib).
# Usage: bash crates/wtm-pe/tests/fixtures/scanfix/build.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 -I "$here/make_ico.py" "$work"
cp "$here/scanfix.rc" "$work/"

printf 'LIBRARY d3d9.dll\nEXPORTS\nDirect3DCreate9@4\n' > "$work/d3d9-32.def"
printf 'LIBRARY d3d9.dll\nEXPORTS\nDirect3DCreate9\n' > "$work/d3d9-64.def"

build() { # <triplet> <def> <out>
  local t="$1" def="$2" out="$3"
  "$t-dlltool" --input-def "$def" --output-delaylib "$work/libd3d9_delay-$t.a" --dllname d3d9.dll \
    $([ "$t" = i686-w64-mingw32 ] && echo --kill-at)
  (cd "$work" && "$t-windres" scanfix.rc -O coff -o "$work/scanfix-$t.res")
  "$t-gcc" -Os -std=gnu11 -Wall -o "$here/$out" "$here/scanfix.c" "$work/scanfix-$t.res" \
    "$work/libd3d9_delay-$t.a" -lddraw -ldelayimp -static -static-libgcc -s \
    -Wl,--no-insert-timestamp
}
build x86_64-w64-mingw32 "$work/d3d9-64.def" scanfix.exe
build i686-w64-mingw32 "$work/d3d9-32.def" scanfix32.exe
ls -l "$here"/scanfix*.exe
