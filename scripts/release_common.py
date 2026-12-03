#!/usr/bin/env python3
"""Shared release-archive rules for the Linux and Windows bundlers.

Checksum lines match ``src/updater.rs`` (``SUMS_NAME``, ``safe_asset_name``,
``split_sums_line``): 64 hex digits, two spaces, then the asset basename.
``bundle-macos.py`` keeps its own copy of the same rules.
"""

from __future__ import annotations

import hashlib
import os
import pathlib
import re
import shutil
import subprocess
import tarfile
import zipfile
from contextlib import contextmanager
from typing import Iterator


SUMS_NAME = "SHA256SUMS"
UPDATER_MAX_ARCHIVE_BYTES = 128 * 1024 * 1024
UPDATER_MAX_ENTRY_BYTES = 256 * 1024 * 1024
UPDATER_MAX_UNCOMPRESSED_BYTES = 512 * 1024 * 1024
UPDATER_MAX_TAR_ENTRIES = 4096
UPDATER_MAX_PATH_COMPONENTS = 16
UPDATER_MAX_SUMS_BYTES = 256 * 1024
_FILE_ATTRIBUTE_REPARSE_POINT = 0x0400


def is_link(path: pathlib.Path) -> bool:
    """Return True for POSIX symlinks and Windows symlinks or NTFS junctions."""
    if path.is_symlink():
        return True
    is_junction = getattr(os.path, "isjunction", None)
    if callable(is_junction):
        try:
            if is_junction(path):
                return True
        except OSError:
            pass
    try:
        st = os.lstat(path)
    except OSError:
        return False
    file_attrs = getattr(st, "st_file_attributes", 0)
    return bool(file_attrs & _FILE_ATTRIBUTE_REPARSE_POINT)


def asset_name_ok(name: str) -> bool:
    """Same rules as ``safe_asset_name`` in src/updater.rs."""
    if not name or len(name) > 128:
        return False
    if name.startswith(".") or name.endswith(".") or ".." in name:
        return False
    return all(c.isascii() and (c.isalnum() or c in "._-") for c in name)


def require_asset_name(name: str, kind: str) -> None:
    if asset_name_ok(name):
        return
    raise RuntimeError(
        f"{kind} filename {name!r} is not a safe release asset name. "
        "Use ASCII letters, digits, '.', '_' and '-' only "
        "(no spaces, no '..', and do not start or end with '.')."
    )


def cargo_version(repo_root: pathlib.Path) -> str:
    cargo_toml = repo_root / "Cargo.toml"
    if cargo_toml.is_file() and not is_link(cargo_toml):
        text = cargo_toml.read_text(encoding="utf-8")
        match = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if match:
            return match.group(1)
    return "0.1.0"


def release_plan(repo_root: pathlib.Path, ref_type: str, ref_name: str, dry_run: bool) -> dict[str, str]:
    """Validate the version/tag before running expensive builds or using secrets."""
    version = cargo_version(repo_root)
    number = r"(?:0|[1-9][0-9]*)"
    match = re.fullmatch(rf"({number})\.({number})\.({number})(?:-rc\.([1-9][0-9]*))?", version)
    if not match or len(version) > 64 or any(int(n) > 2**64 - 1 for n in match.groups() if n):
        raise RuntimeError("Release version must be X.Y.Z or X.Y.Z-rc.N (N starts at 1).")
    lock = (repo_root / "Cargo.lock").read_text(encoding="utf-8")
    if not re.search(r'\[\[package\]\]\nname = "trogdor"\nversion = "' + re.escape(version) + r'"\n', lock):
        raise RuntimeError("Cargo.lock must match the Cargo.toml package version.")
    if ref_type == "tag":
        if ref_name != f"v{version}":
            raise RuntimeError("Release tag must exactly match Cargo.toml: v" + version)
    elif not dry_run:
        raise RuntimeError("Publishing requires a matching version tag. Use dry_run for branch builds.")
    prerelease = bool(match.group(4))
    if not dry_run and not prerelease:
        result = subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/main"], cwd=repo_root, capture_output=True)
        if result.returncode:
            raise RuntimeError("Stable releases must point to a commit on origin/main.")
    return {"version": version, "prerelease": str(prerelease).lower(), "dry_run": str(dry_run).lower()}


def validate_release_secrets(env: dict[str, str]) -> None:
    required = ("APPLE_DEVELOPER_ID", "APPLE_CERTIFICATE_P12", "APPLE_CERTIFICATE_PASSWORD")
    missing = [key for key in required if not env.get(key)]
    methods = (("APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER"),
               ("APPLE_NOTARY_APPLE_ID", "APPLE_NOTARY_PASSWORD", "APPLE_NOTARY_TEAM_ID"))
    for method in methods:
        if any(env.get(k) for k in method) and not all(env.get(k) for k in method):
            missing.extend(k for k in method if not env.get(k))
    if not any(all(env.get(k) for k in method) for method in methods):
        missing.append("one complete APPLE_NOTARY_* credential set")
    if missing:
        raise RuntimeError("Public RC/stable releases require signing secrets: " + ", ".join(missing) + ". Use dry_run=true to test packaging.")


