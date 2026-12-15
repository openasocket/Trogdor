#!/usr/bin/env python3
"""Build, sign, and optionally install the Trogdor macOS `.app` bundle (desktop + CLI).

Usage:
  bundle-macos.py --binary target/release/trogdor-desktop --output .local/Trogdor.app [--cli target/release/trogdor] [--sign -] [--install]
  bundle-macos.py --binary ... --output ... --render   # accessory app for invisible capture tests
  bundle-macos.py --binary ... --cli ... --output Trogdor.app --sign "Developer ID Application: ..." \\
      --archive trogdor-<ver>-macos-<arm64|x86_64>.tar.gz --dmg Trogdor-<ver>-macos-<arch>.dmg \\
      --checksums SHA256SUMS [--notarize]
"""

from __future__ import annotations

import argparse
import hashlib
import os
import pathlib
import plistlib
import re
import secrets
import shutil
import sqlite3
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
try:
    import tomllib  # Python 3.11+ stdlib
except ModuleNotFoundError:  # pragma: no cover - Xcode /usr/bin/python3 3.9 fallback
    try:
        import tomli as tomllib  # type: ignore[no-redef]
    except ModuleNotFoundError:
        tomllib = None  # type: ignore[assignment]
import urllib.parse


def reject_symlink_chain(path: pathlib.Path, stop_at: pathlib.Path | None = None) -> None:
    """Refuse if `path` or any existing parent (up to `stop_at`, ignoring macOS /tmp /var /etc aliases) is a symlink."""
    cur = path
    checked: list[pathlib.Path] = []
    while True:
        checked.append(cur)
        if stop_at is not None and cur == stop_at:
            break
        if cur.parent == cur:
            break
        cur = cur.parent

    for p in reversed(checked):
        if str(p) in ("/tmp", "/var", "/etc"):
            continue
        if p.is_symlink():
            raise RuntimeError(f"Refusing to follow symbolic link at {p}")


def ensure_private_dir(path: pathlib.Path, mode: int = 0o700, stop_at: pathlib.Path | None = None) -> None:
    reject_symlink_chain(path, stop_at=stop_at)
    path.mkdir(parents=True, exist_ok=True)
    if path.is_symlink() or not path.is_dir():
        raise RuntimeError(f"Expected real directory at {path}")
    os.chmod(path, mode)


def cargo_version(repo_root: pathlib.Path) -> str:
    cargo_toml = repo_root / "Cargo.toml"
    if cargo_toml.is_symlink() or not cargo_toml.is_file():
        raise RuntimeError(f"Cargo.toml must be a regular non-symlink file: {cargo_toml}")
    try:
        raw_text = cargo_toml.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise RuntimeError(f"Could not read Cargo.toml at {cargo_toml}") from exc
    if tomllib is not None:
        try:
            doc = tomllib.loads(raw_text)
        except Exception as exc:
            raise RuntimeError(f"Could not parse Cargo.toml at {cargo_toml}") from exc
        package = doc.get("package")
        if not isinstance(package, dict):
            raise RuntimeError("Cargo.toml is missing a [package] table.")
        version = package.get("version")
        if not isinstance(version, str) or not version or version.strip() != version:
            raise RuntimeError("Cargo.toml [package].version must be a non-empty string.")
        return version
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
    import release_common as _rc

    try:
        return _rc._parse_cargo_package_version_fallback(raw_text)
    except ValueError as exc:
        raise RuntimeError(str(exc)) from exc


def _open_atomic_staging_file(
    dest: pathlib.Path,
    *,
    mode: int = 0o600,
    read_write: bool = False,
) -> tuple[int, pathlib.Path]:
    reject_symlink_chain(dest)
    if dest.is_symlink() or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.parent.is_symlink() or not dest.parent.is_dir():
        raise RuntimeError(f"Expected real directory at {dest.parent}")
    access = os.O_RDWR if read_write else os.O_WRONLY
    flags = os.O_CREAT | os.O_EXCL | access | getattr(os, "O_NOFOLLOW", 0)
    for _ in range(8):
        tmp = dest.parent / f".{dest.name}.partial.{secrets.token_hex(16)}"
        try:
            fd = os.open(str(tmp), flags, mode)
            return fd, tmp
        except FileExistsError:
            continue
    raise RuntimeError(f"Could not allocate atomic staging file in {dest.parent}")


def _make_private_staging_dir(parent: pathlib.Path, prefix: str) -> pathlib.Path:
    parent.mkdir(parents=True, exist_ok=True)
    if parent.is_symlink() or not parent.is_dir():
        raise RuntimeError(f"Expected real directory at {parent}")
    raw = tempfile.mkdtemp(dir=str(parent), prefix=prefix)
    stage = pathlib.Path(raw)
    if stage.is_symlink() or not stage.is_dir():
        raise RuntimeError(f"Unexpected staging directory at {stage}")
    os.chmod(stage, 0o700)
    return stage


SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
ENTITLEMENTS_PLIST = SCRIPT_DIR / "entitlements-macos.plist"
# Match src/updater.rs: SUMS_NAME, platform_asset_name, safe_asset_name, extract limits.
EXPECTED_BUNDLE_ID = "dev.trogdor.desktop"
SUMS_NAME = "SHA256SUMS"
UPDATER_MAX_ARCHIVE_BYTES = 128 * 1024 * 1024
UPDATER_MAX_ENTRY_BYTES = 256 * 1024 * 1024
UPDATER_MAX_UNCOMPRESSED_BYTES = 512 * 1024 * 1024
UPDATER_MAX_TAR_ENTRIES = 4096
UPDATER_MAX_PATH_COMPONENTS = 16
NOTARY_API_ENV = ("APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER")
NOTARY_APPLE_ENV = ("APPLE_NOTARY_APPLE_ID", "APPLE_NOTARY_PASSWORD", "APPLE_NOTARY_TEAM_ID")


def asset_name_ok(name: str) -> bool:
    """Same rules as `safe_asset_name` in src/updater.rs."""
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


def archive_basenames(version: str) -> tuple[str, str]:
    names = (
        f"trogdor-{version}-macos-arm64.tar.gz",
        f"trogdor-{version}-macos-x86_64.tar.gz",
    )
    if any(not asset_name_ok(name) for name in names):
        raise RuntimeError(
            f"Cargo version {version!r} cannot form an updater asset name. "
            "src/updater.rs allows only ASCII letters, digits, '.', '_' and '-'."
        )
    return names


def require_archive_basename(name: str, version: str) -> None:
    allowed = archive_basenames(version)
    if name not in allowed:
        raise RuntimeError(
            "Archive filename must match the in-app updater asset name "
            "(src/updater.rs platform_asset_name). "
            f"Expected one of: {', '.join(allowed)}. Got {name}."
        )


def _env_present(name: str) -> bool:
    return bool(os.environ.get(name, "").strip())


def notary_auth_args() -> list[str]:
    """Build notarytool auth args. The app-specific password stays in the environment."""
    if all(_env_present(name) for name in NOTARY_API_ENV):
        key = pathlib.Path(os.environ["APPLE_NOTARY_KEY"].strip()).expanduser()
        if key.is_symlink() or not key.is_file():
            raise RuntimeError(
                "APPLE_NOTARY_KEY must be a regular file (not a symbolic link): "
                f"{key}"
            )
        return [
            "--key",
            str(key),
            "--key-id",
            os.environ["APPLE_NOTARY_KEY_ID"].strip(),
            "--issuer",
            os.environ["APPLE_NOTARY_ISSUER"].strip(),
        ]
    if all(_env_present(name) for name in NOTARY_APPLE_ENV):
        return [
            "--apple-id",
            os.environ["APPLE_NOTARY_APPLE_ID"].strip(),
            "--team-id",
            os.environ["APPLE_NOTARY_TEAM_ID"].strip(),
            "--password",
            "@env:APPLE_NOTARY_PASSWORD",
        ]
    api_missing = [name for name in NOTARY_API_ENV if not _env_present(name)]
    apple_missing = [name for name in NOTARY_APPLE_ENV if not _env_present(name)]
    raise RuntimeError(
        "Notarization credentials are missing. Set either "
        + ", ".join(NOTARY_API_ENV)
        + " (App Store Connect API key) or "
        + ", ".join(NOTARY_APPLE_ENV)
        + " (Apple ID app-specific password). "
        f"API key set is missing: {', '.join(api_missing)}. "
        f"Apple ID set is missing: {', '.join(apple_missing)}."
    )


def codesign_command(target: pathlib.Path, identity: str) -> list[str]:
    """Ad-hoc '-' stays a plain codesign. Any other identity gets Hardened Runtime."""
    cmd = ["codesign", "--force", "--sign", identity]
    if identity != "-":
        if ENTITLEMENTS_PLIST.is_symlink() or not ENTITLEMENTS_PLIST.is_file():
            raise RuntimeError(f"Entitlements plist is missing: {ENTITLEMENTS_PLIST}")
        cmd.extend(
            [
                "--options",
                "runtime",
                "--timestamp",
                "--entitlements",
                str(ENTITLEMENTS_PLIST),
            ]
        )
    cmd.append(str(target))
    return cmd


def run_command(cmd: list[str]) -> None:
    try:
        proc = subprocess.run(cmd, check=False, capture_output=True, text=True)
    except FileNotFoundError as exc:
        raise RuntimeError(f"Command not found: {cmd[0]}") from exc
    if proc.returncode != 0:
        detail = "\n".join(
            part.strip() for part in (proc.stderr, proc.stdout) if part and part.strip()
        )
        if len(detail) > 2000:
            detail = detail[-2000:]
        rendered = " ".join(cmd)
        message = f"{rendered} failed ({proc.returncode})."
        if detail:
            message = f"{message} {detail}"
        raise RuntimeError(message)


def reject_bundle_symlinks(bundle: pathlib.Path) -> None:
    if bundle.is_symlink():
        raise RuntimeError(f"Refusing to follow symbolic link at {bundle}")
    for root_str, dirnames, filenames in os.walk(bundle, followlinks=False):
        root = pathlib.Path(root_str)
        for name in list(dirnames) + list(filenames):
            path = root / name
            if path.is_symlink():
                raise RuntimeError(f"Refusing to follow symbolic link at {path}")


