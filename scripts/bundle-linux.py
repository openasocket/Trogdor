#!/usr/bin/env python3
"""Package or install Trogdor for Ubuntu/freedesktop Linux desktops (Wayland & X11).

Installs the desktop executable, optional ``trogdor`` CLI, hicolor PNG icons
(64/128/256/512/1024px), and dev.trogdor.Trogdor.desktop with matching
StartupWMClass so Ubuntu's GNOME Dock and application launcher bind the
Burninator Ink dragon icon natively.

Release archive (src/updater.rs platform_asset_name):

  python3 scripts/bundle-linux.py \\
      --binary target/release/trogdor-desktop --cli target/release/trogdor \\
      --prefix .local/linux-stage --exec-path trogdor-desktop \\
      --archive .local/trogdor-<version>-linux-x86_64.tar.gz \\
      --checksums .local/SHA256SUMS

The archive contains only the Trogdor-owned prefix paths (``bin/``, the desktop
entry, and hicolor icons) plus top-level ``install.sh`` and ``uninstall.sh``
helpers, not the rest of ``--prefix``. On Linux, ``src/updater.rs`` verifies
``SHA256SUMS`` and hands the verified ``.tar.gz`` to the user for manual
install, so bundling ``install.sh`` and ``uninstall.sh`` is updater-safe.
"""
from __future__ import annotations

import argparse
import os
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


ICON_SIZES = (64, 128, 256, 512, 1024)
DESKTOP_NAME = "dev.trogdor.Trogdor.desktop"
ICON_NAME = "dev.trogdor.Trogdor.png"
INSTALLER_SCRIPTS = (
    ("install.sh", pathlib.PurePosixPath("packaging/install-linux.sh")),
    ("uninstall.sh", pathlib.PurePosixPath("packaging/uninstall-linux.sh")),
)


def _repo_root() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parent.parent


_DESKTOP_EXEC_NEEDS_QUOTE = frozenset(' "\'\\><~|&;$*?()#`=')


def _format_desktop_exec(exec_cmd: str) -> str:
    """Validate and quote Exec= per the Freedesktop Desktop Entry Specification."""
    if not exec_cmd:
        raise RuntimeError("Desktop entry Exec path must not be empty.")
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in exec_cmd):
        raise RuntimeError("Desktop entry Exec path must not contain control characters.")
    escaped_pct = exec_cmd.replace("%", "%%")
    if any(ch in _DESKTOP_EXEC_NEEDS_QUOTE for ch in escaped_pct):
        escaped = (
            escaped_pct.replace("\\", "\\\\")
            .replace('"', '\\"')
            .replace("`", "\\`")
            .replace("$", "\\$")
        )
        return f'"{escaped}"'
    return escaped_pct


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
    os.chmod(dest, 0o755)


def _write_regular_file(path: pathlib.Path, data: bytes, mode: int = 0o644) -> None:
    if release_common.is_link(path):
        raise RuntimeError(f"Refusing to follow symbolic link at {path}")
    if path.exists() and not path.is_file():
        raise RuntimeError(f"Refusing to overwrite non-file at {path}")
    path.write_bytes(data)
    os.chmod(path, mode)


def linux_archive_entries(prefix: pathlib.Path, *, include_cli: bool) -> list[tuple[str, pathlib.Path, bool]]:
    """Trogdor-owned paths only, directories before the files inside them."""
    rel_files = [
        "bin/trogdor-desktop",
        "share/applications/" + DESKTOP_NAME,
    ]
    if include_cli:
        rel_files.insert(1, "bin/trogdor")
    for size in ICON_SIZES:
        rel_files.append(f"share/icons/hicolor/{size}x{size}/apps/{ICON_NAME}")

    dir_names: list[str] = []
    seen: set[str] = set()
    for rel in rel_files:
        parent = str(pathlib.PurePosixPath(rel).parent)
        parts: list[str] = []
        for part in pathlib.PurePosixPath(parent).parts:
            parts.append(part)
            arc = "/".join(parts)
            if arc not in seen:
                seen.add(arc)
                dir_names.append(arc)

    entries = [(arc, prefix.joinpath(*arc.split("/")), True) for arc in dir_names]
    entries.extend((rel, prefix.joinpath(*rel.split("/")), False) for rel in rel_files)
    return entries


