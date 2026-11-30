#!/usr/bin/env python3
"""Build, sign, and optionally install the Trogdor macOS `.app` bundle (desktop + CLI).

Usage:
  bundle-macos.py --binary target/release/trogdor-desktop --output .local/Trogdor.app [--cli target/release/trogdor] [--sign -] [--install]
  bundle-macos.py --binary ... --output ... --render   # accessory app for invisible capture tests
"""

from __future__ import annotations

import argparse
import os
import pathlib
import plistlib
import re
import shutil
import sqlite3
import stat
import struct
import subprocess
import sys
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
    if cargo_toml.is_file():
        text = cargo_toml.read_text(encoding="utf-8")
        m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if m:
            return m.group(1)
    return "0.1.0"


def _atomic_replace_dir(stage: pathlib.Path, dest: pathlib.Path) -> None:
    """Atomically replace directory `dest` with `stage`, rolling back on failure."""
    if dest.is_symlink():
        raise RuntimeError(f"Refusing to overwrite symbolic link at {dest}")
    if dest.exists() and not dest.is_dir():
        raise RuntimeError(f"Refusing to overwrite non-directory at {dest}")

    backup = dest.parent / f".{dest.name}.old.{os.getpid()}"
    if backup.is_symlink():
        raise RuntimeError(f"Unexpected symlink at backup path {backup}")
    if backup.exists():
        shutil.rmtree(backup)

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
        raise
    else:
        if backup.exists():
            shutil.rmtree(backup, ignore_errors=True)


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

    output.parent.mkdir(parents=True, exist_ok=True)
    stage = output.parent / f".{output.name}.stage.{os.getpid()}"
    if stage.is_symlink():
        raise RuntimeError(f"Unexpected symlink at staging path {stage}")
    if stage.exists():
        shutil.rmtree(stage)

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
        info = {
            "CFBundleIdentifier": "dev.trogdor.render" if render else "dev.trogdor.desktop",
            "CFBundleName": "Trogdor Render" if render else "Trogdor",
            "CFBundleDisplayName": "Trogdor",
            "CFBundleExecutable": "trogdor-desktop",
            "CFBundleIconFile": "Trogdor.icns",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": version,
            "CFBundleVersion": "1",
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
    """Code-sign inner binaries first, then outer `.app`, then verify strictly."""
    macos_dir = bundle / "Contents" / "MacOS"
    for name in ("trogdor", "trogdor-desktop"):
        target = macos_dir / name
        if target.exists():
            subprocess.run(
                ["codesign", "--force", "--sign", identity, str(target)],
                check=True,
            )
    subprocess.run(
        ["codesign", "--force", "--sign", identity, str(bundle)],
        check=True,
    )
    subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", str(bundle)],
        check=True,
    )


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