def assert_release_bundle(bundle: pathlib.Path) -> None:
    if bundle.is_symlink() or not bundle.is_dir():
        raise RuntimeError(f"Release bundle must be a real directory: {bundle}")
    if bundle.name != "Trogdor.app":
        raise RuntimeError(
            "Release artifacts require the bundle directory to be named Trogdor.app."
        )
    plist_path = bundle / "Contents" / "Info.plist"
    desktop = bundle / "Contents" / "MacOS" / "trogdor-desktop"
    if plist_path.is_symlink() or not plist_path.is_file():
        raise RuntimeError("Release bundle is missing Contents/Info.plist.")
    if desktop.is_symlink() or not desktop.is_file():
        raise RuntimeError("Release bundle is missing Contents/MacOS/trogdor-desktop.")
    info = plistlib.loads(plist_path.read_bytes())
    if info.get("CFBundleIdentifier") != EXPECTED_BUNDLE_ID:
        raise RuntimeError(
            "Release bundle identifier must be dev.trogdor.desktop "
            "(src/updater.rs EXPECTED_BUNDLE_ID)."
        )
    if info.get("CFBundleExecutable") != "trogdor-desktop":
        raise RuntimeError("Release bundle executable must be trogdor-desktop.")


def _tar_component_ok(text: str) -> bool:
    if not text or len(text) > 255 or text in (".", ".."):
        return False
    return all(32 <= ord(char) <= 126 and char not in "\\:" for char in text)


def _check_archive_arcname(arcname: str) -> None:
    parts = arcname.split("/")
    if (
        not parts
        or len(parts) > UPDATER_MAX_PATH_COMPONENTS
        or parts[0] != "Trogdor.app"
        or any(not _tar_component_ok(part) for part in parts)
    ):
        raise RuntimeError(f"Release archive path is not allowed: {arcname}")
    for index, part in enumerate(parts):
        if part.endswith(".app") and not (index == 0 and part == "Trogdor.app"):
            raise RuntimeError(f"Release archive contains an unexpected app bundle: {arcname}")


def _reject_path_inside(child: pathlib.Path, parent: pathlib.Path, purpose: str) -> None:
    try:
        child.resolve().relative_to(parent.resolve())
    except ValueError:
        return
    raise RuntimeError(f"Refusing to write the {purpose} inside the bundle: {child}")


def _add_ustar_member(tar: tarfile.TarFile, arcname: str, path: pathlib.Path, is_dir: bool) -> None:
    info = tarfile.TarInfo(arcname)
    info.uid = 0
    info.gid = 0
    info.uname = ""
    info.gname = ""
    info.mtime = 0
    if is_dir:
        info.type = tarfile.DIRTYPE
        info.mode = 0o755
        info.size = 0
        tar.addfile(info)
        return
    st = path.stat()
    info.type = tarfile.REGTYPE
    info.mode = 0o755 if (st.st_mode & 0o111) else 0o644
    info.size = st.st_size
    with path.open("rb") as handle:
        tar.addfile(info, handle)