def write_release_archive(
    prefix: pathlib.Path,
    dest: pathlib.Path,
    version: str,
    *,
    include_cli: bool,
    repo_root: pathlib.Path | None = None,
) -> None:
    """Write a symlink-free USTAR gzip of the Trogdor prefix paths and install/uninstall scripts."""
    allowed = release_common.platform_archive_names(version, "linux", (".tar.gz",))
    release_common.require_archive_basename(dest.name, allowed)
    if not dest.name.endswith(".tar.gz"):
        raise RuntimeError("Archive path must end in .tar.gz")
    if release_common.is_link(prefix) or not prefix.is_dir():
        raise RuntimeError(f"Install prefix must be a real directory: {prefix}")
    release_common.reject_path_inside(dest, prefix, "archive", "install prefix")
    root = repo_root if repo_root is not None else _repo_root()
    scripts: list[tuple[str, pathlib.Path]] = []
    for arcname, rel_src in INSTALLER_SCRIPTS:
        script_path = root.joinpath(*rel_src.parts)
        release_common.assert_real_file(script_path)
        scripts.append((arcname, script_path))
    entries = linux_archive_entries(prefix, include_cli=include_cli)
    with release_common.ustar_gzip(dest) as writer:
        for arcname, script_path in scripts:
            writer.add_file(arcname, script_path, mode=0o755)
        for arcname, path, is_dir in entries:
            if is_dir:
                writer.add_dir(arcname, path)
            else:
                writer.add_file(arcname, path)


def install_bundle(
    repo_root: pathlib.Path,
    binary: pathlib.Path,
    prefix: pathlib.Path,
    cli: pathlib.Path | None,
    exec_path: str | None,
) -> pathlib.Path:
    icon_src = repo_root / "assets/brand/options/02-burninator-ink/icon-1024.png"
    if release_common.is_link(icon_src) or not icon_src.is_file():
        raise RuntimeError(f"Icon source must be a regular file: {icon_src}")
    width, height, rgba = decode_png_rgba(icon_src.read_bytes())
    if (width, height) != (1024, 1024):
        raise RuntimeError(f"Expected 1024x1024 source icon, got {width}x{height}")

    _ensure_real_dir(prefix)
    bin_dir = prefix / "bin"
    apps_dir = prefix / "share/applications"
    icons_root = prefix / "share/icons/hicolor"
    _ensure_real_dir(bin_dir)
    _ensure_real_dir(apps_dir)

    dst_bin = bin_dir / "trogdor-desktop"
    _place_executable(binary, dst_bin)
    if cli is not None:
        _place_executable(cli, bin_dir / "trogdor")

    for size in ICON_SIZES:
        icon_dir = icons_root / f"{size}x{size}/apps"
        _ensure_real_dir(icon_dir)
        scaled = downscale_pow2(1024, rgba, size)
        _write_regular_file(icon_dir / ICON_NAME, encode_png_rgba(size, size, scaled))

    exec_cmd = _format_desktop_exec(exec_path if exec_path is not None else str(dst_bin.resolve()))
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
    desktop_path = apps_dir / DESKTOP_NAME
    _write_regular_file(desktop_path, desktop_entry.encode("utf-8"))
    return desktop_path


def _prepare_release_args(args: argparse.Namespace, version: str) -> None:
    if args.checksums and not args.archive:
        raise RuntimeError("--checksums requires --archive.")
    if args.archive is not None:
        allowed = release_common.platform_archive_names(version, "linux", (".tar.gz",))
        release_common.require_archive_basename(args.archive.name, allowed)
    if args.checksums is not None and args.checksums.name != release_common.SUMS_NAME:
        raise RuntimeError(
            "Checksum path must be named SHA256SUMS (src/updater.rs SUMS_NAME)."
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Package or install Trogdor for Linux desktops.")
    parser.add_argument("--binary", type=pathlib.Path, required=True, help="Path to trogdor-desktop")
    parser.add_argument(
        "--cli",
        type=pathlib.Path,
        default=None,
        help="Optional trogdor CLI binary, installed as bin/trogdor and included in --archive",
    )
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
        help="Override Exec= in the .desktop file (default: absolute path of the installed binary). "
        "Pass a command name such as trogdor-desktop for a relocatable archive.",
    )
    parser.add_argument(
        "--archive",
        type=pathlib.Path,
        default=None,
        help="Updater tar.gz. Basename must be trogdor-<version>-linux-<arm64|x86_64>.tar.gz",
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
            release_common.reject_path_inside(args.archive, args.prefix, "archive", "install prefix")
        if args.checksums is not None:
            release_common.reject_path_inside(args.checksums, args.prefix, "checksums", "install prefix")
        desktop_path = install_bundle(repo_root, args.binary, args.prefix, args.cli, args.exec_path)
        if args.archive is not None:
            write_release_archive(
                args.prefix,
                args.archive,
                version,
                include_cli=args.cli is not None,
                repo_root=repo_root,
            )
        if args.checksums is not None:
            release_common.write_checksums([args.archive], args.checksums)
        print(f"Installed Linux bundle at {args.prefix.resolve()} ({desktop_path.name})")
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
