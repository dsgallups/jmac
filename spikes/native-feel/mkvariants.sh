#!/bin/bash
# mkvariants.sh: builds the test bundles for question (1) into $APPS.
#   NF-Exec        nf-stub exec()s <runtime>/bin/wine                       (variant a)
#   NF-Spawn       nf-stub posix_spawns <runtime>/bin/wine and waits         (variant b)
#   NF-EmbedCopy   nf-stub exec()s Contents/MacOS/wine (a copy of the loader; ntdll.so symlinked
#                  next to it so the loader finds the runtime)              (variant c)
#   NF-EmbedLink   as EmbedCopy but Contents/MacOS/wine is a symlink to the runtime loader
#   NF-EmbedSpawn  nf-stub posix_spawns Contents/MacOS/wine (copy) and waits
#   NF-SpawnPatched nf-stub posix_spawns the plist-patched runtime loader (doc 06 option A)
#   NF-Standalone  export layout: runtime APFS-cloned into Contents/Resources/wine, loader copy in MacOS, exec after wait
#   NF-LoaderMain  no stub: CFBundleExecutable is the loader copy itself (launcher spawns it directly)
#   NF-ExecWait / NF-EmbedWait  as NF-Exec / NF-EmbedCopy, but the stub first waits (max 1.5 s) until
#                  gamepolicyd has identified it as a game, then exec()s (avoids the exec race)
# Game program and flags come from $GAME_ARGS (default: d3d11tri.exe --frames 300, windowed; attempt 1 used --fullscreen --frames 1200).
set -euo pipefail
. "$(dirname "$0")/env.sh"
STUB="$NF/stub/target/release/nf-stub"
GAME_ARGS=${GAME_ARGS:-"d3d11tri.exe --frames 300"}
LOADER="$WINE_ROOT/lib/wine/x86_64-unix/wine"
PATCHED_ROOT="$SPK/cx-gptk-patched"
mkdir -p "$SPK/logs"

if [ ! -d "$PATCHED_ROOT" ]; then
  cp -c -R "$WINE_ROOT" "$PATCHED_ROOT"
  python3 -I "$NF/tools/patch_loader_plist.py" "$LOADER" "$PATCHED_ROOT/lib/wine/x86_64-unix/wine.new" \
    io.github.dsgallups.wintomac.spike.patched "NF Patched Loader"
  mv "$PATCHED_ROOT/lib/wine/x86_64-unix/wine.new" "$PATCHED_ROOT/lib/wine/x86_64-unix/wine"
  chmod +x "$PATCHED_ROOT/lib/wine/x86_64-unix/wine"
fi

conf() { # conf <app> <mode> <program> [extra launch.conf lines...]
  local app=$1 mode=$2 prog=$3; shift 3
  {
    for l in "$@"; do echo "$l"; done
    echo "mode=$mode"
    echo "program=$prog"
    for a in $GAME_ARGS; do echo "arg=$a"; done
    echo "env=WINEPREFIX=$WINEPREFIX"
    echo "env=WINEDEBUG=-all"
    echo "env=WINEDLLOVERRIDES=$WINEDLLOVERRIDES"
    echo "env=WINEMSYNC=1"
    [ -n "${EXTRA_ENV:-}" ] && for e in $EXTRA_ENV; do echo "env=$e"; done
    echo "cwd=$TESTAPPS"
    echo "log=$SPK/logs/$(basename "$app" .app).log"
  } > "$app/Contents/Resources/launch.conf"
}