def platform_archive_names(version: str, os_name: str, suffixes: tuple[str, ...]) -> tuple[str, ...]:
    names = tuple(
        f"trogdor-{version}-{os_name}-{arch}{suffix}"
        for arch in ("arm64", "x86_64")
        for suffix in suffixes
    )
    if any(not asset_name_ok(name) for name in names):
        raise RuntimeError(
            f"Cargo version {version!r} cannot form an updater asset name. "
            "src/updater.rs allows only ASCII letters, digits, '.', '_' and '-'."
        )
    return names


def workflow_publish_names(version: str) -> tuple[str, ...]:
    """Artifacts ``.github/workflows/release.yml`` may upload, in SHA256SUMS order.

    The ``.tar.gz`` names are ``platform_asset_name`` in ``src/updater.rs``.
    The Windows ``.zip`` is the download archive from ``bundle-windows.py``.
    macOS disk images use the ``Trogdor-<version>-macos-<arch>.dmg`` stem.
    The two ``macos-x86_64`` names are optional. ``write_publish_checksums``
    includes them only when both are present.
    """
    names = (
        f"trogdor-{version}-macos-arm64.tar.gz",
        f"Trogdor-{version}-macos-arm64.dmg",
        f"trogdor-{version}-macos-x86_64.tar.gz",
        f"Trogdor-{version}-macos-x86_64.dmg",
        f"trogdor-{version}-linux-x86_64.tar.gz",
        f"trogdor-{version}-windows-x86_64.zip",
        f"trogdor-{version}-windows-x86_64.tar.gz",
    )
    for name in names:
        require_asset_name(name, "Release artifact")
    return names


def _intel_macos_names(version: str) -> tuple[str, str]:
    return (
        f"trogdor-{version}-macos-x86_64.tar.gz",
        f"Trogdor-{version}-macos-x86_64.dmg",
    )


def write_publish_checksums(dist: pathlib.Path, repo_root: pathlib.Path) -> pathlib.Path:
    """Write unified ``SHA256SUMS`` for the release workflow and re-read it.

    ``dist`` must contain every required publish artifact. The Intel macOS
    ``.tar.gz`` and ``.dmg`` are included together when both exist. A previous
    ``SHA256SUMS`` in ``dist`` is replaced.
    """
    if is_link(dist) or not dist.is_dir():
        raise RuntimeError(f"Artifact directory must be a real directory: {dist}")
    version = cargo_version(repo_root)
    expected = workflow_publish_names(version)
    intel = _intel_macos_names(version)
    required = tuple(name for name in expected if name not in intel)
    found: list[str] = []
    for path in dist.iterdir():
        if path.name == SUMS_NAME:
            continue
        if is_link(path) or not path.is_file():
            raise RuntimeError(f"Release artifact must be a regular file: {path}")
        found.append(path.name)
    present_intel = [name for name in intel if name in found]
    if present_intel and len(present_intel) != len(intel):
        raise RuntimeError(
            "Intel macOS artifacts must be uploaded together. "
            f"Found: {', '.join(present_intel)}. Expected both: {', '.join(intel)}."
        )
    selected = tuple(name for name in expected if name not in intel or name in present_intel)
    missing = [name for name in required if name not in found]
    extra = sorted(name for name in found if name not in expected)
    if missing or extra:
        raise RuntimeError(
            "Release artifact set does not match workflow_publish_names. "
            f"Missing: {', '.join(missing) or '(none)'}. "
            f"Unexpected: {', '.join(extra) or '(none)'}."
        )
    dest = dist / SUMS_NAME
    write_checksums([dist / name for name in selected], dest)
    text = dest.read_text(encoding="ascii")
    lines = text.splitlines()
    if len(lines) != len(selected) or text.count("\n") != len(selected):
        raise RuntimeError("SHA256SUMS line count does not match the publish set.")
    for line, name in zip(lines, selected):
        if len(line) < 67 or line[64:66] != "  " or line[66:] != name:
            raise RuntimeError(
                "Checksum line is not 64 hex digits, two spaces, and the asset basename."
            )
        hexpart = line[:64]
        if any(char not in "0123456789abcdef" for char in hexpart):
            raise RuntimeError("Checksum digest is not lowercase hex.")
        if sha256_file(dist / name) != hexpart:
            raise RuntimeError(f"Checksum did not match for {name}.")
    return dest


