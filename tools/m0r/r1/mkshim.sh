#!/bin/bash
# tools/m0r/r1/mkshim.sh: WP-0R.1 task 1. Builds the NF-LoaderMain-style DirectShim bundle on
# Sikarugir's loader, signs it ad hoc inside-out, registers it and pre-warms it.
#
#   $DEV/m0r/r1/shims/d3d11tri-67e29fb3.app/Contents/
#     Info.plist      ARCHITECTURE §11.2 keys; CFBundleExecutable = d3d11tri
#     MacOS/d3d11tri  clonefile of $SIK/lib/wine/x86_64-unix/wine (the loader IS the executable)
#     MacOS/ntdll.so  symlink -> $SIK/lib/wine/x86_64-unix/ntdll.so (how the loader finds its runtime)
#     Resources/AppIcon.icns
#
# Also prepares R1's prefix (APFS clone of the settled gfx-sik spike prefix) and the test exe.
# Wine runs (the pre-warm) hold $DEV/wine.lock, end with wineserver -k and a leak check.
# Writes $DEV/m0r/r1/shim.kv. Usage: bash tools/m0r/r1/mkshim.sh [--no-prewarm]
. "$(dirname "$0")/env.sh"
PREWARM=1; [ "${1:-}" = "--no-prewarm" ] && PREWARM=0

HOLD=0
cleanup() { if [ "$HOLD" = 1 ]; then r1_sweep "$R1/prewarm.env"; wtm_unlock wine; HOLD=0; fi; }
trap cleanup EXIT
trap 'exit 130' INT TERM

die() { r1_log "mkshim: $*"; exit 1; }

for p in "$SIK/lib/wine/x86_64-unix/wine" "$SIK/lib/wine/x86_64-unix/ntdll.so" "$SIK/bin/wineserver" \
         "$GCENX_LIB/libinotify.0.dylib" "$DXMT/x86_64-unix/winemetal.so" "$MVK_ICD" "$SRC_PFX/system.reg"; do
  [ -e "$p" ] || die "missing input $p"
done
r1_build || die "cannot build the r1 helper"
mkdir -p "$R1/shims" "$R1_APPS" "$R1_RUNS" "$R1/bin"
kv="$R1/shim.kv"; : > "$kv"
put() { echo "$1=$2" >> "$kv"; }

# Test exe: APFS clone of the mingw build (spikes/testapps, git-ignored; M0 moves it to testapps/).
src=$(r1_testapp_src) || die "no d3d11tri.exe found (build spikes/testapps or testapps first)"
cp -c "$src/d3d11tri.exe" "$R1_APPS/d3d11tri.exe.new" && mv "$R1_APPS/d3d11tri.exe.new" "$R1_APPS/d3d11tri.exe"
put testapp_src "$src/d3d11tri.exe"
put testapp_sha256 "$(shasum -a 256 "$R1_APPS/d3d11tri.exe" | cut -d' ' -f1)"

# Bundle, built aside and renamed into place.
tmp="$R1/shims/.tmp-$R1_SLUG.app"
rm -rf "$tmp"; mkdir -p "$tmp/Contents/MacOS" "$tmp/Contents/Resources"
cat > "$tmp/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$R1_BID</string>
  <key>CFBundleName</key><string>$R1_NAME</string>
  <key>CFBundleDisplayName</key><string>$R1_NAME</string>
  <key>CFBundleExecutable</key><string>$R1_SLUG</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>0.1</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>LSSupportsGameMode</key><true/>
  <key>GCSupportsGameMode</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>GCSupportsControllerUserInteraction</key><true/>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSMicrophoneUsageDescription</key><string>A Windows game may use the microphone for voice chat.</string>
  <key>NSLocalNetworkUsageDescription</key><string>A Windows game may look for local multiplayer games.</string>
</dict>
</plist>
EOF
plutil -lint "$tmp/Contents/Info.plist" >/dev/null || die "Info.plist does not lint"
cp -c "$SIK/lib/wine/x86_64-unix/wine" "$tmp/Contents/MacOS/$R1_SLUG" || die "clonefile of the loader failed"
ln -s "$SIK/lib/wine/x86_64-unix/ntdll.so" "$tmp/Contents/MacOS/ntdll.so"
if [ ! -x "$R1/bin/mkicon" ] || [ "$R1_TOOLS/swift/mkicon.swift" -nt "$R1/bin/mkicon" ]; then
  swiftc -O -o "$R1/bin/mkicon" "$R1_TOOLS/swift/mkicon.swift" 2> "$R1/bin/mkicon.build.log" || r1_log "mkicon build failed (see $R1/bin/mkicon.build.log)"
