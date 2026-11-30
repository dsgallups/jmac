"""Spike 03 Q4 cross-check: walk appinfo.vdf v41 entry headers without a VDF parser.
Run: python3 -I spikes/steam/appinfo_walk.py [path]. Prints counts only."""
import os, struct, sys

p = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/Library/Application Support/Steam/appcache/appinfo.vdf")
b = open(p, "rb").read()
magic, universe = struct.unpack_from("<II", b, 0)
assert magic in (0x07564428, 0x07564429), hex(magic)
off = 8
strtab_off = None
if magic == 0x07564429:  # v41: u64 offset of the key string table follows the header
    (strtab_off,) = struct.unpack_from("<Q", b, off)
    off += 8
n = 0
while True:
    (appid,) = struct.unpack_from("<I", b, off)
    if appid == 0:
        break
    (size,) = struct.unpack_from("<I", b, off + 4)
    off += 8 + size
    n += 1
nstr = None
if strtab_off is not None:
    (nstr,) = struct.unpack_from("<I", b, strtab_off)
print(f"magic=0x{magic:08x} universe={universe} apps={n} end_marker_at={off} strtab_off={strtab_off} strtab_strings={nstr} file_bytes={len(b)}")
