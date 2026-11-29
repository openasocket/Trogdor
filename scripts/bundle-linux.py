#!/usr/bin/env python3
"""Package or install Trogdor for Ubuntu/freedesktop Linux desktops (Wayland & X11).

Installs the desktop executable, hicolor PNG icons (64/128/256/512/1024px),
and dev.trogdor.Trogdor.desktop with matching StartupWMClass so Ubuntu's GNOME
Dock and application launcher bind the Burninator Ink dragon icon natively.
"""
import argparse
import pathlib
import shutil
import struct
import zlib


def decode_png_rgba(data: bytes) -> tuple[int, int, bytes]:
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("Not a valid PNG")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        kind = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
            if bit_depth != 8 or color_type not in (2, 6):
                raise ValueError(f"Unsupported PNG format: depth={bit_depth} color={color_type}")
        elif kind == b"IDAT":
            idat.extend(chunk)
        elif kind == b"IEND":
            break
    raw = zlib.decompress(bytes(idat))
    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    recon = bytearray(height * stride)
    src = 0
    for y in range(height):
        filt = raw[src]
        src += 1
        row_start = y * stride
        for x in range(stride):
            v = raw[src]
            src += 1
            a = recon[row_start + x - bpp] if x >= bpp else 0
            b = recon[row_start - stride + x] if y > 0 else 0
            c = recon[row_start - stride + x - bpp] if (x >= bpp and y > 0) else 0
            if filt == 0:
                p = 0
            elif filt == 1:
                p = a
            elif filt == 2:
                p = b
            elif filt == 3:
                p = (a + b) // 2
            elif filt == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                p = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
            else:
                raise ValueError(f"Unsupported PNG filter {filt}")
            recon[row_start + x] = (v + p) & 0xFF
    if bpp == 4:
        return width, height, bytes(recon)
    rgba = bytearray(width * height * 4)
    for i in range(width * height):
        rgba[i * 4 : i * 4 + 3] = recon[i * 3 : i * 3 + 3]
        rgba[i * 4 + 3] = 255
    return width, height, bytes(rgba)


def encode_png_rgba(width: int, height: int, rgba: bytes) -> bytes:
    def chunk(kind: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(kind + payload) & 0xFFFFFFFF
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", crc)

    stride = width * 4
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw.extend(rgba[y * stride : (y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def downscale_pow2(src_size: int, rgba: bytes, dst_size: int) -> bytes:
    if dst_size == src_size:
        return rgba
    step = src_size // dst_size
    area = step * step
    out = bytearray(dst_size * dst_size * 4)
    for y in range(dst_size):
        for x in range(dst_size):
            r = g = b = a = 0
            for dy in range(step):
                row = ((y * step + dy) * src_size + x * step) * 4
                for dx in range(step):
                    i = row + dx * 4
                    alpha = rgba[i + 3]
                    r += rgba[i] * alpha
                    g += rgba[i + 1] * alpha
                    b += rgba[i + 2] * alpha
                    a += alpha
            oi = (y * dst_size + x) * 4
            if a:
                out[oi] = r // a
                out[oi + 1] = g // a
                out[oi + 2] = b // a
            out[oi + 3] = a // area
    return bytes(out)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    parser.add_argument(
        "--prefix",
        type=pathlib.Path,
        default=pathlib.Path.home() / ".local",
        help="Install prefix (default: ~/.local, or a staging directory for packaging)",
    )
    parser.add_argument(
        "--exec-path",
        type=str,
        default=None,
        help="Override Exec= path in the .desktop file (defaults to <prefix>/bin/trogdor-desktop)",
    )
    args = parser.parse_args()

    root = pathlib.Path(__file__).resolve().parent.parent
    icon_src = root / "assets/brand/options/02-burninator-ink/icon-1024.png"
    w, h, rgba = decode_png_rgba(icon_src.read_bytes())
    if (w, h) != (1024, 1024):
        raise ValueError(f"Expected 1024x1024 source icon, got {w}x{h}")

    bin_dir = args.prefix / "bin"
    apps_dir = args.prefix / "share/applications"
    icons_root = args.prefix / "share/icons/hicolor"
    bin_dir.mkdir(parents=True, exist_ok=True)
    apps_dir.mkdir(parents=True, exist_ok=True)

    dst_bin = bin_dir / "trogdor-desktop"
    shutil.copy2(args.binary, dst_bin)
    dst_bin.chmod(0o755)

    for size in (64, 128, 256, 512, 1024):
        icon_dir = icons_root / f"{size}x{size}/apps"
        icon_dir.mkdir(parents=True, exist_ok=True)
        scaled = downscale_pow2(1024, rgba, size)
        (icon_dir / "dev.trogdor.Trogdor.png").write_bytes(encode_png_rgba(size, size, scaled))

    exec_cmd = args.exec_path or str(dst_bin.resolve())
    desktop_entry = "\n".join(
        [
            "[Desktop Entry]",
            "Type=Application",
            "Version=1.5",
            "Name=Trogdor",
            "GenericName=AI Account Control",
            "Comment=Monitor AI CLI usage, quotas, and account routing",
            f"Exec={exec_cmd}",
            "Icon=dev.trogdor.Trogdor",
            "Terminal=false",
            "Categories=Development;Utility;",
            "StartupNotify=true",
            "StartupWMClass=dev.trogdor.Trogdor",
            "",
        ]
    )
    desktop_path = apps_dir / "dev.trogdor.Trogdor.desktop"
    desktop_path.write_text(desktop_entry, encoding="utf-8")
    print(f"Installed Linux bundle at {args.prefix.resolve()} ({desktop_path.name})")


if __name__ == "__main__":
    main()
