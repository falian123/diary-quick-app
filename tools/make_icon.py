"""Generate assets/icon.ico matching src/icon.rs (two gradient bars).

Pure standard library; run from the project root: python tools/make_icon.py
"""
import os
import struct
import zlib

REF_W, REF_H, REF_LEFT_W, REF_GAP_END, REF_RADIUS = 30.0, 38.0, 20.0, 23.0, 3.0


def lerp(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def inside_round_rect(x, y):
    r = REF_RADIUS
    if x < 0.0 or x > REF_W or y < 0.0 or y > REF_H:
        return False
    dx = r - x if x < r else (x - (REF_W - r) if x > REF_W - r else 0.0)
    dy = r - y if y < r else (y - (REF_H - r) if y > REF_H - r else 0.0)
    return dx * dx + dy * dy <= r * r


def render(size):
    s = float(size)
    k = (s * 0.80) / REF_H
    off_x = (s - REF_W * k) / 2.0
    off_y = (s - REF_H * k) / 2.0
    left_top, left_bottom = (91.0, 108.0, 255.0), (139.0, 92.0, 246.0)
    right_top, right_bottom = (45.0, 212.0, 191.0), (14.0, 165.0, 233.0)
    ss = 4
    out = bytearray(size * size * 4)
    for py in range(size):
        for px in range(size):
            acc = [0.0, 0.0, 0.0]
            hits = 0
            for sy in range(ss):
                for sx in range(ss):
                    fx = px + (sx + 0.5) / ss
                    fy = py + (sy + 0.5) / ss
                    cx = (fx - off_x) / k
                    cy = (fy - off_y) / k
                    if not inside_round_rect(cx, cy):
                        continue
                    t = min(max(cy / REF_H, 0.0), 1.0)
                    if cx < REF_LEFT_W:
                        r, g, b = lerp(left_top, left_bottom, t)
                    elif cx > REF_GAP_END:
                        r, g, b = lerp(right_top, right_bottom, t)
                    else:
                        continue
                    acc[0] += r
                    acc[1] += g
                    acc[2] += b
                    hits += 1
            if hits:
                i = (py * size + px) * 4
                out[i] = min(max(round(acc[0] / hits), 0), 255)
                out[i + 1] = min(max(round(acc[1] / hits), 0), 255)
                out[i + 2] = min(max(round(acc[2] / hits), 0), 255)
                out[i + 3] = round(hits / (ss * ss) * 255.0)
    return bytes(out)


def png_bytes(size, rgba):
    raw = bytearray()
    stride = size * 4
    for y in range(size):
        raw.append(0)
        raw.extend(rgba[y * stride:(y + 1) * stride])

    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))

    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
            + chunk(b"IEND", b""))


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = []
    for size in sizes:
        rgba = render(size)
        images.append((size, png_bytes(size, rgba)))
        if size == 256:
            with open(os.path.join(root, "dist", "icon_preview.png"), "wb") as f:
                f.write(images[-1][1])
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, data in images:
        entries += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32,
                               len(data), offset)
        blobs += data
        offset += len(data)
    os.makedirs(os.path.join(root, "assets"), exist_ok=True)
    with open(os.path.join(root, "assets", "icon.ico"), "wb") as f:
        f.write(header + entries + blobs)
    print("wrote assets/icon.ico", 6 + 16 * len(images) + len(blobs), "bytes")

    # macOS .app 图标：icns 容器内直接放 PNG（10.7+ 支持）。
    icns_types = [(16, b"icp4"), (32, b"icp5"), (64, b"icp6"),
                  (128, b"ic07"), (256, b"ic08"), (512, b"ic09")]
    chunks = b""
    for size, tag in icns_types:
        data = png_bytes(size, render(size))
        chunks += tag + struct.pack(">I", len(data) + 8) + data
    icns = b"icns" + struct.pack(">I", 8 + len(chunks)) + chunks
    with open(os.path.join(root, "assets", "icon.icns"), "wb") as f:
        f.write(icns)
    print("wrote assets/icon.icns", len(icns), "bytes")


if __name__ == "__main__":
    main()
