#!/usr/bin/env python3
"""Makes every icon file here from cat.svg.

Run it after changing the drawing. It needs rsvg-convert (librsvg2-bin on
Linux, `brew install librsvg` on a Mac) and nothing else.
"""

import pathlib
import struct
import subprocess
import tempfile
import zlib

HERE = pathlib.Path(__file__).resolve().parent
# macOS leaves room around the rounded square of a Dock icon: it is 824 of
# 1024 pixels wide. This view of cat.svg, whose square is 480 wide, gives that.
DOCK_VIEW = f"{256 - 480 * 1024 / 824 / 2} {256 - 480 * 1024 / 824 / 2} {480 * 1024 / 824} {480 * 1024 / 824}"


def png(size, view=None):
    """The icon `size` pixels square, as a PNG file."""
    svg = (HERE / "cat.svg").read_text(encoding="utf-8")
    if view:
        svg = svg.replace('viewBox="0 0 512 512"', f'viewBox="{view}"')
    return subprocess.run(
        ["rsvg-convert", "--width", str(size), "--height", str(size)],
        input=svg.encode(),
        stdout=subprocess.PIPE,
        check=True,
    ).stdout


def pixels(data):
    """The rows of an 8-bit RGBA PNG, as rsvg-convert writes them."""
    at, packed = 8, b""
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at : at + 8])
        body = data[at + 8 : at + 8 + length]
        if kind == b"IHDR":
            width, height, depth, colour = struct.unpack(">IIBB", body[:10])
            assert (depth, colour) == (8, 6), "not 8-bit RGBA"
        elif kind == b"IDAT":
            packed += body
        at += 12 + length
    raw, stride = zlib.decompress(packed), width * 4
    rows, above = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        filtered, row = raw[start], bytearray(raw[start + 1 : start + 1 + stride])
        for x in range(stride):
            left = row[x - 4] if x >= 4 else 0
            up = above[x]
            corner = above[x - 4] if x >= 4 else 0
            if filtered == 1:
                add = left
            elif filtered == 2:
                add = up
            elif filtered == 3:
                add = (left + up) // 2
            elif filtered == 4:
                guess = left + up - corner
                add = min((left, up, corner), key=lambda value: abs(guess - value))
            else:
                add = 0
            row[x] = (row[x] + add) & 0xFF
        rows.append(row)
        above = row
    return rows


def bitmap(data):
    """A PNG as the bitmap that .ico files hold for all but their largest."""
    rows = pixels(data)
    size = len(rows)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    colours = bytearray()
    for row in reversed(rows):
        for x in range(0, len(row), 4):
            red, green, blue, alpha = row[x : x + 4]
            colours += bytes((blue, green, red, alpha))
    # A mask of one bit a pixel, unused beside an alpha channel.
    mask = bytes((size + 31) // 32 * 4 * size)
    return header + bytes(colours) + mask


def ico(sizes):
    images = [png(size) if size >= 256 else bitmap(png(size)) for size in sizes]
    at = 6 + 16 * len(sizes)
    listing = struct.pack("<HHH", 0, 1, len(sizes))
    for size, image in zip(sizes, images):
        listing += struct.pack(
            "<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), at
        )
        at += len(image)
    return listing + b"".join(images)


def icns():
    """A Mac app's icon file: a PNG for each size Finder and the Dock ask for."""
    entries = b""
    for kind, size in [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"ic11", 32),  # 16 points on a sharp screen, and so on.
        (b"ic12", 64),
        (b"ic07", 128),
        (b"ic13", 256),
        (b"ic08", 256),
        (b"ic14", 512),
        (b"ic09", 512),
        (b"ic10", 1024),
    ]:
        image = png(size, DOCK_VIEW)
        entries += kind + struct.pack(">I", 8 + len(image)) + image
    return b"icns" + struct.pack(">I", 8 + len(entries)) + entries


def main():
    # Windows: the program file.
    (HERE / "booru-manager.ico").write_bytes(ico([16, 20, 24, 32, 40, 48, 64, 256]))
    # The Dock on a Mac, and the icon of the Mac app.
    (HERE / "dock.png").write_bytes(png(512, DOCK_VIEW))
    (HERE / "booru-manager.icns").write_bytes(icns())
    # Linux: the desktop's menus and docks. The app itself uses 256.png for
    # the window, on Windows too.
    for size in [16, 24, 32, 48, 64, 128, 256, 512]:
        (HERE / "linux" / f"{size}.png").write_bytes(png(size))


if __name__ == "__main__":
    main()
