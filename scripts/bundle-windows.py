#!/usr/bin/env python3
"""Package Trogdor for Windows with a multi-resolution Burninator Ink .ico file.

  python3 scripts/bundle-windows.py \\
      --binary target/release/trogdor-desktop.exe --cli target/release/trogdor.exe \\
      --output .local/windows-stage \\
      --archive .local/trogdor-<version>-windows-x86_64.zip \\
      --checksums .local/SHA256SUMS

``--archive`` writes that ``.zip`` (``trogdor-desktop.exe``, optional ``trogdor.exe``,
``Trogdor.ico``, ``install.ps1``, ``uninstall.ps1``). The same flag also accepts
``trogdor-<version>-windows-<arch>.tar.gz``, which contains only the binaries and
``Trogdor.ico`` for ``platform_asset_name`` in ``src/updater.rs``.
The in-app updater does not select the ``.zip``.
"""
from __future__ import annotations

import argparse
import pathlib
import shutil
import struct
import sys
import zlib

_SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
if str(_SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPT_DIR))

import release_common  # noqa: E402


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


def build_ico(rgba_1024: bytes, sizes: tuple[int, ...] = (16, 32, 64, 128, 256)) -> bytes:
    images = []
    for size in sizes:
        scaled = downscale_pow2(1024, rgba_1024, size)
        images.append((size, encode_png_rgba(size, size, scaled)))
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = bytearray()
    body = bytearray()
    for size, png in images:
        dim = 0 if size >= 256 else size
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset))
        body.extend(png)
        offset += len(png)
    return header + bytes(entries) + bytes(body)


DESKTOP_NAME = "trogdor-desktop.exe"
CLI_NAME = "trogdor.exe"
ICON_NAME = "Trogdor.ico"
ZIP_INSTALLER_SCRIPTS = (
    ("install.ps1", pathlib.PurePosixPath("packaging/install-windows.ps1")),
    ("uninstall.ps1", pathlib.PurePosixPath("packaging/uninstall-windows.ps1")),
)


def _repo_root() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


def _ensure_real_dir(path: pathlib.Path) -> None:
    release_common.reject_symlink_chain(path)
    path.mkdir(parents=True, exist_ok=True)
    if release_common.is_link(path) or not path.is_dir():
        raise RuntimeError(f"Expected real directory at {path}")


def _place_executable(src: pathlib.Path, dest: pathlib.Path) -> None:
    if release_common.is_link(src) or not src.is_file():
        if release_common.is_link(src):
            raise RuntimeError(f"Refusing to follow symbolic link at {src}")
        raise RuntimeError(f"Binary must be a regular file: {src}")
    if release_common.is_link(dest):
        raise RuntimeError(f"Refusing to follow symbolic link at {dest}")
    if dest.exists() and not dest.is_file():
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    shutil.copy2(src, dest)
    dest.chmod(0o755)


def packaged_names(*, include_cli: bool) -> list[str]:
    names = [DESKTOP_NAME]
    if include_cli:
        names.append(CLI_NAME)
    names.append(ICON_NAME)
    return names


def write_release_archive(
    output: pathlib.Path,
    dest: pathlib.Path,
    version: str,
    *,
    include_cli: bool,
    repo_root: pathlib.Path | None = None,
) -> None:
    """Write the Windows zip (with install/uninstall scripts), or the updater tar.gz."""
    allowed = release_common.platform_archive_names(version, "windows", (".zip", ".tar.gz"))
    release_common.require_archive_basename(dest.name, allowed)
    if release_common.is_link(output) or not output.is_dir():
        raise RuntimeError(f"Output directory must be a real directory: {output}")
    release_common.reject_path_inside(dest, output, "archive", "output directory")
    names = packaged_names(include_cli=include_cli)
    files = [(name, output / name) for name in names]
    if dest.name.endswith(".tar.gz"):
        with release_common.ustar_gzip(dest) as writer:
            for _name, path in files:
                writer.add_file(path.name, path)
        return
    if not dest.name.endswith(".zip"):
        raise RuntimeError(f"Archive path must end in .zip or .tar.gz: {dest.name}")
    root = repo_root if repo_root is not None else _repo_root()
    scripts: list[tuple[str, pathlib.Path]] = []
    for arcname, rel_src in ZIP_INSTALLER_SCRIPTS:
        script_path = root.joinpath(*rel_src.parts)
        release_common.assert_real_file(script_path)
        scripts.append((arcname, script_path))
    with release_common.zip_archive(dest) as writer:
        for _name, path in files:
            writer.add_file(path.name, path)
        for arcname, script_path in scripts:
            writer.add_file(arcname, script_path)