def require_archive_basename(name: str, allowed: tuple[str, ...]) -> None:
    if name not in allowed:
        raise RuntimeError(
            "Archive filename must match the release asset name "
            "(src/updater.rs platform_asset_name, plus the Windows .zip download name). "
            f"Expected one of: {', '.join(allowed)}. Got {name}."
        )


def reject_symlink_chain(path: pathlib.Path, stop_at: pathlib.Path | None = None) -> None:
    """Refuse if ``path`` or any existing parent (up to ``stop_at``) is a symlink.

    macOS ``/tmp``, ``/var``, and ``/etc`` are skipped: they are symlinks into
    ``/private`` and ``tempfile`` lives under them.
    """
    cur = path
    checked: list[pathlib.Path] = []
    while True:
        checked.append(cur)
        if stop_at is not None and cur == stop_at:
            break
        if cur.parent == cur:
            break
        cur = cur.parent

    for candidate in reversed(checked):
        if str(candidate) in ("/tmp", "/var", "/etc"):
            continue
        if is_link(candidate):
            raise RuntimeError(f"Refusing to follow symbolic link at {candidate}")


def reject_path_inside(child: pathlib.Path, parent: pathlib.Path, purpose: str, container: str) -> None:
    try:
        child.resolve().relative_to(parent.resolve())
    except ValueError:
        return
    raise RuntimeError(f"Refusing to write the {purpose} inside the {container}: {child}")


def tar_component_ok(text: str) -> bool:
    if not text or len(text) > 255 or text in (".", ".."):
        return False
    return all(32 <= ord(char) <= 126 and char not in "\\:" for char in text)


def check_arcname(arcname: str) -> None:
    parts = arcname.split("/")
    if (
        not arcname
        or arcname.startswith("/")
        or "\\" in arcname
        or not parts
        or len(parts) > UPDATER_MAX_PATH_COMPONENTS
        or any(not tar_component_ok(part) for part in parts)
    ):
        raise RuntimeError(f"Release archive path is not allowed: {arcname}")


def _reserve(count: int, uncompressed: int, size: int) -> tuple[int, int]:
    count += 1
    if count > UPDATER_MAX_TAR_ENTRIES:
        raise RuntimeError("Release archive has too many entries.")
    uncompressed += size
    if uncompressed > UPDATER_MAX_UNCOMPRESSED_BYTES:
        raise RuntimeError("Release archive is too large to unpack.")
    return count, uncompressed


def assert_real_dir(path: pathlib.Path) -> None:
    if is_link(path):
        raise RuntimeError(f"Refusing to follow symbolic link at {path}")
    if not path.is_dir():
        raise RuntimeError(f"Expected real directory at {path}")


def assert_real_file(path: pathlib.Path) -> int:
    if is_link(path):
        raise RuntimeError(f"Refusing to follow symbolic link at {path}")
    if not path.is_file():
        raise RuntimeError(f"Refusing to archive special file {path}")
    size = path.stat().st_size
    if size > UPDATER_MAX_ENTRY_BYTES:
        raise RuntimeError(f"Release archive entry is too large: {path}")
    return size


class TarArchiveWriter:
    def __init__(self, tar: tarfile.TarFile) -> None:
        self._tar = tar
        self._count = 0
        self._uncompressed = 0
        self._seen: set[str] = set()

    def add_dir(self, arcname: str, path: pathlib.Path) -> None:
        self._claim(arcname, 0)
        assert_real_dir(path)
        info = tarfile.TarInfo(arcname)
        info.type = tarfile.DIRTYPE
        info.mode = 0o755
        info.size = 0
        self._stamp(info)
        self._tar.addfile(info)

    def add_file(self, arcname: str, path: pathlib.Path, *, mode: int | None = None) -> None:
        size = assert_real_file(path)
        self._claim(arcname, size)
        info = tarfile.TarInfo(arcname)
        info.type = tarfile.REGTYPE
        if mode is None:
            info.mode = 0o755 if (path.stat().st_mode & 0o111) else 0o644
        else:
            info.mode = mode
        info.size = size
        self._stamp(info)
        with path.open("rb") as handle:
            self._tar.addfile(info, handle)

    def _claim(self, arcname: str, size: int) -> None:
        check_arcname(arcname)
        if arcname in self._seen:
            raise RuntimeError(f"Release archive contains a duplicate path: {arcname}")
        self._seen.add(arcname)
        self._count, self._uncompressed = _reserve(self._count, self._uncompressed, size)

    @staticmethod
    def _stamp(info: tarfile.TarInfo) -> None:
        info.uid = 0
        info.gid = 0
        info.uname = ""
        info.gname = ""
        info.mtime = 0


