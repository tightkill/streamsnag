#!/usr/bin/env python3
"""生成 .app 图标源图（无第三方依赖）。

输出 1024x1024 RGBA PNG：深色圆角方块 + 字母 N + 下载箭头。
build-app.sh 会把它转成 .icns；图标源图保留在仓库里，方便以后替换。
"""
from pathlib import Path
import struct
import zlib

SIZE = 1024
RADIUS = 220


def chunk(tag: bytes, data: bytes) -> bytes:
    return (
        struct.pack(">I", len(data))
        + tag
        + data
        + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    )


def write_png(path: Path, rows: list[bytes]) -> None:
    raw = b"".join(b"\x00" + row for row in rows)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def inside_rounded(x: int, y: int) -> bool:
    dx = max(RADIUS - x, 0, x - (SIZE - 1 - RADIUS))
    dy = max(RADIUS - y, 0, y - (SIZE - 1 - RADIUS))
    return dx * dx + dy * dy <= RADIUS * RADIUS


def inside_n(x: int, y: int) -> bool:
    # 两条竖杠
    if 270 <= x <= 355 and 250 <= y <= 720:
        return True
    if 669 <= x <= 754 and 250 <= y <= 720:
        return True
    # 斜杠：从左上到右下的带状区域
    if 250 <= y <= 720:
        t = (y - 250) / 470.0
        cx = 312 + 400 * t
        if abs(x - cx) <= 54:
            return True
    return False


def inside_arrow(x: int, y: int) -> bool:
    # 箭头竖杆
    if 486 <= x <= 538 and 640 <= y <= 790:
        return True
    # 箭头三角
    if 780 <= y <= 880:
        half = int((880 - y) * 0.9)
        if abs(x - 512) <= half:
            return True
    return False


def main() -> None:
    rows: list[bytes] = []
    for y in range(SIZE):
        row = bytearray()
        for x in range(SIZE):
            if not inside_rounded(x, y):
                row.extend((0, 0, 0, 0))
                continue
            t = (x + y) / (2 * SIZE)
            r = int(31 + 8 * (1 - t))
            g = int(41 + 10 * (1 - t))
            b = int(55 + 15 * (1 - t))
            if inside_n(x, y):
                r, g, b = 245, 248, 252
            if inside_arrow(x, y):
                r, g, b = 96, 165, 250
            row.extend((r, g, b, 255))
        rows.append(bytes(row))
    out = Path(__file__).resolve().parent.parent / "assets" / "AppIcon.png"
    out.parent.mkdir(parents=True, exist_ok=True)
    write_png(out, rows)
    print(out)


if __name__ == "__main__":
    main()