def install_bundle(
    repo_root: pathlib.Path,
    binary: pathlib.Path,
    output: pathlib.Path,
    cli: pathlib.Path | None,
) -> None:
    icon_src = repo_root / "assets/brand/options/02-burninator-ink/icon-1024.png"
    if release_common.is_link(icon_src) or not icon_src.is_file():
        raise RuntimeError(f"Icon source must be a regular file: {icon_src}")
    width, height, rgba = decode_png_rgba(icon_src.read_bytes())
    if (width, height) != (1024, 1024):
        raise RuntimeError(f"Expected 1024x1024 source icon, got {width}x{height}")

    _ensure_real_dir(output)
    _place_executable(binary, output / DESKTOP_NAME)
    cli_dst = output / CLI_NAME
    if cli is None:
        if release_common.is_link(cli_dst):
            raise RuntimeError(f"Refusing to follow symbolic link at {cli_dst}")
        if cli_dst.is_file():
            cli_dst.unlink()
        elif cli_dst.exists():
            raise RuntimeError(f"Refusing to overwrite non-file at {cli_dst}")
    else:
        _place_executable(cli, cli_dst)
    ico_path = output / ICON_NAME
    if release_common.is_link(ico_path):
        raise RuntimeError(f"Refusing to follow symbolic link at {ico_path}")
    if ico_path.exists() and not ico_path.is_file():
        raise RuntimeError(f"Refusing to overwrite non-file at {ico_path}")
    ico_path.write_bytes(build_ico(rgba))
    ico_path.chmod(0o644)


def _prepare_release_args(args: argparse.Namespace, version: str) -> None:
    if args.checksums and not args.archive:
        raise RuntimeError("--checksums requires --archive.")
    if args.archive is not None:
        allowed = release_common.platform_archive_names(version, "windows", (".zip", ".tar.gz"))
        release_common.require_archive_basename(args.archive.name, allowed)
    if args.checksums is not None and args.checksums.name != release_common.SUMS_NAME:
        raise RuntimeError(
            "Checksum path must be named SHA256SUMS (src/updater.rs SUMS_NAME)."
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Package Trogdor for Windows.")
    parser.add_argument("--binary", type=pathlib.Path, required=True, help="Path to trogdor-desktop")
    parser.add_argument(
        "--cli",
        type=pathlib.Path,
        default=None,
        help="Optional trogdor CLI binary, packaged as trogdor.exe",
    )
    parser.add_argument("--output", type=pathlib.Path, required=True, help="Staging directory")
    parser.add_argument(
        "--archive",
        type=pathlib.Path,
        default=None,
        help="trogdor-<version>-windows-<arm64|x86_64>.zip, or the updater .tar.gz of that stem",
    )
    parser.add_argument(
        "--checksums",
        type=pathlib.Path,
        default=None,
        help="Write SHA256SUMS (64 hex digits, two spaces, asset filename)",
    )
    args = parser.parse_args(argv)

    try:
        repo_root = _repo_root()
        version = release_common.cargo_version(repo_root)
        _prepare_release_args(args, version)
        if args.archive is not None:
            release_common.reject_path_inside(args.archive, args.output, "archive", "output directory")
        if args.checksums is not None:
            release_common.reject_path_inside(args.checksums, args.output, "checksums", "output directory")
        install_bundle(repo_root, args.binary, args.output, args.cli)
        if args.archive is not None:
            write_release_archive(
                args.output,
                args.archive,
                version,
                include_cli=args.cli is not None,
                repo_root=repo_root,
            )
        if args.checksums is not None:
            release_common.write_checksums([args.archive], args.checksums)
        print(args.output.resolve())
        if args.archive is not None:
            print(f"Archive: {args.archive.resolve()}")
        if args.checksums is not None:
            print(f"Checksums: {args.checksums.resolve()}")
    except RuntimeError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
