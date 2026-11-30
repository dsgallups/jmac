"""Writes app.ico and small.ico for the wtm-pe scan fixture (deterministic, stdlib only).

Run with `python3 -I make_ico.py <out-dir>` (build.sh does). The pixel formulas are mirrored in
crates/wtm-pe/tests/icons.rs, which asserts the decoded pixels:

app.ico (the first icon group, so the application icon):
  - 16x16, 32 bpp DIB with alpha:    rgba = (x*16, y*16, 200, 255 if x < 8 else 64)
  - 32x32, 8 bpp palette DIB + AND:  palette[i] = (i, 255-i, i//2); index = (x+y) % 256;
                                     transparent where (x+y) % 5 == 0
  - 48x48, 24 bpp DIB + AND:         rgb = (x*5, y*5, 77); transparent where x < 4
  - 256x256 PNG, RGBA:               with (bx, by) = (x//16*16, y//16*16):
                                     rgba = (bx, by, 255-bx, 255 if (x//32 + y//32) % 2 == 0 else 128)
small.ico (a second group, never chosen):
  - 16x16, 32 bpp DIB:               rgba = (1, 2, 3, 255)
"""

import struct
import sys
import zlib


def dib(w, h, bpp, pixel, palette=None, transparent=lambda x, y: False):
    """A BITMAPINFOHEADER DIB as icons store it: XOR rows then AND rows, bottom-up."""
    hdr = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, bpp, 0, 0, 0, 0,
                      len(palette) if palette else 0, 0)
    pal = b"".join(struct.pack("<BBBB", b, g, r, 0) for (r, g, b) in (palette or []))
    stride = ((w * bpp + 31) // 32) * 4
    rows = []
    for y in reversed(range(h)):
        row = bytearray()
        for x in range(w):
            p = pixel(x, y)
            if bpp == 32:
                r, g, b, a = p
                row += bytes((b, g, r, a))
            elif bpp == 24:
                r, g, b = p
                row += bytes((b, g, r))
            elif bpp == 8:
                row.append(p)
        row += b"\0" * (stride - len(row))
        rows.append(bytes(row))
    and_stride = ((w + 31) // 32) * 4
    masks = []
    for y in reversed(range(h)):
        row = bytearray(and_stride)
        for x in range(w):
            if transparent(x, y):
                row[x // 8] |= 0x80 >> (x % 8)
        masks.append(bytes(row))
    return hdr + pal + b"".join(rows) + b"".join(masks)


def png(w, h, pixel):
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))
    raw = b"".join(b"\0" + b"".join(bytes(pixel(x, y)) for x in range(w)) for y in range(h))
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b""))


def ico(images):
    """images: (width, height, bpp, colors, data)."""
    out = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    body = b""
    for (w, h, bpp, colors, data) in images:
        out += struct.pack("<BBBBHHII", w % 256, h % 256, colors, 0, 1, bpp, len(data), offset)
        offset += len(data)
        body += data
    return out + body


def main(out_dir):
    palette = [(i, 255 - i, i // 2) for i in range(256)]
    app = ico([
        (16, 16, 32, 0, dib(16, 16, 32,
                            lambda x, y: (x * 16, y * 16, 200, 255 if x < 8 else 64))),
        (32, 32, 8, 0, dib(32, 32, 8, lambda x, y: (x + y) % 256, palette,
                           lambda x, y: (x + y) % 5 == 0)),
        (48, 48, 24, 0, dib(48, 48, 24, lambda x, y: (x * 5, y * 5, 77),
                            transparent=lambda x, y: x < 4)),
        (256, 256, 32, 0, png(256, 256, lambda x, y: (
            x // 16 * 16, y // 16 * 16, 255 - x // 16 * 16,
            255 if (x // 32 + y // 32) % 2 == 0 else 128))),
    ])
    small = ico([(16, 16, 32, 0, dib(16, 16, 32, lambda x, y: (1, 2, 3, 255)))])
    with open(f"{out_dir}/app.ico", "wb") as f:
        f.write(app)
    with open(f"{out_dir}/small.ico", "wb") as f:
        f.write(small)


if __name__ == "__main__":
    main(sys.argv[1])
