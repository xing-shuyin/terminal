#!/usr/bin/env python3
"""Draws the Terminal app icon: assets/icon.png and assets/icon.ico.

Only the standard library, so it runs anywhere Python does:

    uv run --no-project python scripts/make_icon.py
"""

import math
import struct
import zlib
from pathlib import Path

ASSETS = Path(__file__).resolve().parent.parent / "assets"

BG_TOP = (32, 38, 51)
BG_BOTTOM = (13, 16, 22)
BORDER = (64, 74, 94)
CHEVRON = (126, 231, 135)
UNDERSCORE = (230, 237, 243)


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def rounded_rect_distance(x, y, size, radius):
    half = size / 2
    qx = abs(x - half) - (half - radius)
    qy = abs(y - half) - (half - radius)
    ax, ay = max(qx, 0.0), max(qy, 0.0)
    return math.hypot(ax, ay) + min(max(qx, qy), 0.0) - radius


def segment_distance(px, py, ax, ay, bx, by):
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    t = max(0.0, min(1.0, (wx * vx + wy * vy) / (vx * vx + vy * vy)))
    return math.hypot(px - (ax + t * vx), py - (ay + t * vy))


def shade(x, y, size):
    """One supersampled pixel: (r, g, b, a), alpha 0 outside the rounded square."""
    radius = size * 0.22
    d = rounded_rect_distance(x, y, size, radius)
    if d > 0:
        return (0, 0, 0, 0)
    bg = lerp(BG_TOP, BG_BOTTOM, y / size)
    if d > -size * 0.010:
        bg = lerp(bg, BORDER, 0.85)
    chevron = min(
        segment_distance(x, y, size * 0.32, size * 0.36, size * 0.47, size * 0.50),
        segment_distance(x, y, size * 0.47, size * 0.50, size * 0.32, size * 0.64),
    )
    underscore = segment_distance(
        x, y, size * 0.54, size * 0.64, size * 0.68, size * 0.64
    )
    thickness = size * 0.045
    color = bg
    if chevron < thickness:
        color = CHEVRON
    if underscore < thickness:
        color = UNDERSCORE
    return (color[0], color[1], color[2], 255)


def render(size, supersample=4):
    """RGBA pixels of the icon at `size`, antialiased by supersampling."""
    big = size * supersample
    samples = [shade(x + 0.5, y + 0.5, big) for y in range(big) for x in range(big)]
    out = bytearray()
    count = supersample * supersample
    for y in range(size):
        for x in range(size):
            r = g = b = a = 0
            for dy in range(supersample):
                row = (y * supersample + dy) * big + x * supersample
                for dx in range(supersample):
                    pr, pg, pb, pa = samples[row + dx]
                    r += pr * pa
                    g += pg * pa
                    b += pb * pa
                    a += pa
            if a == 0:
                out += b"\x00\x00\x00\x00"
            else:
                out += bytes((r // a, g // a, b // a, a // count))
    return bytes(out)


def png(size, rgba):
    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    stride = size * 4
    raw = b"".join(
        b"\x00" + rgba[y * stride : (y + 1) * stride] for y in range(size)
    )
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def ico(sizes):
    images = [(size, png(size, render(size))) for size in sizes]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = b""
    payload = b""
    for size, image in images:
        side = 0 if size >= 256 else size
        entries += struct.pack(
            "<BBBBHHII", side, side, 0, 0, 1, 32, len(image), offset
        )
        offset += len(image)
        payload += image
    return header + entries + payload


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    # 512 is the largest size the icon set needs half of, and plenty for a
    # window icon; the ICO renders its own small sizes.
    (ASSETS / "icon.png").write_bytes(png(512, render(512, supersample=3)))
    (ASSETS / "icon.ico").write_bytes(ico([16, 24, 32, 48, 64, 128, 256]))
    print(f"wrote {ASSETS / 'icon.png'} and {ASSETS / 'icon.ico'}")


if __name__ == "__main__":
    main()
