#!/bin/bash
# mkapp.sh <AppName> <id-suffix> <icon-label> <r> <g> <b> <executable-src> [extra-plist-xml]
# Builds $APPS/<AppName>.app with the game keys from docs/research/06 §10.3, an icon, and the given
# CFBundleExecutable (copied in). launch.conf (for nf-stub) is written by the caller.
set -euo pipefail
. "$(dirname "$0")/env.sh"
name=$1 id=$2 label=$3 r=$4 g=$5 b=$6 exe_src=$7 extra=${8:-}
app="$APPS/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
exe=$(basename "$exe_src")
cp "$exe_src" "$app/Contents/MacOS/$exe"
"$SPK/mkicon" "$app/Contents/Resources/AppIcon.icns" "$r" "$g" "$b" "$label"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.dsgallups.wintomac.spike.$id</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleDisplayName</key><string>$name</string>
  <key>CFBundleExecutable</key><string>$exe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>0.1</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>LSSupportsGameMode</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>GCSupportsControllerUserInteraction</key><true/>
$extra
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null
echo "$app"
