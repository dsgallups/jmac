"""Same-length rewrite of a Wine loader's embedded __TEXT,__info_plist (doc 06 §9 option A).

usage: python3 -I patch_loader_plist.py <loader> <out> <bundle-id> <name> [--no-uielement]

Replaces the XML inside the section with a plist that adds LSApplicationCategoryType=games and
LSSupportsGameMode, padding with spaces to the original length, so no load command moves.
The output is an x86_64 binary (runs under Rosetta); re-sign ad hoc afterwards if wanted.
"""
import sys

src, dst, bid, name = sys.argv[1:5]
uielement = "--no-uielement" not in sys.argv
data = bytearray(open(src, "rb").read())
start = data.find(b"<?xml")
end = data.find(b"</plist>", start) + len(b"</plist>")
if start < 0 or end < len(b"</plist>"):
    sys.exit("no embedded plist found")
old_len = end - start
ui = "<key>LSUIElement</key><string>1</string>" if uielement else ""
new = (
    '<?xml version="1.0" encoding="UTF-8"?>\n'
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
    '<plist version="1.0"><dict>'
    "<key>CFBundleExecutable</key><string>wineloader</string>"
    f"<key>CFBundleIdentifier</key><string>{bid}</string>"
    "<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>"
    f"<key>CFBundleName</key><string>{name}</string>"
    "<key>CFBundlePackageType</key><string>APPL</string>"
    "<key>CFBundleShortVersionString</key><string>11.19</string>"
    "<key>NSPrincipalClass</key><string>WineApplication</string>"
    f"{ui}"
    "<key>LSApplicationCategoryType</key><string>public.app-category.games</string>"
    "<key>LSSupportsGameMode</key><true/>"
    "</dict></plist>"
).encode()
if len(new) > old_len:
    sys.exit(f"new plist {len(new)} B does not fit in {old_len} B")
# pad inside the document (before </plist>) so the section stays valid XML of the same size
new = new[: -len(b"</plist>")] + b" " * (old_len - len(new)) + b"</plist>"
data[start:end] = new
open(dst, "wb").write(data)
print(f"patched {old_len} B plist at offset {start}: {dst}")