def migrate_legacy_state(legacy_dir: pathlib.Path, app_support_dir: pathlib.Path) -> str:
    """WAL-safe migration of non-demo `.local/desktop/state.sqlite3` + `profiles/` if destination is missing."""
    reject_symlink_chain(app_support_dir)
    _check_sqlite_sidecars(app_support_dir)

    dst_db = app_support_dir / "state.sqlite3"
    if dst_db.exists() or dst_db.is_symlink():
        return "existing_dest_kept"

    if not legacy_dir.exists():
        return "no_legacy_db"
    reject_symlink_chain(legacy_dir)
    _check_sqlite_sidecars(legacy_dir)

    src_db = legacy_dir / "state.sqlite3"
    if not src_db.exists() or not src_db.is_file():
        return "no_legacy_db"

    ensure_private_dir(app_support_dir, 0o700)

    src_uri = f"file:{urllib.parse.quote(str(src_db.resolve()))}?mode=ro"
    src_conn = sqlite3.connect(src_uri, uri=True)
    try:
        if _is_demo_db(src_conn):
            return "skipped_demo"

        tmp_db = app_support_dir / f".state.sqlite3.migrating.{os.getpid()}"
        if tmp_db.exists() or tmp_db.is_symlink():
            tmp_db.unlink()
        fd = os.open(tmp_db, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600)
        os.close(fd)
        try:
            dst_conn = sqlite3.connect(str(tmp_db))
            try:
                src_conn.backup(dst_conn)
            finally:
                dst_conn.close()
            os.chmod(tmp_db, 0o600)
            os.replace(tmp_db, dst_db)
        except Exception:
            if tmp_db.exists():
                tmp_db.unlink()
            raise
    finally:
        src_conn.close()

    src_profiles = legacy_dir / "profiles"
    dst_profiles = app_support_dir / "profiles"
    if (
        src_profiles.is_dir()
        and not src_profiles.is_symlink()
        and not dst_profiles.exists()
        and not dst_profiles.is_symlink()
    ):
        tmp_profiles = app_support_dir / f".profiles.migrating.{os.getpid()}"
        if tmp_profiles.is_symlink():
            raise RuntimeError(f"Unexpected symlink at staging path {tmp_profiles}")
        if tmp_profiles.exists():
            shutil.rmtree(tmp_profiles)
        try:
            _copy_real_dir_tree(src_profiles, tmp_profiles)
            os.replace(tmp_profiles, dst_profiles)
        except Exception:
            if tmp_profiles.exists():
                shutil.rmtree(tmp_profiles, ignore_errors=True)
            raise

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

    stage_app = apps_dir / f".Trogdor.app.new.{os.getpid()}"
    if stage_app.is_symlink():
        raise RuntimeError(f"Unexpected symlink at staging path {stage_app}")
    if stage_app.exists():
        shutil.rmtree(stage_app)

    shutil.copytree(built_bundle, stage_app, symlinks=False)
    if sign_identity:
        sign_bundle(stage_app, sign_identity)

    _atomic_replace_dir(stage_app, dest_app)

    result: dict[str, str] = {"app": str(dest_app.resolve())}

    bundled_cli = dest_app / "Contents" / "MacOS" / "trogdor"
    if bundled_cli.is_file():
        local_bin = home / ".local" / "bin"
        reject_symlink_chain(local_bin, stop_at=home)
        local_bin.mkdir(parents=True, exist_ok=True)
        link_dst = local_bin / "trogdor"
        if link_dst.exists() and not link_dst.is_symlink() and link_dst.is_dir():
            raise RuntimeError(f"Refusing to overwrite directory at {link_dst}")
        tmp_link = local_bin / f".trogdor.link.{os.getpid()}"
        if tmp_link.exists() or tmp_link.is_symlink():
            tmp_link.unlink()
        os.symlink(str(bundled_cli.resolve()), tmp_link)
        os.replace(tmp_link, link_dst)
        result["cli_link"] = str(link_dst)

    app_support_dir = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor"
    result["migration"] = migrate_legacy_state(legacy_data_dir, app_support_dir)
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Package and optionally install Trogdor.app on macOS.")
    parser.add_argument("--binary", type=pathlib.Path, required=True, help="Path to trogdor-desktop binary")
    parser.add_argument("--cli", type=pathlib.Path, default=None, help="Path to trogdor CLI binary to bundle")
    parser.add_argument("--output", type=pathlib.Path, required=True, help="Output .app bundle path")
    parser.add_argument("--render", action="store_true", help="Build accessory capture bundle (LSUIElement)")
    parser.add_argument("--sign", default=None, help="codesign identity (e.g. '-' for ad-hoc)")
    parser.add_argument("--install", action="store_true", help="Atomically install to ~/Applications/Trogdor.app")
    parser.add_argument("--home", type=pathlib.Path, default=None, help=argparse.SUPPRESS)
    parser.add_argument("--legacy-data-dir", type=pathlib.Path, default=None, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    if args.render and args.install:
        print("Error: --render cannot be combined with --install.", file=sys.stderr)
        return 2

    repo_root = pathlib.Path(__file__).resolve().parent.parent
    built = build_bundle(repo_root, args.binary, args.output, args.cli, args.render)
    if args.sign:
        sign_bundle(built, args.sign)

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
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