class ZipArchiveWriter:
    def __init__(self, archive: zipfile.ZipFile) -> None:
        self._archive = archive
        self._count = 0
        self._uncompressed = 0
        self._seen: set[str] = set()

    def add_file(self, arcname: str, path: pathlib.Path) -> None:
        size = assert_real_file(path)
        check_arcname(arcname)
        if arcname in self._seen:
            raise RuntimeError(f"Release archive contains a duplicate path: {arcname}")
        self._seen.add(arcname)
        self._count, self._uncompressed = _reserve(self._count, self._uncompressed, size)
        mode = 0o755 if (path.stat().st_mode & 0o111) else 0o644
        info = zipfile.ZipInfo(filename=arcname, date_time=(1980, 1, 1, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.create_system = 3
        info.external_attr = (mode & 0o777) << 16
        with path.open("rb") as src, self._archive.open(info, "w") as dst:
            shutil.copyfileobj(src, dst, length=1024 * 1024)


def _staging_path(dest: pathlib.Path) -> pathlib.Path:
    reject_symlink_chain(dest)
    if is_link(dest) or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if is_link(dest.parent) or not dest.parent.is_dir():
        raise RuntimeError(f"Expected real directory at {dest.parent}")
    tmp = dest.parent / f".{dest.name}.partial.{os.getpid()}"
    if tmp.exists() or is_link(tmp):
        raise RuntimeError(f"Unexpected staging path {tmp}")
    return tmp


def _finish_staged(tmp: pathlib.Path, dest: pathlib.Path) -> None:
    if tmp.stat().st_size > UPDATER_MAX_ARCHIVE_BYTES:
        raise RuntimeError(
            "Release archive is "
            f"{tmp.stat().st_size} bytes; the updater accepts at most "
            f"{UPDATER_MAX_ARCHIVE_BYTES}."
        )
    os.chmod(tmp, 0o644)
    os.replace(tmp, dest)


def _discard_staged(tmp: pathlib.Path) -> None:
    if tmp.exists() and not is_link(tmp):
        tmp.unlink()


@contextmanager
def ustar_gzip(dest: pathlib.Path) -> Iterator[TarArchiveWriter]:
    tmp = _staging_path(dest)
    try:
        with tarfile.open(str(tmp), "w:gz", format=tarfile.USTAR_FORMAT) as tar:
            writer = TarArchiveWriter(tar)
            yield writer
            if not writer._seen:
                raise RuntimeError("Release archive is empty.")
        _finish_staged(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise


@contextmanager
def zip_archive(dest: pathlib.Path) -> Iterator[ZipArchiveWriter]:
    tmp = _staging_path(dest)
    try:
        with zipfile.ZipFile(tmp, "w") as archive:
            writer = ZipArchiveWriter(archive)
            yield writer
            if not writer._seen:
                raise RuntimeError("Release archive is empty.")
        _finish_staged(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise


def sha256_file(path: pathlib.Path) -> str:
    if is_link(path) or not path.is_file():
        raise RuntimeError(f"Refusing to hash non-regular file {path}")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_checksums(artifacts: list[pathlib.Path], dest: pathlib.Path) -> None:
    """Write GNU-style lines: 64 hex digits, two spaces, asset basename."""
    if not artifacts:
        raise RuntimeError("--checksums requires --archive.")
    if dest.name != SUMS_NAME:
        raise RuntimeError(
            "Checksum path must be named SHA256SUMS (src/updater.rs SUMS_NAME)."
        )
    require_asset_name(dest.name, "Checksum")
    reject_symlink_chain(dest)
    if is_link(dest) or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    lines: list[str] = []
    seen: set[str] = set()
    for artifact in artifacts:
        if is_link(artifact) or not artifact.is_file():
            raise RuntimeError(f"Refusing to checksum non-regular file {artifact}")
        if dest.exists() and dest.resolve() == artifact.resolve():
            raise RuntimeError("Refusing to overwrite a release artifact with SHA256SUMS.")
        require_asset_name(artifact.name, "Checksum entry")
        if artifact.name in seen:
            raise RuntimeError(f"Checksum file would repeat {artifact.name}.")
        seen.add(artifact.name)
        lines.append(f"{sha256_file(artifact)}  {artifact.name}\n")
    payload = "".join(lines).encode("ascii")
    if len(payload) > UPDATER_MAX_SUMS_BYTES:
        raise RuntimeError("Checksum file is too large.")
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.parent / f".{dest.name}.partial.{os.getpid()}"
    if tmp.exists() or is_link(tmp):
        raise RuntimeError(f"Unexpected staging path {tmp}")
    try:
        fd = os.open(str(tmp), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o644)
        with os.fdopen(fd, "wb") as handle:
            handle.write(payload)
        os.replace(tmp, dest)
    except Exception:
        _discard_staged(tmp)
        raise