def write_release_archive(bundle: pathlib.Path, dest: pathlib.Path, version: str) -> None:
    """Write a symlink-free USTAR gzip the updater can extract as Trogdor.app."""
    assert_release_bundle(bundle)
    reject_bundle_symlinks(bundle)
    if not dest.name.endswith(".tar.gz"):
        raise RuntimeError("Archive path must end in .tar.gz")
    require_archive_basename(dest.name, version)
    reject_symlink_chain(dest)
    _reject_path_inside(dest, bundle, "archive")
    if dest.exists() and (dest.is_symlink() or not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")

    if bundle.is_symlink():
        raise RuntimeError(f"Refusing to follow symbolic link at {bundle}")
    entries: list[tuple[str, pathlib.Path, bool]] = [("Trogdor.app", bundle, True)]
    uncompressed = 0
    for root_str, dirnames, filenames in os.walk(bundle, followlinks=False):
        root = pathlib.Path(root_str)
        if root.is_symlink():
            raise RuntimeError(f"Refusing to follow symbolic link at {root}")
        dirnames.sort()
        filenames.sort()
        kept_dirs: list[str] = []
        for dirname in dirnames:
            path = root / dirname
            if path.is_symlink():
                raise RuntimeError(f"Refusing to follow symbolic link at {path}")
            if not path.is_dir():
                raise RuntimeError(f"Refusing to archive special file {path}")
            kept_dirs.append(dirname)
        dirnames[:] = kept_dirs
        rel_root = pathlib.Path("Trogdor.app") / root.relative_to(bundle)
        for dirname in kept_dirs:
            arcname = (rel_root / dirname).as_posix()
            _check_archive_arcname(arcname)
            entries.append((arcname, root / dirname, True))
        for filename in filenames:
            path = root / filename
            if path.is_symlink():
                raise RuntimeError(f"Refusing to follow symbolic link at {path}")
            if not path.is_file():
                raise RuntimeError(f"Refusing to archive special file {path}")
            size = path.stat().st_size
            if size > UPDATER_MAX_ENTRY_BYTES:
                raise RuntimeError(f"Release archive entry is too large: {path}")
            uncompressed += size
            if uncompressed > UPDATER_MAX_UNCOMPRESSED_BYTES:
                raise RuntimeError("Release archive is too large to unpack.")
            arcname = (rel_root / filename).as_posix()
            _check_archive_arcname(arcname)
            entries.append((arcname, path, False))
    if len(entries) > UPDATER_MAX_TAR_ENTRIES:
        raise RuntimeError("Release archive has too many entries.")

    fd, tmp = _open_atomic_staging_file(dest, mode=0o600)
    try:
        with os.fdopen(fd, "wb") as raw_handle:
            with tarfile.open(fileobj=raw_handle, mode="w:gz", format=tarfile.USTAR_FORMAT) as tar:
                for arcname, path, is_dir in entries:
                    _add_ustar_member(tar, arcname, path, is_dir)
        if tmp.is_symlink() or not tmp.is_file():
            raise RuntimeError(f"Unexpected staging path {tmp}")
        if tmp.stat().st_size > UPDATER_MAX_ARCHIVE_BYTES:
            raise RuntimeError(
                "Release archive is "
                f"{tmp.stat().st_size} bytes; the updater accepts at most "
                f"{UPDATER_MAX_ARCHIVE_BYTES}."
            )
        os.chmod(tmp, 0o644)
        os.replace(tmp, dest)
    except Exception:
        if tmp.exists() and not tmp.is_symlink():
            tmp.unlink()
        raise


def write_dmg(bundle: pathlib.Path, dest: pathlib.Path) -> None:
    assert_release_bundle(bundle)
    reject_bundle_symlinks(bundle)
    if dest.suffix != ".dmg":
        raise RuntimeError("Disk image path must end in .dmg")
    require_asset_name(dest.name, "Disk image")
    reject_symlink_chain(dest)
    _reject_path_inside(dest, bundle, "disk image")
    if dest.is_symlink() or (dest.exists() and not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.parent.is_symlink() or not dest.parent.is_dir():
        raise RuntimeError(f"Expected real directory at {dest.parent}")
    with tempfile.TemporaryDirectory(
        dir=str(dest.parent),
        prefix=f".{dest.name}.dmg-stage.",
    ) as tmp:
        tmp_dir = pathlib.Path(tmp)
        if tmp_dir.is_symlink() or not tmp_dir.is_dir():
            raise RuntimeError(f"Unexpected DMG staging directory at {tmp_dir}")
        os.chmod(tmp_dir, 0o700)
        stage = tmp_dir / "stage"
        stage.mkdir(mode=0o700)
        tmp_dmg = tmp_dir / f".{dest.name}.partial.{secrets.token_hex(8)}.dmg"
        run_command(["ditto", str(bundle), str(stage / "Trogdor.app")])
        os.symlink("/Applications", stage / "Applications")
        run_command(
            [
                "hdiutil",
                "create",
                "-volname",
                "Trogdor",
                "-srcfolder",
                str(stage),
                "-ov",
                "-format",
                "UDZO",
                str(tmp_dmg),
            ]
        )
        if tmp_dmg.is_symlink() or not tmp_dmg.is_file():
            raise RuntimeError(f"Unexpected DMG output at {tmp_dmg}")
        os.chmod(tmp_dmg, 0o644)
        os.replace(tmp_dmg, dest)


def sha256_file(path: pathlib.Path) -> str:
    if path.is_symlink() or not path.is_file():
        raise RuntimeError(f"Refusing to hash non-regular file {path}")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_checksums(artifacts: list[pathlib.Path], dest: pathlib.Path) -> None:
    """Write GNU-style lines: 64 hex digits, two spaces, asset basename."""
    if not artifacts:
        raise RuntimeError("--checksums requires --archive or --dmg.")
    if dest.name != SUMS_NAME:
        raise RuntimeError(
            "Checksum path must be named SHA256SUMS "
            "(src/updater.rs SUMS_NAME)."
        )
    require_asset_name(dest.name, "Checksum")
    reject_symlink_chain(dest)
    if dest.exists() and (dest.is_symlink() or not dest.is_file()):
        raise RuntimeError(f"Refusing to overwrite non-file at {dest}")
    lines: list[str] = []
    seen: set[str] = set()
    for artifact in artifacts:
        if artifact.is_symlink() or not artifact.is_file():
            raise RuntimeError(f"Refusing to checksum non-regular file {artifact}")
        if dest.exists() and dest.resolve() == artifact.resolve():
            raise RuntimeError("Refusing to overwrite a release artifact with SHA256SUMS.")
        require_asset_name(artifact.name, "Checksum entry")
        if artifact.name in seen:
            raise RuntimeError(f"Checksum file would repeat {artifact.name}.")
        seen.add(artifact.name)
        lines.append(f"{sha256_file(artifact)}  {artifact.name}\n")
    payload = "".join(lines).encode("ascii")
    if len(payload) > 256 * 1024:
        raise RuntimeError("Checksum file is too large.")
    fd, tmp = _open_atomic_staging_file(dest, mode=0o600)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(payload)
        os.chmod(tmp, 0o644)
        os.replace(tmp, dest)
    except Exception:
        if tmp.exists() and not tmp.is_symlink():
            tmp.unlink()
        raise


def notarize_app(bundle: pathlib.Path) -> None:
    """Notarize the app via a zip, then staple the ticket onto Trogdor.app."""
    assert_release_bundle(bundle)
    reject_bundle_symlinks(bundle)
    auth = notary_auth_args()
    with tempfile.TemporaryDirectory(prefix="trogdor-notary-") as tmp:
        zip_path = pathlib.Path(tmp) / "Trogdor.zip"
        run_command(["ditto", "-c", "-k", "--keepParent", str(bundle), str(zip_path)])
        run_command(["xcrun", "notarytool", "submit", str(zip_path), "--wait", *auth])
    run_command(["xcrun", "stapler", "staple", str(bundle)])


def notarize_dmg(dmg: pathlib.Path) -> None:
    if dmg.is_symlink() or not dmg.is_file():
        raise RuntimeError(f"Disk image must be a regular file before notarization: {dmg}")
    auth = notary_auth_args()
    run_command(["xcrun", "notarytool", "submit", str(dmg), "--wait", *auth])
    run_command(["xcrun", "stapler", "staple", str(dmg)])


def _atomic_replace_dir(stage: pathlib.Path, dest: pathlib.Path) -> None:
    """Atomically replace directory `dest` with `stage`, rolling back on failure."""
    if dest.is_symlink():
        raise RuntimeError(f"Refusing to overwrite symbolic link at {dest}")
    if dest.exists() and not dest.is_dir():
        raise RuntimeError(f"Refusing to overwrite non-directory at {dest}")

    backup_root = _make_private_staging_dir(dest.parent, f".{dest.name}.old.")
    backup = backup_root / dest.name
    moved_old = False
    try:
        if dest.exists():
            os.replace(dest, backup)
            moved_old = True
        os.replace(stage, dest)
    except Exception:
        if moved_old and backup.exists() and not dest.exists():
            os.replace(backup, dest)
        if stage.exists():
            shutil.rmtree(stage, ignore_errors=True)
        shutil.rmtree(backup_root, ignore_errors=True)
        raise
    else:
        shutil.rmtree(backup_root, ignore_errors=True)


def build_bundle(
    repo_root: pathlib.Path,
    binary: pathlib.Path,
    output: pathlib.Path,
    cli: pathlib.Path | None,
    render: bool,
) -> pathlib.Path:
    if not binary.is_file() or binary.is_symlink():
        raise RuntimeError(f"Desktop binary must be a regular file: {binary}")
    if cli is not None and (not cli.is_file() or cli.is_symlink()):
        raise RuntimeError(f"CLI binary must be a regular file: {cli}")

    reject_symlink_chain(output)
    if output.exists() and not output.is_dir():
        raise RuntimeError(f"Output path exists and is not a directory: {output}")

    stage = _make_private_staging_dir(output.parent, f".{output.name}.stage.")

    try:
        contents = stage / "Contents"
        macos_dir = contents / "MacOS"
        res_dir = contents / "Resources"
        macos_dir.mkdir(parents=True, exist_ok=False)
        res_dir.mkdir(parents=True, exist_ok=False)

        desktop_dst = macos_dir / "trogdor-desktop"
        shutil.copy2(binary, desktop_dst)
        os.chmod(desktop_dst, 0o755)

        if cli is not None:
            cli_dst = macos_dir / "trogdor"
            shutil.copy2(cli, cli_dst)
            os.chmod(cli_dst, 0o755)

        icon = (repo_root / "assets/brand/options/02-burninator-ink/icon-1024.png").read_bytes()
        chunk = b"ic10" + struct.pack(">I", len(icon) + 8) + icon
        (res_dir / "Trogdor.icns").write_bytes(b"icns" + struct.pack(">I", len(chunk) + 8) + chunk)

        version = cargo_version(repo_root)
        # Apple's marketing version accepts only three numeric components.
        # Keep the complete SemVer separately; the updater uses the binary's
        # compiled Cargo version, including rc.N, for comparison.
        short_version = version.split("-", 1)[0].split("+", 1)[0]
        build_number = os.environ.get("GITHUB_RUN_NUMBER", "1")
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", short_version) or not re.fullmatch(r"[1-9][0-9]*", build_number):
            raise RuntimeError("macOS requires a numeric X.Y.Z version and a positive build number.")
        info = {
            "CFBundleIdentifier": "dev.trogdor.render" if render else "dev.trogdor.desktop",
            "CFBundleName": "Trogdor Render" if render else "Trogdor",
            "CFBundleDisplayName": "Trogdor",
            "CFBundleExecutable": "trogdor-desktop",
            "CFBundleIconFile": "Trogdor.icns",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": short_version,
            "CFBundleVersion": build_number,
            "TrogdorVersion": version,
            "NSHighResolutionCapable": True,
            "LSUIElement": render,
        }
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        _atomic_replace_dir(stage, output)
    except Exception:
        if stage.exists():
            shutil.rmtree(stage, ignore_errors=True)
        raise

    return output.resolve()


def sign_bundle(bundle: pathlib.Path, identity: str) -> None:
    """Code-sign inner binaries first, then outer `.app`, then verify strictly.

    `--sign -` stays ad-hoc. Any other identity is treated as Developer ID and
    gets Hardened Runtime, a secure timestamp, and the entitlements plist.
    """
    if bundle.is_symlink() or not bundle.is_dir():
        raise RuntimeError(f"Refusing to sign non-directory at {bundle}")
    macos_dir = bundle / "Contents" / "MacOS"
    for name in ("trogdor", "trogdor-desktop"):
        target = macos_dir / name
        if target.is_symlink():
            raise RuntimeError(f"Refusing to follow symbolic link at {target}")
        if not target.exists():
            continue
        if not target.is_file():
            raise RuntimeError(f"Refusing to sign non-regular file at {target}")
        run_command(codesign_command(target, identity))
    run_command(codesign_command(bundle, identity))
    run_command(["codesign", "--verify", "--deep", "--strict", str(bundle)])


def _is_demo_db(conn: sqlite3.Connection) -> bool:
    """Match both `Store::mark_demo()` ('true') and numeric ('1') demo markers."""
    try:
        cur = conn.execute("SELECT value FROM metadata WHERE name = 'demo'")
        row = cur.fetchone()
        return row is not None and str(row[0]).strip().lower() in ("1", "true")
    except sqlite3.DatabaseError:
        return False


def _copy_real_dir_tree(src: pathlib.Path, dst: pathlib.Path) -> None:
    """Copy a directory tree strictly refusing symlinks, creating private 0o700 dirs and 0o600/0o700 files."""
    if src.is_symlink() or not src.is_dir():
        return
    ensure_private_dir(dst, 0o700)
    for root_str, dirnames, filenames in os.walk(src, followlinks=False):
        root_path = pathlib.Path(root_str)
        rel = root_path.relative_to(src)
        target_root = dst / rel
        ensure_private_dir(target_root, 0o700)
        kept_dirs: list[str] = []
        for d in dirnames:
            dp = root_path / d
            if dp.is_symlink():
                continue
            kept_dirs.append(d)
        dirnames[:] = kept_dirs
        for fname in filenames:
            sp = root_path / fname
            if sp.is_symlink() or not sp.is_file():
                continue
            dp = target_root / fname
            src_mode = stat.S_IMODE(sp.stat().st_mode)
            file_mode = 0o700 if (src_mode & 0o100) else 0o600
            fd = os.open(dp, os.O_CREAT | os.O_EXCL | os.O_WRONLY, file_mode)
            try:
                with os.fdopen(fd, "wb") as out_f, sp.open("rb") as in_f:
                    shutil.copyfileobj(in_f, out_f)
            except Exception:
                if dp.exists():
                    dp.unlink()
                raise


def _check_sqlite_sidecars(directory: pathlib.Path) -> None:
    for name in ("state.sqlite3", "state.sqlite3-wal", "state.sqlite3-shm"):
        p = directory / name
        if p.is_symlink():
            raise RuntimeError(f"Refusing to follow symbolic link at {p}")


def _stage_and_commit_profiles(
    src_profiles: pathlib.Path,
    dst_profiles: pathlib.Path,
    app_support_dir: pathlib.Path,
) -> bool:
    if (
        not src_profiles.is_dir()
        or src_profiles.is_symlink()
        or dst_profiles.exists()
        or dst_profiles.is_symlink()
    ):
        return False
    tmp_profiles = _make_private_staging_dir(app_support_dir, ".profiles.migrating.")
    try:
        _copy_real_dir_tree(src_profiles, tmp_profiles)
        os.replace(tmp_profiles, dst_profiles)
    except Exception:
        if tmp_profiles.exists() and not tmp_profiles.is_symlink():
            shutil.rmtree(tmp_profiles, ignore_errors=True)
        raise
    return True


def migrate_legacy_state(legacy_dir: pathlib.Path, app_support_dir: pathlib.Path) -> str:
    """WAL-safe migration of non-demo `.local/desktop/state.sqlite3` + `profiles/` if destination is missing.

    Commits `profiles/` BEFORE `os.replace(tmp_db, dst_db)` (rolling back `dst_profiles` if DB commit
    fails), and resumes an incomplete `profiles/` migration when `dst_db` already exists while
    `src_profiles` exists and `dst_profiles` does not.
    """
    reject_symlink_chain(app_support_dir)
    _check_sqlite_sidecars(app_support_dir)

    dst_db = app_support_dir / "state.sqlite3"
    dst_profiles = app_support_dir / "profiles"
    if dst_db.is_symlink() or dst_profiles.is_symlink():
        raise RuntimeError(f"Refusing to follow symbolic link inside {app_support_dir}")

    if dst_db.exists():
        if not dst_profiles.exists() and legacy_dir.exists():
            reject_symlink_chain(legacy_dir)
            _check_sqlite_sidecars(legacy_dir)
            src_profiles = legacy_dir / "profiles"
            if src_profiles.is_dir() and not src_profiles.is_symlink():
                src_db = legacy_dir / "state.sqlite3"
                is_demo = False
                if src_db.is_file() and not src_db.is_symlink():
                    src_uri = f"file:{urllib.parse.quote(str(src_db.resolve()))}?mode=ro"
                    src_conn = sqlite3.connect(src_uri, uri=True)
                    try:
                        is_demo = _is_demo_db(src_conn)
                    finally:
                        src_conn.close()
                if not is_demo:
                    ensure_private_dir(app_support_dir, 0o700)
                    _stage_and_commit_profiles(src_profiles, dst_profiles, app_support_dir)
                    return "migrated"
        return "existing_dest_kept"

    if not legacy_dir.exists():
        return "no_legacy_db"
    reject_symlink_chain(legacy_dir)
    _check_sqlite_sidecars(legacy_dir)

    src_db = legacy_dir / "state.sqlite3"
    if src_db.is_symlink():
        raise RuntimeError(f"Refusing to follow symbolic link at {src_db}")
    if not src_db.exists() or not src_db.is_file():
        return "no_legacy_db"

    ensure_private_dir(app_support_dir, 0o700)

    src_uri = f"file:{urllib.parse.quote(str(src_db.resolve()))}?mode=ro"
    src_conn = sqlite3.connect(src_uri, uri=True)
    try:
        if _is_demo_db(src_conn):
            return "skipped_demo"

        fd, tmp_db = _open_atomic_staging_file(dst_db, mode=0o600, read_write=True)
        os.close(fd)
        committed_profiles = False
        try:
            dst_conn = sqlite3.connect(str(tmp_db))
            try:
                src_conn.backup(dst_conn)
            finally:
                dst_conn.close()
            os.chmod(tmp_db, 0o600)
            src_profiles = legacy_dir / "profiles"
            committed_profiles = _stage_and_commit_profiles(
                src_profiles,
                dst_profiles,
                app_support_dir,
            )
            os.replace(tmp_db, dst_db)
        except Exception:
            if tmp_db.exists() and not tmp_db.is_symlink():
                tmp_db.unlink()
            if committed_profiles and not dst_db.exists() and dst_profiles.exists() and not dst_profiles.is_symlink():
                shutil.rmtree(dst_profiles, ignore_errors=True)
            raise
    finally:
        src_conn.close()

    return "migrated"


def install_bundle(
    built_bundle: pathlib.Path,
    home: pathlib.Path,
    legacy_data_dir: pathlib.Path,
    sign_identity: str | None,
) -> dict[str, str]:
    """Atomically install `Trogdor.app` to `~/Applications/`, link `~/.local/bin/trogdor`, and migrate legacy DB."""
    apps_dir = home / "Applications"
    reject_symlink_chain(apps_dir, stop_at=home)
    apps_dir.mkdir(parents=True, exist_ok=True)
    if apps_dir.is_symlink() or not apps_dir.is_dir():
        raise RuntimeError(f"Refusing to install into non-directory {apps_dir}")

    dest_app = apps_dir / "Trogdor.app"
    if dest_app.is_symlink():
        raise RuntimeError(f"Refusing to overwrite symbolic link at {dest_app}")
    if dest_app.exists() and not dest_app.is_dir():
        raise RuntimeError(f"Refusing to overwrite non-directory at {dest_app}")

    stage_root = _make_private_staging_dir(apps_dir, ".Trogdor.app.new.")
    stage_app = stage_root / "Trogdor.app"
    try:
        reject_bundle_symlinks(built_bundle)
        shutil.copytree(built_bundle, stage_app, symlinks=False)
        if sign_identity:
            sign_bundle(stage_app, sign_identity)

        _atomic_replace_dir(stage_app, dest_app)
    finally:
        shutil.rmtree(stage_root, ignore_errors=True)

    result: dict[str, str] = {"app": str(dest_app.resolve())}

    bundled_cli = dest_app / "Contents" / "MacOS" / "trogdor"
    if bundled_cli.is_file():
        local_bin = home / ".local" / "bin"
        reject_symlink_chain(local_bin, stop_at=home)
        local_bin.mkdir(parents=True, exist_ok=True)
        link_dst = local_bin / "trogdor"
        if link_dst.exists() and not link_dst.is_symlink() and link_dst.is_dir():
            raise RuntimeError(f"Refusing to overwrite directory at {link_dst}")
        tmp_link_dir = _make_private_staging_dir(local_bin, ".trogdor.link.")
        try:
            tmp_link = tmp_link_dir / "trogdor"
            os.symlink(str(bundled_cli.resolve()), tmp_link)
            os.replace(tmp_link, link_dst)
        finally:
            shutil.rmtree(tmp_link_dir, ignore_errors=True)
        result["cli_link"] = str(link_dst)

    app_support_dir = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor"
    result["migration"] = migrate_legacy_state(legacy_data_dir, app_support_dir)
    return result


def _distribution_requested(args: argparse.Namespace) -> bool:
    return bool(args.archive or args.dmg or args.notarize or args.checksums)


def _prepare_distribution(args: argparse.Namespace) -> None:
    if args.render and args.install:
        print("Error: --render cannot be combined with --install.", file=sys.stderr)
        raise SystemExit(2)
    if args.render and _distribution_requested(args):
        raise RuntimeError(
            "--render cannot be combined with --archive, --dmg, --notarize, or --checksums."
        )
    if args.checksums and not args.archive and not args.dmg:
        raise RuntimeError("--checksums requires --archive or --dmg.")
    if args.notarize and args.install:
        raise RuntimeError(
            "--notarize cannot be combined with --install. "
            "Install re-signs the copy and would strip the notarization ticket."
        )
    if _distribution_requested(args) and args.output.name != "Trogdor.app":
        raise RuntimeError("Release artifacts require --output to be named Trogdor.app.")
    if args.notarize:
        if not args.sign or args.sign == "-":
            raise RuntimeError(
                "--notarize requires --sign with an Apple Developer ID identity. "
                "Ad-hoc '--sign -' cannot be notarized."
            )
        # Fail before building or signing when credentials are absent.
        notary_auth_args()


def _publish_distribution(args: argparse.Namespace, built: pathlib.Path, version: str) -> None:
    if args.notarize:
        notarize_app(built)

    tar_stage_dir: pathlib.Path | None = None
    dmg_stage_dir: pathlib.Path | None = None
    tmp_tar: pathlib.Path | None = None
    tmp_dmg: pathlib.Path | None = None
    committed_tar = False
    try:
        if args.archive:
            if not args.archive.name.endswith(".tar.gz"):
                raise RuntimeError("Archive path must end in .tar.gz")
            require_archive_basename(args.archive.name, version)
            reject_symlink_chain(args.archive)
            _reject_path_inside(args.archive, built, "archive")
            if args.archive.is_symlink() or (args.archive.exists() and not args.archive.is_file()):
                raise RuntimeError(f"Refusing to overwrite non-file at {args.archive}")
            tar_stage_dir = _make_private_staging_dir(
                args.archive.parent,
                f".{args.archive.name}.publish.",
            )
            tmp_tar = tar_stage_dir / args.archive.name
            write_release_archive(built, tmp_tar, version)

        if args.dmg:
            if args.dmg.suffix != ".dmg":
                raise RuntimeError("Disk image path must end in .dmg")
            require_asset_name(args.dmg.name, "Disk image")
            reject_symlink_chain(args.dmg)
            _reject_path_inside(args.dmg, built, "disk image")
            if args.dmg.is_symlink() or (args.dmg.exists() and not args.dmg.is_file()):
                raise RuntimeError(f"Refusing to overwrite non-file at {args.dmg}")
            dmg_stage_dir = _make_private_staging_dir(
                args.dmg.parent,
                f".{args.dmg.name}.publish.",
            )
            tmp_dmg = dmg_stage_dir / args.dmg.name
            write_dmg(built, tmp_dmg)
            if args.notarize:
                notarize_dmg(tmp_dmg)

        if tmp_tar is not None and args.archive is not None:
            os.replace(tmp_tar, args.archive)
            committed_tar = True
        if tmp_dmg is not None and args.dmg is not None:
            os.replace(tmp_dmg, args.dmg)
    except Exception:
        if committed_tar and args.archive is not None and args.archive.is_file() and not args.archive.is_symlink():
            args.archive.unlink()
        raise
    finally:
        if tar_stage_dir is not None and tar_stage_dir.exists():
            shutil.rmtree(tar_stage_dir, ignore_errors=True)
        if dmg_stage_dir is not None and dmg_stage_dir.exists():
            shutil.rmtree(dmg_stage_dir, ignore_errors=True)

    if args.checksums:
        artifacts: list[pathlib.Path] = []
        if args.archive:
            artifacts.append(args.archive)
        if args.dmg:
            artifacts.append(args.dmg)
        write_checksums(artifacts, args.checksums)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Package and optionally install Trogdor.app on macOS.")
    parser.add_argument("--binary", type=pathlib.Path, required=True, help="Path to trogdor-desktop binary")
    parser.add_argument("--cli", type=pathlib.Path, default=None, help="Path to trogdor CLI binary to bundle")
    parser.add_argument("--output", type=pathlib.Path, required=True, help="Output .app bundle path")
    parser.add_argument("--render", action="store_true", help="Build accessory capture bundle (LSUIElement)")
    parser.add_argument("--sign", default=None, help="codesign identity ('-' for ad-hoc; anything else is Developer ID)")
    parser.add_argument("--install", action="store_true", help="Atomically install to ~/Applications/Trogdor.app")
    parser.add_argument(
        "--archive",
        type=pathlib.Path,
        default=None,
        help="Updater tar.gz. Basename must be trogdor-<version>-macos-<arm64|x86_64>.tar.gz",
    )
    parser.add_argument(
        "--dmg",
        type=pathlib.Path,
        default=None,
        help='UDZO disk image (hdiutil -volname "Trogdor" -format UDZO)',
    )
    parser.add_argument(
        "--notarize",
        action="store_true",
        help="notarytool submit --wait and stapler staple, using APPLE_NOTARY_* credentials",
    )
    parser.add_argument(
        "--checksums",
        type=pathlib.Path,
        default=None,
        help="Write SHA256SUMS (64 hex digits, two spaces, asset filename)",
    )
    parser.add_argument("--home", type=pathlib.Path, default=None, help=argparse.SUPPRESS)
    parser.add_argument("--legacy-data-dir", type=pathlib.Path, default=None, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    try:
        _prepare_distribution(args)
        repo_root = pathlib.Path(__file__).resolve().parent.parent
        version = cargo_version(repo_root)
        built = build_bundle(repo_root, args.binary, args.output, args.cli, args.render)
        if args.sign:
            sign_bundle(built, args.sign)
        _publish_distribution(args, built, version)

        if args.install:
            home = args.home.resolve() if args.home else pathlib.Path.home().resolve()
            legacy_dir = args.legacy_data_dir if args.legacy_data_dir else (repo_root / ".local" / "desktop")
            info = install_bundle(built, home, legacy_dir, args.sign)
            print(f"Installed app: {info['app']}")
            if "cli_link" in info:
                print(f"Installed CLI: {info['cli_link']}")
            print(f"Data migration: {info['migration']}")
        else:
            print(built)
        if args.archive:
            print(f"Archive: {args.archive.resolve()}")
        if args.dmg:
            print(f"Disk image: {args.dmg.resolve()}")
        if args.checksums:
            print(f"Checksums: {args.checksums.resolve()}")
    except SystemExit as exc:
        code = exc.code
        return code if isinstance(code, int) else 1
    except RuntimeError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