fi
if [ -x "$R1/bin/mkicon" ]; then
  "$R1/bin/mkicon" "$tmp/Contents/Resources/AppIcon.icns" 0.13 0.47 0.82 R1 || r1_log "icon generation failed"
fi

# Inside-out ad-hoc signature (ARCHITECTURE §11.2): the loader copy, then the bundle.
codesign --force -s - "$tmp/Contents/MacOS/$R1_SLUG" > "$R1/codesign.log" 2>&1 || die "codesign of the loader copy failed"
codesign --force -s - "$tmp" >> "$R1/codesign.log" 2>&1 || die "codesign of the bundle failed"
if [ -d "$R1_APP" ]; then "$LSREGISTER" -u "$R1_APP" >/dev/null 2>&1; rm -rf "$R1_APP"; fi
mv "$tmp" "$R1_APP"

put app "$R1_APP"
put bundle_id "$R1_BID"
put name "$R1_NAME"
put executable "$R1_EXE"
put loader_src "$SIK/lib/wine/x86_64-unix/wine"
put loader_src_sha256 "$(shasum -a 256 "$SIK/lib/wine/x86_64-unix/wine" | cut -d' ' -f1)"
put executable_sha256 "$(shasum -a 256 "$R1_EXE" | cut -d' ' -f1)"
put ntdll_link "$(readlink "$R1_APP/Contents/MacOS/ntdll.so")"
put icon "$([ -f "$R1_APP/Contents/Resources/AppIcon.icns" ] && echo 1 || echo 0)"
codesign -v "$R1_APP" >> "$R1/codesign.log" 2>&1 && put codesign_verify ok || die "codesign -v fails"
if codesign -v --strict "$R1_APP" >> "$R1/codesign.log" 2>&1; then
  put codesign_verify_strict ok
else
  put codesign_verify_strict "fail: $(codesign -v --strict "$R1_APP" 2>&1 | tail -1 | sed 's/.*: //')"
fi
put codesign_identifier "$(codesign -dv "$R1_APP" 2>&1 | sed -n 's/^Identifier=//p')"

# Registration (a never-registered bundle can miss identification on its first direct spawn [S04 §1.4]).
"$LSREGISTER" -f "$R1_APP" || die "lsregister -f failed"
"$LSREGISTER" -dump > "$R1/lsregister.dump" 2>/dev/null
if grep -qF "$R1_BID" "$R1/lsregister.dump" && grep -qF "$R1_APP" "$R1/lsregister.dump"; then
  put lsregister ok
else
  put lsregister missing; rm -f "$R1/lsregister.dump"; die "bundle not in the LaunchServices database"
fi
rm -f "$R1/lsregister.dump"

# Prefix: APFS clone of the settled Sikarugir prefix, taken under the wine lock so no server is live.
if [ ! -f "$R1_PFX/system.reg" ]; then
  r1_lock_wine_quiet || die "wine lock"
  HOLD=1
  r1_write_env "$R1/prewarm.env"
  rm -rf "$R1_PFX"
  cp -c -R "$SRC_PFX" "$R1_PFX" || die "prefix clone failed"
  put prefix_cloned_from "$SRC_PFX"
fi
put prefix "$R1_PFX"

# Pre-warm (§11.2): one `cmd /c exit` through the shim absorbs the Rosetta AOT cost of the new path.
if [ "$PREWARM" = 1 ]; then
  r1_memcheck || die "memory"
  if [ "$HOLD" != 1 ]; then r1_lock_wine_quiet || die "wine lock"; HOLD=1; fi
  r1_write_env "$R1/prewarm.env"
  r1_leak_report >/dev/null || r1_sweep "$R1/prewarm.env"
  : > "$R1/prewarm.log"
  t0=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
  "$R1_BIN" exec --env-file "$R1/prewarm.env" --cwd "$R1_APPS" --deadline-s 120 --log "$R1/prewarm.log" -- "$R1_EXE" cmd /c exit
  rc=$?
  t1=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
  put prewarm_rc "$rc"
  put prewarm_ms "$((t1 - t0))"
  # second pass: warm numbers for comparison
  t0=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
  "$R1_BIN" exec --env-file "$R1/prewarm.env" --cwd "$R1_APPS" --deadline-s 60 --log "$R1/prewarm.log" -- "$R1_EXE" cmd /c exit
  put prewarm2_rc "$?"
  t1=$(perl -MTime::HiRes=time -e 'printf "%d", time*1000')
  put prewarm2_ms "$((t1 - t0))"
  r1_sweep "$R1/prewarm.env"
  put prewarm_leaks "$(r1_leak_report)"
  wtm_unlock wine; HOLD=0
fi
r1_log "shim ready: $R1_APP"
cat "$kv"