a=$(bash "$NF/mkapp.sh" NF-Exec exec A 0.85 0.25 0.2 "$STUB");        conf "$a" exec  "$WINE"
a=$(bash "$NF/mkapp.sh" NF-Spawn spawn B 0.2 0.45 0.85 "$STUB");      conf "$a" spawn "$WINE"
a=$(bash "$NF/mkapp.sh" NF-EmbedCopy embedcopy C 0.55 0.2 0.75 "$STUB")
cp "$LOADER" "$a/Contents/MacOS/wine"; ln -s "$WINE_ROOT/lib/wine/x86_64-unix/ntdll.so" "$a/Contents/MacOS/ntdll.so"
conf "$a" exec "@bundle/Contents/MacOS/wine"
a=$(bash "$NF/mkapp.sh" NF-EmbedLink embedlink L 0.9 0.6 0.1 "$STUB")
ln -s "$LOADER" "$a/Contents/MacOS/wine"
conf "$a" exec "@bundle/Contents/MacOS/wine"
a=$(bash "$NF/mkapp.sh" NF-EmbedSpawn embedspawn S 0.1 0.6 0.5 "$STUB")
cp "$LOADER" "$a/Contents/MacOS/wine"; ln -s "$WINE_ROOT/lib/wine/x86_64-unix/ntdll.so" "$a/Contents/MacOS/ntdll.so"
conf "$a" spawn "@bundle/Contents/MacOS/wine"
a=$(bash "$NF/mkapp.sh" NF-SpawnPatched spawnpatched P 0.4 0.4 0.4 "$STUB")
conf "$a" spawn "$PATCHED_ROOT/bin/wine"
a=$(bash "$NF/mkapp.sh" NF-ExecWait execwait W 0.85 0.45 0.1 "$STUB")
conf "$a" exec "$WINE" wait_game_ms=1500 pre_exec_delay_ms=50
a=$(bash "$NF/mkapp.sh" NF-EmbedWait embedwait E 0.6 0.1 0.4 "$STUB")
cp "$LOADER" "$a/Contents/MacOS/wine"; ln -s "$WINE_ROOT/lib/wine/x86_64-unix/ntdll.so" "$a/Contents/MacOS/ntdll.so"
conf "$a" exec "@bundle/Contents/MacOS/wine" wait_game_ms=1500 pre_exec_delay_ms=50
# NF-Standalone: the export layout from doc 06 (standalone = runtime APFS-cloned into the bundle).
#   Contents/Resources/wine = clonefile copy of the runtime; Contents/MacOS/wine = copy of the loader;
#   Contents/MacOS/ntdll.so -> ../Resources/wine/lib/wine/x86_64-unix/ntdll.so (relative, inside the bundle)
a=$(bash "$NF/mkapp.sh" NF-Standalone standalone X 0.15 0.55 0.25 "$STUB")
cp -c -R "$WINE_ROOT" "$a/Contents/Resources/wine"
cp "$LOADER" "$a/Contents/MacOS/wine"; ln -s ../Resources/wine/lib/wine/x86_64-unix/ntdll.so "$a/Contents/MacOS/ntdll.so"
conf "$a" exec "@bundle/Contents/MacOS/wine" wait_game_ms=1500 pre_exec_delay_ms=50
# NF-LoaderMain: no stub; CFBundleExecutable IS the loader copy (Contents/MacOS/wine), for a launcher that
#   spawns the shim's loader directly with args/env (LaunchServices launches would start wine with no args).
a=$(bash "$NF/mkapp.sh" NF-LoaderMain loadermain M 0.3 0.3 0.8 "$LOADER")
ln -s "$WINE_ROOT/lib/wine/x86_64-unix/ntdll.so" "$a/Contents/MacOS/ntdll.so"
# Sign inside-out: the loader copy in Contents/MacOS is nested code and must be signed before the bundle.
for app in "$APPS"/NF-*.app; do
  [ -f "$app/Contents/MacOS/wine" ] && [ ! -L "$app/Contents/MacOS/wine" ] && codesign --force -s - "$app/Contents/MacOS/wine" >/dev/null 2>&1
  codesign --force -s - "$app" > "$SPK/logs/codesign-$(basename "$app" .app).txt" 2>&1 || echo "codesign failed: $app ($(tail -1 "$SPK/logs/codesign-$(basename "$app" .app).txt"))"
done
ls "$APPS"
