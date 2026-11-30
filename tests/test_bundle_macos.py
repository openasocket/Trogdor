"""Unit tests for scripts/bundle-macos.py dual-binary packaging, safety rails, and WAL-safe migration."""

from __future__ import annotations

import os
import pathlib
import plistlib
import sqlite3
import subprocess
import sys
import tempfile
import unittest


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "bundle-macos.py"


def _make_fake_binary(path: pathlib.Path, label: str) -> None:
    path.write_text(f"#!/bin/sh\necho {label}\n", encoding="utf-8")
    os.chmod(path, 0o755)


def _create_wal_db(db_path: pathlib.Path, demo_value: str | None, account_id: str) -> None:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path))
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute("CREATE TABLE metadata(name TEXT PRIMARY KEY, value TEXT NOT NULL);")
    conn.execute("CREATE TABLE accounts(id TEXT PRIMARY KEY);")
    if demo_value is not None:
        conn.execute("INSERT INTO metadata(name, value) VALUES('demo', ?);", (demo_value,))
    conn.execute("INSERT INTO accounts(id) VALUES(?);", (account_id,))
    conn.commit()
    # Keep a second transaction pending in WAL (no checkpoint) to verify sqlite3.backup captures WAL frames.
    conn.execute("INSERT INTO accounts(id) VALUES(?);", (f"{account_id}-wal",))
    conn.commit()
    conn.close()


class BundleMacosTests(unittest.TestCase):
    def test_refuses_render_with_install(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "Render.app"),
                    "--render",
                    "--install",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("--render cannot be combined with --install", proc.stderr)

    def test_dual_binary_install_and_wal_migration(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            home = root / "home"
            home.mkdir()
            legacy = root / "legacy-desktop"
            _create_wal_db(legacy / "state.sqlite3", demo_value=None, account_id="acct-real")
            (legacy / "profiles" / "acct-real").mkdir(parents=True)
            (legacy / "profiles" / "acct-real" / "marker.txt").write_text("ok", encoding="utf-8")

            bin_desktop = root / "trogdor-desktop"
            bin_cli = root / "trogdor"
            _make_fake_binary(bin_desktop, "desktop")
            _make_fake_binary(bin_cli, "cli")

            out_app = root / "out" / "Trogdor.app"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--cli",
                    str(bin_cli),
                    "--output",
                    str(out_app),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(legacy),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("Data migration: migrated", proc.stdout)

            installed_app = home / "Applications" / "Trogdor.app"
            self.assertTrue((installed_app / "Contents" / "MacOS" / "trogdor-desktop").is_file())
            self.assertTrue((installed_app / "Contents" / "MacOS" / "trogdor").is_file())
            plist = plistlib.loads((installed_app / "Contents" / "Info.plist").read_bytes())
            self.assertEqual(plist["CFBundleIdentifier"], "dev.trogdor.desktop")
            self.assertFalse(plist["LSUIElement"])

            cli_link = home / ".local" / "bin" / "trogdor"
            self.assertTrue(cli_link.is_symlink())
            self.assertEqual(
                cli_link.resolve(),
                (installed_app / "Contents" / "MacOS" / "trogdor").resolve(),
            )

            migrated_db = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor" / "state.sqlite3"
            self.assertTrue(migrated_db.is_file())
            conn = sqlite3.connect(str(migrated_db))
            ids = {row[0] for row in conn.execute("SELECT id FROM accounts").fetchall()}
            conn.close()
            self.assertEqual(ids, {"acct-real", "acct-real-wal"})
            self.assertTrue(
                (
                    home
                    / "Library"
                    / "Application Support"
                    / "dev.Trogdor.Trogdor"
                    / "profiles"
                    / "acct-real"
                    / "marker.txt"
                ).is_file()
            )

    def test_skips_demo_db_true_and_1_and_never_overwrites_existing_dest_db(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            home = root / "home"
            home.mkdir()
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")
            out_app = root / "out" / "Trogdor.app"
            dst_db = home / "Library" / "Application Support" / "dev.Trogdor.Trogdor" / "state.sqlite3"

            for idx, demo_marker in enumerate(("true", "1")):
                legacy_demo = root / f"legacy-demo-{idx}"
                _create_wal_db(legacy_demo / "state.sqlite3", demo_value=demo_marker, account_id="demo-1")
                proc = subprocess.run(
                    [
                        sys.executable,
                        str(SCRIPT),
                        "--binary",
                        str(bin_desktop),
                        "--output",
                        str(out_app),
                        "--install",
                        "--home",
                        str(home),
                        "--legacy-data-dir",
                        str(legacy_demo),
                    ],
                    capture_output=True,
                    text=True,
                    check=True,
                )
                self.assertIn("Data migration: skipped_demo", proc.stdout)
                self.assertFalse(dst_db.exists())

            # Create an existing real DB at destination and verify a subsequent install never overwrites it.
            _create_wal_db(dst_db, demo_value=None, account_id="already-there")
            legacy_other = root / "legacy-other"
            _create_wal_db(legacy_other / "state.sqlite3", demo_value=None, account_id="should-not-overwrite")
            proc2 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(out_app),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(legacy_other),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("Data migration: existing_dest_kept", proc2.stdout)
            conn = sqlite3.connect(str(dst_db))
            ids = {row[0] for row in conn.execute("SELECT id FROM accounts").fetchall()}
            conn.close()
            self.assertEqual(ids, {"already-there", "already-there-wal"})

    def test_refuses_symlinked_applications_target_regular_file_and_wal_sidecar_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            bin_desktop = root / "trogdor-desktop"
            _make_fake_binary(bin_desktop, "desktop")

            # 1. Symlinked ~/Applications/Trogdor.app rejected
            home = root / "home-sym"
            (home / "Applications").mkdir(parents=True)
            decoy = root / "decoy.app"
            decoy.mkdir()
            os.symlink(str(decoy), home / "Applications" / "Trogdor.app")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out1" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home),
                    "--legacy-data-dir",
                    str(root / "missing"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("symbolic link", proc.stderr)

            # 2. Regular file at ~/Applications/Trogdor.app rejected
            home_file = root / "home-file"
            (home_file / "Applications").mkdir(parents=True)
            (home_file / "Applications" / "Trogdor.app").write_text("not a dir", encoding="utf-8")
            proc2 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out2" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home_file),
                    "--legacy-data-dir",
                    str(root / "missing"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc2.returncode, 0)
            self.assertIn("non-directory", proc2.stderr)

            # 3. Symlinked WAL sidecar in legacy dir rejected
            home_wal = root / "home-wal"
            home_wal.mkdir()
            legacy_wal = root / "legacy-wal"
            _create_wal_db(legacy_wal / "state.sqlite3", demo_value=None, account_id="acct")
            decoy_wal = root / "decoy-wal"
            decoy_wal.write_text("evil", encoding="utf-8")
            wal_path = legacy_wal / "state.sqlite3-wal"
            if wal_path.exists():
                wal_path.unlink()
            os.symlink(str(decoy_wal), wal_path)
            proc3 = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--binary",
                    str(bin_desktop),
                    "--output",
                    str(root / "out3" / "Trogdor.app"),
                    "--install",
                    "--home",
                    str(home_wal),
                    "--legacy-data-dir",
                    str(legacy_wal),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc3.returncode, 0)
            self.assertIn("symbolic link", proc3.stderr)


if __name__ == "__main__":
    unittest.main()
